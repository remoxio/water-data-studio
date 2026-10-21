//! CREATE and DROP of PostgreSQL's own types: enum, composite, range and
//! base types. A multirange type comes with its range type.

use super::table::{literal, qualified};
use super::text;
use crate::Row;
use crate::postgres::ddl::{self, Quote};
use crate::scripts::{Reads, ScriptOptions};

macro_rules! type_oid {
    () => {
        "pg_catalog.to_regtype(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))"
    };
}

/// One row: (kind, owner, comment, and a base type's input, output,
/// receive, send, length, by value, alignment, storage). Takes the schema
/// and name.
const TYPE: &str = concat!(
    "select t.typtype, pg_catalog.pg_get_userbyid(t.typowner),\n",
    "  coalesce(pg_catalog.obj_description(t.oid, 'pg_type'), ''),\n",
    "  t.typinput::pg_catalog.regproc::text, t.typoutput::pg_catalog.regproc::text,\n",
    "  t.typreceive::pg_catalog.regproc::text, t.typsend::pg_catalog.regproc::text,\n",
    "  t.typlen::text, case when t.typbyval then '1' else '0' end, t.typalign::text,\n",
    "  t.typstorage::text\n",
    "from pg_catalog.pg_type t where t.oid = ",
    type_oid!()
);

/// An enum's labels, in order. Takes the schema and name.
const LABELS: &str = concat!(
    "select e.enumlabel from pg_catalog.pg_enum e where e.enumtypid = ",
    type_oid!(),
    "\norder by e.enumsortorder"
);

/// A composite type's (attribute, type, collation; "" for the type's own).
/// Takes the schema and name.
const ATTRIBUTES: &str = concat!(
    "select a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod),\n",
    "  case when a.attcollation <> 0 and a.attcollation <> ty.typcollation\n",
    "    then pg_catalog.quote_ident(c.collname) else '' end\n",
    "from pg_catalog.pg_type t\n",
    "join pg_catalog.pg_attribute a on a.attrelid = t.typrelid\n",
    "join pg_catalog.pg_type ty on ty.oid = a.atttypid\n",
    "left join pg_catalog.pg_collation c on c.oid = a.attcollation\n",
    "where t.oid = ",
    type_oid!(),
    " and a.attnum > 0 and not a.attisdropped\n",
    "order by a.attnum"
);

/// One row of a range type: (subtype, operator class, collation, canonical,
/// subtype difference, multirange); "" where it is the default.
const RANGE: &str = concat!(
    "select pg_catalog.format_type(r.rngsubtype, null),\n",
    "  case when o.opcdefault then '' else o.opcname end,\n",
    "  case when r.rngcollation <> 0 and r.rngcollation <> s.typcollation\n",
    "    then pg_catalog.quote_ident(c.collname) else '' end,\n",
    "  case when r.rngcanonical = 0 then '' else r.rngcanonical::pg_catalog.regproc::text end,\n",
    "  case when r.rngsubdiff = 0 then '' else r.rngsubdiff::pg_catalog.regproc::text end,\n",
    "  coalesce(m.typname, '')\n",
    "from pg_catalog.pg_range r\n",
    "join pg_catalog.pg_type s on s.oid = r.rngsubtype\n",
    "join pg_catalog.pg_opclass o on o.oid = r.rngsubopc\n",
    "left join pg_catalog.pg_collation c on c.oid = r.rngcollation\n",
    "left join pg_catalog.pg_type m on m.oid = r.rngmultitypid\n",
    "where r.rngtypid = ",
    type_oid!()
);

pub fn reads(schema: &str, name: &str) -> Reads {
    let params = vec![schema.to_owned(), name.to_owned()];
    [TYPE, LABELS, ATTRIBUTES, RANGE]
        .into_iter()
        .map(|sql| (sql, params.clone()))
        .collect()
}

/// CREATE TYPE with its owner and comment, from the rows of [`reads`].
pub fn create(
    schema: &str,
    name: &str,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let row = rows[0]
        .first()
        .ok_or_else(|| format!("The type {schema}.{name} no longer exists."))?;
    let target = qualified(schema, name, o.quote);
    let indent = " ".repeat(o.indent);
    let lines = |items: Vec<String>| format!("\n{indent}{}\n", items.join(&format!(",\n{indent}")));
    let create = match text(row, 0).as_str() {
        "e" => {
            let labels = rows[1].iter().map(|r| literal(&text(r, 0))).collect();
            format!("CREATE TYPE {target} AS ENUM ({})", lines(labels))
        }
        "c" => {
            let attributes = rows[2]
                .iter()
                .map(|r| {
                    let collation = text(r, 2);
                    let mut attribute =
                        format!("{} {}", ddl::name(&text(r, 0), o.quote), text(r, 1));
                    if !collation.is_empty() {
                        attribute.push_str(&format!(" COLLATE {collation}"));
                    }
                    attribute
                })
                .collect();
            format!("CREATE TYPE {target} AS ({})", lines(attributes))
        }
        "r" => {
            let range = rows[3]
                .first()
                .ok_or_else(|| format!("The range type {schema}.{name} could not be read."))?;
            let mut options = vec![format!("SUBTYPE = {}", text(range, 0))];
            for (ix, option) in [
                (1, "SUBTYPE_OPCLASS"),
                (2, "COLLATION"),
                (3, "CANONICAL"),
                (4, "SUBTYPE_DIFF"),
            ] {
                let value = text(range, ix);
                if !value.is_empty() {
                    options.push(format!("{option} = {value}"));
                }
            }
            let multirange = text(range, 5);
            if !multirange.is_empty() && multirange != default_multirange(name) {
                options.push(format!(
                    "MULTIRANGE_TYPE_NAME = {}",
                    qualified(schema, &multirange, o.quote)
                ));
            }
            format!("CREATE TYPE {target} AS RANGE ({})", lines(options))
        }
        "b" => {
            let mut options = Vec::new();
            for (ix, option) in [(3, "INPUT"), (4, "OUTPUT"), (5, "RECEIVE"), (6, "SEND")] {
                let value = text(row, ix);
                if !value.is_empty() && value != "-" {
                    options.push(format!("{option} = {value}"));
                }
            }
            let length = text(row, 7);
            options.push(match length.as_str() {
                "-1" => "INTERNALLENGTH = VARIABLE".to_owned(),
                _ => format!("INTERNALLENGTH = {length}"),
            });
            if text(row, 8) == "1" {
                options.push("PASSEDBYVALUE".to_owned());
            }
            options.push(format!("ALIGNMENT = {}", alignment(&text(row, 9))));
            options.push(format!("STORAGE = {}", storage(&text(row, 10))));
            format!("CREATE TYPE {target} ({})", lines(options))
        }
        "m" => {
            return Err(format!(
                "The multirange type {schema}.{name} is made with its range type."
            ));
        }
        kind => return Err(format!("{schema}.{name} is a type of kind '{kind}'.")),
    };
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop(schema, name, o));
    }
    statements.push(create);
    statements.push(format!(
        "ALTER TYPE {target} OWNER TO {}",
        ddl::name(&text(row, 1), o.quote)
    ));
    let comment = text(row, 2);
    if !comment.is_empty() {
        statements.push(format!("COMMENT ON TYPE {target} IS {}", literal(&comment)));
    }
    Ok(statements)
}

/// What PostgreSQL names a range type's multirange when not told.
fn default_multirange(range: &str) -> String {
    match range.find("range") {
        Some(at) => format!("{}multirange{}", &range[..at], &range[at + 5..]),
        None => format!("{range}_multirange"),
    }
}

fn alignment(code: &str) -> &'static str {
    match code {
        "c" => "char",
        "s" => "int2",
        "i" => "int4",
        _ => "double",
    }
}

fn storage(code: &str) -> &'static str {
    match code {
        "p" => "plain",
        "e" => "external",
        "m" => "main",
        _ => "extended",
    }
}

pub fn drop(schema: &str, name: &str, o: &ScriptOptions) -> String {
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    format!("DROP TYPE {exists}{}", qualified(schema, name, o.quote))
}

/// What Create Datatype opens with.
pub fn template(schema: &str, quote: Quote) -> String {
    format!(
        "CREATE TYPE {}.new_type AS ENUM (\n    'first',\n    'second'\n)",
        ddl::name(schema, quote)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_multiranges_as_postgres_does() {
        assert_eq!(default_multirange("level_range"), "level_multirange");
        assert_eq!(default_multirange("span"), "span_multirange");
    }
}
