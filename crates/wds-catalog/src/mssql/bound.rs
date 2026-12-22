//! Defaults and rules of SQL Server, the kind bound to types and columns
//! (CREATE DEFAULT, CREATE RULE). Neither is altered: a changed one is
//! unbound, dropped, made again and bound where it was, in the form's
//! transaction.

use super::ddl;
use crate::forms::BoundDef;
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::tree::text;
use crate::{Folder, Quote, Row};

/// One row: its definition. Takes the schema and name.
const DEFINITION: &str = "\
select object_definition(o.object_id) from sys.objects o
where o.schema_id = schema_id(?) and o.name = ? and o.type in ('D', 'R') and o.parent_object_id = 0";

/// (schema, type) bound to it. Takes the schema and name.
macro_rules! types {
    ($column:literal) => {
        concat!(
            "select schema_name(t.schema_id), t.name from sys.types t\n",
            "where t.",
            $column,
            " = object_id(quotename(?) + '.' + quotename(?))\n",
            "order by 1, 2"
        )
    };
}

/// (schema, table, column) bound to it themselves, not through their
/// type. Takes the schema and name.
macro_rules! columns {
    ($column:literal) => {
        concat!(
            "select schema_name(o.schema_id), o.name, c.name from sys.columns c\n",
            "join sys.objects o on o.object_id = c.object_id and o.type = 'U'\n",
            "where c.",
            $column,
            " = object_id(quotename(?) + '.' + quotename(?))\n",
            "  and not exists (select 1 from sys.types t where t.user_type_id = c.user_type_id\n",
            "    and t.",
            $column,
            " = c.",
            $column,
            ")\n",
            "order by 1, 2, 3"
        )
    };
}

const DEFAULT_TYPES: &str = types!("default_object_id");
const RULE_TYPES: &str = types!("rule_object_id");
const DEFAULT_COLUMNS: &str = columns!("default_object_id");
const RULE_COLUMNS: &str = columns!("rule_object_id");

fn rule(folder: Folder) -> bool {
    folder == Folder::Rules
}

fn keyword(folder: Folder) -> &'static str {
    if rule(folder) { "RULE" } else { "DEFAULT" }
}

pub fn reads(folder: Folder, schema: &str, name: &str) -> Reads {
    let named = vec![schema.to_owned(), name.to_owned()];
    let (types, columns) = if rule(folder) {
        (RULE_TYPES, RULE_COLUMNS)
    } else {
        (DEFAULT_TYPES, DEFAULT_COLUMNS)
    };
    vec![
        (DEFINITION, named.clone()),
        (types, named.clone()),
        (columns, named),
    ]
}

/// What follows the AS of `definition`.
fn source(definition: &str) -> String {
    let lower = definition.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("as") {
        let at = from + at;
        let before = lower[..at].chars().next_back();
        let after = lower[at + 2..].chars().next();
        if before.is_some_and(char::is_whitespace) && after.is_some_and(char::is_whitespace) {
            return definition[at + 2..]
                .trim()
                .trim_end_matches(';')
                .trim_end()
                .to_owned();
        }
        from = at + 2;
    }
    definition.trim().to_owned()
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<BoundDef> {
    let definition = text(rows[0].first()?, 0);
    Some(BoundDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        source: source(&definition),
        types: rows[1].iter().map(|r| (text(r, 0), text(r, 1))).collect(),
        columns: rows[2]
            .iter()
            .map(|r| (text(r, 0), text(r, 1), text(r, 2)))
            .collect(),
    })
}

pub fn create(folder: Folder, def: &BoundDef, quote: Quote) -> Vec<String> {
    vec![format!(
        "CREATE {} {} AS {}",
        keyword(folder),
        ddl::qualified(&def.schema, &def.name, quote),
        def.source.trim()
    )]
}

pub fn drop(folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
    format!(
        "DROP {} {}",
        keyword(folder),
        ddl::qualified(schema, name, quote)
    )
}

/// A name as the binding procedures take it, bracketed.
fn literal(parts: &[&str]) -> String {
    let name: Vec<String> = parts.iter().map(|p| ddl::quote_ident(p)).collect();
    format!("N'{}'", name.join(".").replace('\'', "''"))
}

pub fn alter(folder: Folder, old: &BoundDef, new: &BoundDef) -> Vec<String> {
    if old.name == new.name && old.source.trim() == new.source.trim() {
        return Vec::new();
    }
    let (bind, unbind) = if rule(folder) {
        ("sp_bindrule", "sp_unbindrule")
    } else {
        ("sp_bindefault", "sp_unbindefault")
    };
    let mut statements = Vec::new();
    for (schema, table, column) in &old.columns {
        statements.push(format!(
            "EXEC {unbind} {}",
            literal(&[schema, table, column])
        ));
    }
    // Unbinding a type unbinds the columns of that type too.
    for (schema, name) in &old.types {
        statements.push(format!("EXEC {unbind} {}", literal(&[schema, name])));
    }
    statements.push(drop(folder, &old.schema, &old.name, Quote::Always));
    statements.extend(create(folder, new, Quote::Always));
    let made = literal(&[&new.schema, &new.name]);
    for (schema, name) in &old.types {
        statements.push(format!("EXEC {bind} {made}, {}", literal(&[schema, name])));
    }
    for (schema, table, column) in &old.columns {
        statements.push(format!(
            "EXEC {bind} {made}, {}",
            literal(&[schema, table, column])
        ));
    }
    statements
}

/// Script Object: CREATE and DROP.
pub fn script(
    folder: Folder,
    schema: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let def = def(schema, name, rows).ok_or_else(|| {
        format!(
            "The {} {schema}.{name} no longer exists.",
            keyword(folder).to_lowercase()
        )
    })?;
    let drop = drop(folder, schema, name, o.quote);
    Ok(match verb {
        Verb::Drop => vec![drop],
        _ if o.drop_first => [vec![drop], create(folder, &def, o.quote)].concat(),
        _ => create(folder, &def, o.quote),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebinds_a_changed_rule() {
        assert_eq!(
            source("create rule hydro.level_cm_rule as @level between -500 and 2000;"),
            "@level between -500 and 2000"
        );
        let old = BoundDef {
            schema: "hydro".into(),
            name: "level_rule".into(),
            source: "@level > 0".into(),
            types: vec![("hydro".into(), "level_cm".into())],
            columns: vec![("hydro".into(), "alerts".into(), "water_level".into())],
        };
        let new = BoundDef {
            source: "@level >= 0".into(),
            ..old.clone()
        };
        assert_eq!(
            alter(Folder::Rules, &old, &new),
            [
                "EXEC sp_unbindrule N'[hydro].[alerts].[water_level]'",
                "EXEC sp_unbindrule N'[hydro].[level_cm]'",
                "DROP RULE [hydro].[level_rule]",
                "CREATE RULE [hydro].[level_rule] AS @level >= 0",
                "EXEC sp_bindrule N'[hydro].[level_rule]', N'[hydro].[level_cm]'",
                "EXEC sp_bindrule N'[hydro].[level_rule]', N'[hydro].[alerts].[water_level]'",
            ]
        );
    }
}
