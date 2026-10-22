//! User defined data types of SQL Server: an alias of a system type, or a
//! table type. SQL Server alters neither, so a changed one is dropped and
//! made again in the form's transaction, which a type still in use rolls
//! back; its grants are given again.

use super::alter::alter_grants;
use super::ddl;
use crate::forms::{TypeDef, TypeKind, TypePart};
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list};
use crate::tree::text;
use crate::{Quote, Row};

pub const PRIVILEGES: [Privilege; 5] = [
    Privilege::References,
    Privilege::Execute,
    Privilege::Control,
    Privilege::TakeOwnership,
    Privilege::ViewDefinition,
];

/// A type as columns name it, from `t` and its `max_length`, `precision`
/// and `scale` in `c`.
macro_rules! type_text {
    ($t:literal, $c:literal) => {
        concat!(
            "case when ",
            $t,
            ".is_user_defined = 1 then quotename(schema_name(",
            $t,
            ".schema_id)) + '.' + quotename(",
            $t,
            ".name) else ",
            $t,
            ".name end\n",
            "  + case when ",
            $t,
            ".is_user_defined = 1 then ''\n",
            "    when ",
            $t,
            ".name in ('varchar', 'char', 'varbinary', 'binary')\n",
            "      then '(' + case when ",
            $c,
            ".max_length = -1 then 'max' else cast(",
            $c,
            ".max_length as varchar(10)) end + ')'\n",
            "    when ",
            $t,
            ".name in ('nvarchar', 'nchar')\n",
            "      then '(' + case when ",
            $c,
            ".max_length = -1 then 'max' else cast(",
            $c,
            ".max_length / 2 as varchar(10)) end + ')'\n",
            "    when ",
            $t,
            ".name in ('decimal', 'numeric')\n",
            "      then '(' + cast(",
            $c,
            ".precision as varchar(10)) + ', ' + cast(",
            $c,
            ".scale as varchar(10)) + ')'\n",
            "    when ",
            $t,
            ".name in ('datetime2', 'time', 'datetimeoffset')\n",
            "      then '(' + cast(",
            $c,
            ".scale as varchar(10)) + ')'\n",
            "    else '' end"
        )
    };
}

/// One row: ('1' for a table type, the system type an alias names with
/// its size, '1' when it takes NULL). Takes the schema and name.
const TYPE: &str = concat!(
    "select case when t.is_table_type = 1 then '1' else '0' end,\n",
    "  case when t.is_table_type = 1 then '' else ",
    type_text!("bt", "t"),
    " end,\n",
    "  case when t.is_nullable = 1 then '1' else '0' end\n",
    "from sys.types t\n",
    "left join sys.types bt on bt.user_type_id = t.system_type_id\n",
    "where t.is_user_defined = 1 and t.schema_id = schema_id(?) and t.name = ?"
);

/// A table type's columns: (name, type with what follows it, collation).
/// Takes the schema and name.
const COLUMNS: &str = concat!(
    "select c.name, ",
    type_text!("ty", "c"),
    "\n  + case when c.is_identity = 1 then ' IDENTITY(' + cast(ic.seed_value as varchar(40))",
    " + ', ' + cast(ic.increment_value as varchar(40)) + ')' else '' end\n",
    "  + case when c.is_nullable = 1 then ' NULL' else ' NOT NULL' end\n",
    "  + coalesce(' DEFAULT ' + object_definition(c.default_object_id), ''),\n",
    "  case when c.collation_name <> convert(sysname, databasepropertyex(db_name(), 'Collation'))\n",
    "    then c.collation_name else '' end\n",
    "from sys.table_types tt\n",
    "join sys.columns c on c.object_id = tt.type_table_object_id\n",
    "join sys.types ty on ty.user_type_id = c.user_type_id\n",
    "left join sys.identity_columns ic on ic.object_id = c.object_id and ic.column_id = c.column_id\n",
    "where tt.schema_id = schema_id(?) and tt.name = ?\n",
    "order by c.column_id"
);

/// A table type's keys and checks, as CREATE TYPE writes them. Takes the
/// schema and name, twice.
const CONSTRAINTS: &str = "\
select case when i.is_primary_key = 1 then 'PRIMARY KEY ' else 'UNIQUE ' end
  + i.type_desc collate database_default + ' ('
  + (select string_agg(quotename(c.name) + case when ic.is_descending_key = 1 then ' DESC' else '' end, ', ')
       within group (order by ic.key_ordinal)
     from sys.index_columns ic
     join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id
     where ic.object_id = i.object_id and ic.index_id = i.index_id and ic.key_ordinal > 0) + ')'
from sys.table_types tt
join sys.indexes i on i.object_id = tt.type_table_object_id
where tt.schema_id = schema_id(?) and tt.name = ? and (i.is_primary_key = 1 or i.is_unique_constraint = 1)
union all
select 'CHECK ' + cc.definition
from sys.table_types tt
join sys.check_constraints cc on cc.parent_object_id = tt.type_table_object_id
where tt.schema_id = schema_id(?) and tt.name = ?";

/// (grantee, permission, '1' with grant option). Takes the schema and name.
const GRANTS: &str = "\
select pr.name, pe.permission_name, case when pe.state = 'W' then '1' else '0' end
from sys.database_permissions pe
join sys.database_principals pr on pr.principal_id = pe.grantee_principal_id
where pe.class = 6 and pe.state in ('G', 'W')
  and pe.major_id = (select user_type_id from sys.types where schema_id = schema_id(?) and name = ?)
order by 1, 2";

pub fn reads(schema: &str, name: &str) -> Reads {
    let named = vec![schema.to_owned(), name.to_owned()];
    let twice = [named.clone(), named.clone()].concat();
    vec![
        (TYPE, named.clone()),
        (COLUMNS, named.clone()),
        (CONSTRAINTS, twice),
        (GRANTS, named),
    ]
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<TypeDef> {
    let row = rows[0].first()?;
    let table = text(row, 0) == "1";
    Some(TypeDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        kind: if table {
            TypeKind::Table
        } else {
            TypeKind::Alias
        },
        subtype: text(row, 1),
        nullable: text(row, 2) == "1",
        parts: rows[1]
            .iter()
            .map(|c| TypePart {
                original: Some(text(c, 0)),
                name: text(c, 0),
                data_type: text(c, 1),
                collation: text(c, 2),
            })
            .collect(),
        constraints: rows[2].iter().map(|c| text(c, 0)).collect(),
        grants: grant_list(&rows[3], &PRIVILEGES),
        ..TypeDef::default()
    })
}

fn object(schema: &str, name: &str, quote: Quote) -> String {
    format!("TYPE::{}", ddl::qualified(schema, name, quote))
}

/// CREATE TYPE, without grants.
fn create_type(def: &TypeDef, quote: Quote) -> String {
    let target = ddl::qualified(&def.schema, &def.name, quote);
    match def.kind {
        TypeKind::Table => {
            let mut items: Vec<String> = def
                .parts
                .iter()
                .map(|p| {
                    let mut column =
                        format!("{} {}", ddl::name(&p.name, quote), p.data_type.trim());
                    if !p.collation.trim().is_empty() {
                        column.push_str(&format!(" COLLATE {}", p.collation.trim()));
                    }
                    column
                })
                .collect();
            items.extend(def.constraints.iter().map(|c| c.trim().to_owned()));
            format!(
                "CREATE TYPE {target} AS TABLE (\n    {}\n)",
                items.join(",\n    ")
            )
        }
        _ => {
            let null = if def.nullable { "NULL" } else { "NOT NULL" };
            format!("CREATE TYPE {target} FROM {} {null}", def.subtype.trim())
        }
    }
}

pub fn create(def: &TypeDef, quote: Quote) -> Vec<String> {
    let mut statements = vec![create_type(def, quote)];
    statements.extend(alter_grants(
        &object(&def.schema, &def.name, quote),
        &[],
        &def.grants,
        quote,
    ));
    statements
}

pub fn drop(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP TYPE {}", ddl::qualified(schema, name, quote))
}

pub fn alter(old: &TypeDef, new: &TypeDef, quote: Quote) -> Vec<String> {
    let defined = |def: &TypeDef| {
        create_type(
            &TypeDef {
                name: String::new(),
                grants: Vec::new(),
                ..def.clone()
            },
            quote,
        )
    };
    if defined(old) != defined(new) {
        let mut statements = vec![drop(&old.schema, &old.name, quote)];
        statements.extend(create(new, quote));
        return statements;
    }
    let mut statements = Vec::new();
    if old.name != new.name {
        let from = format!("{}.{}", old.schema, old.name);
        statements.push(format!(
            "EXEC sp_rename N'{}', N'{}', N'USERDATATYPE'",
            from.replace('\'', "''"),
            new.name.replace('\'', "''")
        ));
    }
    statements.extend(alter_grants(
        &object(&old.schema, &new.name, quote),
        &old.grants,
        &new.grants,
        quote,
    ));
    statements
}

/// Script Object of a type, from the rows of [`reads`].
pub fn script(
    schema: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let def = def(schema, name, rows)
        .ok_or_else(|| format!("The type {schema}.{name} no longer exists."))?;
    let target = object(schema, name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!(
        "DROP TYPE {exists}{}",
        ddl::qualified(schema, name, o.quote)
    );
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant => alter_grants(&target, &[], &def.grants, o.quote),
        Verb::Revoke => alter_grants(&target, &def.grants, &[], o.quote),
        _ => {
            let create = create_type(&def, o.quote);
            if o.drop_first {
                vec![drop, create]
            } else {
                vec![create]
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_alias_and_table_types() {
        let alias = TypeDef {
            schema: "hydro".into(),
            name: "station_code".into(),
            kind: TypeKind::Alias,
            subtype: "char(5)".into(),
            ..TypeDef::default()
        };
        assert_eq!(
            create(&alias, Quote::Needed),
            ["CREATE TYPE hydro.station_code FROM char(5) NOT NULL"]
        );
        let renamed = TypeDef {
            name: "code".into(),
            ..alias.clone()
        };
        assert_eq!(
            alter(&alias, &renamed, Quote::Needed),
            ["EXEC sp_rename N'hydro.station_code', N'code', N'USERDATATYPE'"]
        );
        let widened = TypeDef {
            subtype: "char(8)".into(),
            ..alias.clone()
        };
        assert_eq!(
            alter(&alias, &widened, Quote::Needed),
            [
                "DROP TYPE hydro.station_code",
                "CREATE TYPE hydro.station_code FROM char(8) NOT NULL"
            ]
        );
        let table = TypeDef {
            schema: "hydro".into(),
            name: "readings".into(),
            kind: TypeKind::Table,
            parts: vec![TypePart {
                name: "level".into(),
                data_type: "decimal(7, 1) NOT NULL".into(),
                ..TypePart::default()
            }],
            constraints: vec!["PRIMARY KEY CLUSTERED ([level])".into()],
            ..TypeDef::default()
        };
        assert_eq!(
            create(&table, Quote::Needed),
            [
                "CREATE TYPE hydro.readings AS TABLE (\n    level decimal(7, 1) NOT NULL,\n    PRIMARY KEY CLUSTERED ([level])\n)"
            ]
        );
    }
}
