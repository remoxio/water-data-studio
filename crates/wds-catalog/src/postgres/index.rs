//! PostgreSQL indexes: reading an index's definition, and the statements of
//! the index forms.

use super::table::{default_opclasses, literal, names, qualified, text_array};
use super::text;
use crate::Row;
use crate::index::{IndexColumn, IndexDef};
use crate::postgres::ddl::{self, Quote};

/// The relation named by the two parameters, schema and name.
macro_rules! relation_oid {
    () => {
        "pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))"
    };
}

/// One row, or none when there is no such index. Takes the schema and the
/// index name.
///
/// Columns: table, unique ("1"/"0"), access method, tablespace ("" for the
/// database's default), predicate, comment, definition, default operator
/// classes (see `default_opclasses!`).
pub const INDEX: &str = concat!(
    "select t.relname, case when x.indisunique then '1' else '0' end, am.amname,\n",
    "  coalesce(ts.spcname, ''), coalesce(pg_catalog.pg_get_expr(x.indpred, x.indrelid, true), ''),\n",
    "  coalesce(pg_catalog.obj_description(i.oid, 'pg_class'), ''),\n",
    "  pg_catalog.pg_get_indexdef(i.oid),\n",
    default_opclasses!(),
    "\nfrom pg_catalog.pg_index x\n",
    "join pg_catalog.pg_class i on i.oid = x.indexrelid\n",
    "join pg_catalog.pg_class t on t.oid = x.indrelid\n",
    "join pg_catalog.pg_am am on am.oid = i.relam\n",
    "left join pg_catalog.pg_tablespace ts on ts.oid = i.reltablespace\n",
    "where x.indexrelid = ",
    relation_oid!()
);

/// Takes the schema and the index name. Its key columns, then its INCLUDE
/// columns.
///
/// Columns: name (an expression as the server writes it), expression,
/// descending, included ("1"/"0").
pub const INDEX_COLUMNS: &str = concat!(
    "select coalesce(a.attname, pg_catalog.pg_get_indexdef(x.indexrelid, k.ord::int, true)),\n",
    "  case when k.attnum = 0 then '1' else '0' end,\n",
    "  case when k.ord <= x.indnkeyatts and (x.indoption[(k.ord - 1)::int] & 1) = 1\n",
    "    then '1' else '0' end,\n",
    "  case when k.ord > x.indnkeyatts then '1' else '0' end\n",
    "from pg_catalog.pg_index x\n",
    "cross join lateral pg_catalog.unnest(x.indkey::pg_catalog.int2[]) with ordinality as k(attnum, ord)\n",
    "left join pg_catalog.pg_attribute a\n",
    "  on a.attrelid = x.indrelid and a.attnum = k.attnum and k.attnum > 0\n",
    "where x.indexrelid = ",
    relation_oid!(),
    "\norder by k.ord"
);

/// The tables and materialized views of a schema. Takes the schema.
pub const TABLES: &str = "\
select c.relname from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = ? and c.relkind in ('r', 'p', 'm')
order by 1";

/// The index access methods. No parameters.
pub const METHODS: &str = "\
select amname from pg_catalog.pg_am where amtype = 'i' order by 1";

/// One row: the database's default tablespace. No parameters.
pub const DEFAULT_TABLESPACE: &str = "\
select ts.spcname from pg_catalog.pg_database d
join pg_catalog.pg_tablespace ts on ts.oid = d.dattablespace
where d.datname = pg_catalog.current_database()";

/// Builds the definition from the rows of INDEX and INDEX_COLUMNS; `None`
/// when INDEX found none.
pub fn index_def(schema: &str, name: &str, index: &[Row], columns: &[Row]) -> Option<IndexDef> {
    let row = index.first()?;
    let (keys, include): (Vec<&Row>, Vec<&Row>) =
        columns.iter().partition(|row| text(row, 3) != "1");
    Some(IndexDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        table: text(row, 0),
        unique: text(row, 1) == "1",
        method: text(row, 2),
        columns: keys
            .into_iter()
            .map(|row| IndexColumn {
                name: text(row, 0),
                expression: text(row, 1) == "1",
                descending: text(row, 2) == "1",
            })
            .collect(),
        include: include.into_iter().map(|row| text(row, 0)).collect(),
        tablespace: text(row, 3),
        predicate: text(row, 4),
        comment: text(row, 5),
        definition: text(row, 6),
        opclasses: text_array(&text(row, 7)),
        options: Default::default(),
    })
}

/// CREATE INDEX, a clause per line, and its comment.
pub fn create_index(def: &IndexDef, quote: Quote) -> Vec<String> {
    let columns: Vec<String> = def
        .columns
        .iter()
        .map(|column| {
            let name = if column.expression {
                column.name.clone()
            } else {
                ddl::name(&column.name, quote)
            };
            if column.descending {
                format!("{name} DESC")
            } else {
                name
            }
        })
        .collect();
    let unique = if def.unique { "UNIQUE " } else { "" };
    let method = if def.method.is_empty() {
        "btree"
    } else {
        &def.method
    };
    let mut sql = format!(
        "CREATE {unique}INDEX {}\n    ON {} USING {method} ({})",
        ddl::name(&def.name, quote),
        qualified(&def.schema, &def.table, quote),
        columns.join(", ")
    );
    if !def.include.is_empty() {
        sql.push_str(&format!("\n    INCLUDE ({})", names(&def.include, quote)));
    }
    if !def.tablespace.is_empty() {
        sql.push_str(&format!(
            "\n    TABLESPACE {}",
            ddl::name(&def.tablespace, quote)
        ));
    }
    if !def.predicate.trim().is_empty() {
        sql.push_str(&format!("\n    WHERE ({})", def.predicate.trim()));
    }
    let mut statements = vec![sql];
    if !def.comment.is_empty() {
        statements.push(format!(
            "COMMENT ON INDEX {} IS {}",
            qualified(&def.schema, &def.name, quote),
            literal(&def.comment)
        ));
    }
    statements
}

/// What Alter Index can change: the name, the tablespace and the comment.
/// `default_tablespace` is the database's, for an index moved back to it.
pub fn alter_index(
    old: &IndexDef,
    new: &IndexDef,
    default_tablespace: &str,
    quote: Quote,
) -> Vec<String> {
    let mut statements = Vec::new();
    let mut index = qualified(&old.schema, &old.name, quote);
    if new.name != old.name {
        statements.push(format!(
            "ALTER INDEX {index} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        index = qualified(&old.schema, &new.name, quote);
    }
    if new.tablespace != old.tablespace {
        let tablespace = if new.tablespace.is_empty() {
            default_tablespace
        } else {
            &new.tablespace
        };
        statements.push(format!(
            "ALTER INDEX {index} SET TABLESPACE {}",
            ddl::name(tablespace, quote)
        ));
    }
    if new.comment != old.comment {
        let comment = if new.comment.is_empty() {
            "NULL".to_owned()
        } else {
            literal(&new.comment)
        };
        statements.push(format!("COMMENT ON INDEX {index} IS {comment}"));
    }
    statements
}

pub fn drop_index(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP INDEX {}", qualified(schema, name, quote))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alerts_open() -> IndexDef {
        IndexDef {
            schema: "hydro".into(),
            name: "alerts_open".into(),
            table: "alerts".into(),
            method: "btree".into(),
            columns: vec![IndexColumn {
                name: "station_id".into(),
                ..Default::default()
            }],
            predicate: "NOT acknowledged".into(),
            ..Default::default()
        }
    }

    #[test]
    fn creates_indexes() {
        assert_eq!(
            create_index(&alerts_open(), Quote::Needed),
            [
                "CREATE INDEX alerts_open\n    ON hydro.alerts USING btree (station_id)\n    WHERE (NOT acknowledged)"
            ]
        );
        let def = IndexDef {
            name: "Readings".into(),
            unique: true,
            method: String::new(),
            columns: vec![
                IndexColumn {
                    name: "station_id".into(),
                    ..Default::default()
                },
                IndexColumn {
                    name: "lower(name)".into(),
                    expression: true,
                    descending: true,
                },
            ],
            include: vec!["level".into()],
            tablespace: "fast".into(),
            predicate: String::new(),
            comment: "Rivers' readings".into(),
            ..alerts_open()
        };
        assert_eq!(
            create_index(&def, Quote::Needed),
            [
                "CREATE UNIQUE INDEX \"Readings\"\n    ON hydro.alerts USING btree (station_id, lower(name) DESC)\n    INCLUDE (level)\n    TABLESPACE fast",
                "COMMENT ON INDEX hydro.\"Readings\" IS 'Rivers'' readings'"
            ]
        );
    }

    #[test]
    fn alters_indexes() {
        let old = alerts_open();
        assert!(alter_index(&old, &old, "pg_default", Quote::Needed).is_empty());
        let new = IndexDef {
            name: "open_alerts".into(),
            tablespace: "fast".into(),
            comment: "Unacknowledged".into(),
            ..old.clone()
        };
        assert_eq!(
            alter_index(&old, &new, "pg_default", Quote::Needed),
            [
                "ALTER INDEX hydro.alerts_open RENAME TO open_alerts",
                "ALTER INDEX hydro.open_alerts SET TABLESPACE fast",
                "COMMENT ON INDEX hydro.open_alerts IS 'Unacknowledged'"
            ]
        );
        assert_eq!(
            alter_index(&new, &old, "pg_default", Quote::Needed),
            [
                "ALTER INDEX hydro.open_alerts RENAME TO alerts_open",
                "ALTER INDEX hydro.alerts_open SET TABLESPACE pg_default",
                "COMMENT ON INDEX hydro.alerts_open IS NULL"
            ]
        );
        assert_eq!(
            drop_index("hydro", "alerts_open", Quote::Needed),
            "DROP INDEX hydro.alerts_open"
        );
    }
}
