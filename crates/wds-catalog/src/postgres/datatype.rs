//! PostgreSQL's own types: enum, composite, range and base types, scripted
//! and as their form makes and alters them. A multirange type comes with
//! its range type.

use super::table::{alter_grants, grantee, literal, qualified};
use super::text;
use crate::Row;
use crate::forms::{TypeDef, TypeKind, TypePart};
use crate::postgres::ddl::{self, Quote};
use crate::scripts::{Reads, ScriptOptions};
use crate::table::{Privilege, grant_list};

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

/// An ALTER TYPE to fill in, as the type's kind takes one: a value after
/// the last, an attribute, else a new name.
pub fn alter_script(
    schema: &str,
    name: &str,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let row = rows[0]
        .first()
        .ok_or_else(|| format!("The type {schema}.{name} no longer exists."))?;
    let change = match text(row, 0).as_str() {
        "e" => match rows[1].last() {
            Some(last) => format!("ADD VALUE '<NEW_VALUE>' AFTER {}", literal(&text(last, 0))),
            None => "ADD VALUE '<NEW_VALUE>'".to_owned(),
        },
        "c" => "ADD ATTRIBUTE <ATTRIBUTE_NAME> <DATATYPE>".to_owned(),
        _ => "RENAME TO <NEW_NAME>".to_owned(),
    };
    Ok(vec![format!(
        "ALTER TYPE {}\n{}{change}",
        qualified(schema, name, o.quote),
        " ".repeat(o.indent)
    )])
}

/// What [`grant_script`] reads: the grants.
pub fn grant_reads(schema: &str, name: &str) -> Reads {
    vec![(GRANTS, vec![schema.to_owned(), name.to_owned()])]
}

/// GRANT (or REVOKE) of the USAGE granted on the type, by grantee; none
/// when nothing is granted.
pub fn grant_script(
    schema: &str,
    name: &str,
    rows: &[Row],
    grant: bool,
    o: &ScriptOptions,
) -> Vec<String> {
    let target = format!("TYPE {}", qualified(schema, name, o.quote));
    usage_script(&target, rows, grant, o)
}

/// GRANT (or REVOKE) of the USAGE on `target` ("TYPE hydro.t") the rows
/// of a grants read have.
pub(super) fn usage_script(
    target: &str,
    rows: &[Row],
    grant: bool,
    o: &ScriptOptions,
) -> Vec<String> {
    grant_list(rows, &PRIVILEGES)
        .iter()
        .flat_map(|g| {
            let to = grantee(&g.grantee, o.quote);
            g.privileges
                .values()
                .map(move |&option| match (grant, option) {
                    (true, false) => format!("GRANT USAGE ON {target} TO {to}"),
                    (true, true) => format!("GRANT USAGE ON {target} TO {to} WITH GRANT OPTION"),
                    (false, false) => format!("REVOKE USAGE ON {target} FROM {to}"),
                    (false, true) => format!("REVOKE USAGE ON {target} FROM {to} CASCADE"),
                })
        })
        .collect()
}

pub fn drop(schema: &str, name: &str, o: &ScriptOptions) -> String {
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    format!("DROP TYPE {exists}{}", qualified(schema, name, o.quote))
}

/// (grantee, privilege, grantable) but the owner's. Takes the schema and
/// name.
const GRANTS: &str = concat!(
    "select case when x.grantee = 0 then 'PUBLIC' else pg_catalog.pg_get_userbyid(x.grantee) end,\n",
    "  x.privilege_type, case when x.is_grantable then '1' else '0' end\n",
    "from pg_catalog.pg_type t\n",
    "cross join lateral pg_catalog.aclexplode(t.typacl) x\n",
    "where t.oid = ",
    type_oid!(),
    " and x.grantee <> t.typowner\n",
    "order by 1, 2"
);

pub const PRIVILEGES: [Privilege; 1] = [Privilege::Usage];

/// What [`def`] reads: [`reads`] and the grants.
pub fn form_reads(schema: &str, name: &str) -> Reads {
    let mut reads = reads(schema, name);
    reads.push((GRANTS, vec![schema.to_owned(), name.to_owned()]));
    reads
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<TypeDef> {
    let row = rows[0].first()?;
    let kind = match text(row, 0).as_str() {
        "e" => TypeKind::Enum,
        "c" => TypeKind::Composite,
        "r" => TypeKind::Range,
        _ => TypeKind::Other,
    };
    let part = |name: String, data_type: String, collation: String| TypePart {
        original: Some(name.clone()),
        name,
        data_type,
        collation,
    };
    let parts = match kind {
        TypeKind::Enum => rows[1]
            .iter()
            .map(|r| part(text(r, 0), String::new(), String::new()))
            .collect(),
        TypeKind::Composite => rows[2]
            .iter()
            .map(|r| part(text(r, 0), text(r, 1), text(r, 2)))
            .collect(),
        _ => Vec::new(),
    };
    Some(TypeDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        kind,
        parts,
        subtype: rows[3].first().map(|r| text(r, 0)).unwrap_or_default(),
        comment: text(row, 2),
        grants: grant_list(&rows[4], &PRIVILEGES),
        ..TypeDef::default()
    })
}

fn attribute(part: &TypePart, quote: Quote) -> String {
    let mut attribute = format!("{} {}", ddl::name(&part.name, quote), part.data_type.trim());
    if !part.collation.is_empty() {
        attribute.push_str(&format!(" COLLATE {}", part.collation));
    }
    attribute
}

fn comment_on(target: &str, comment: &str) -> String {
    let comment = if comment.is_empty() {
        "NULL".to_owned()
    } else {
        literal(comment)
    };
    format!("COMMENT ON TYPE {target} IS {comment}")
}

pub fn create_def(def: &TypeDef, quote: Quote) -> Vec<String> {
    let target = qualified(&def.schema, &def.name, quote);
    let lines = |items: Vec<String>| format!("\n    {}\n", items.join(",\n    "));
    let create = match def.kind {
        TypeKind::Enum => {
            let values = def.parts.iter().map(|p| literal(&p.name)).collect();
            format!("CREATE TYPE {target} AS ENUM ({})", lines(values))
        }
        TypeKind::Composite => {
            let attributes = def.parts.iter().map(|p| attribute(p, quote)).collect();
            format!("CREATE TYPE {target} AS ({})", lines(attributes))
        }
        // PostgreSQL's kinds only.
        TypeKind::Range | TypeKind::Other | TypeKind::Alias | TypeKind::Table => format!(
            "CREATE TYPE {target} AS RANGE (\n    SUBTYPE = {}\n)",
            def.subtype.trim()
        ),
    };
    let mut statements = vec![create];
    if !def.comment.is_empty() {
        statements.push(comment_on(&target, &def.comment));
    }
    statements
}

/// An enum's values are only added and renamed: PostgreSQL drops none.
/// A composite type's attributes are added, dropped, renamed and given
/// another type. A range keeps its subtype.
pub fn alter_def(old: &TypeDef, new: &TypeDef, quote: Quote) -> Result<Vec<String>, String> {
    let mut target = qualified(&old.schema, &old.name, quote);
    let mut statements = Vec::new();
    let kept = |part: &TypePart| {
        part.original
            .as_ref()
            .is_some_and(|o| new.parts.iter().any(|p| p.original.as_ref() == Some(o)))
    };
    match old.kind {
        TypeKind::Enum => {
            if let Some(gone) = old.parts.iter().find(|p| !kept(p)) {
                return Err(format!(
                    "PostgreSQL cannot remove the value '{}' from an enum type.",
                    gone.name
                ));
            }
            for (ix, part) in new.parts.iter().enumerate() {
                match &part.original {
                    Some(original) if *original != part.name => statements.push(format!(
                        "ALTER TYPE {target} RENAME VALUE {} TO {}",
                        literal(original),
                        literal(&part.name)
                    )),
                    Some(_) => {}
                    // After the value before it, which is there by now; the
                    // first goes before the next.
                    None => statements.push(match ix.checked_sub(1) {
                        Some(before) => format!(
                            "ALTER TYPE {target} ADD VALUE {} AFTER {}",
                            literal(&part.name),
                            literal(&new.parts[before].name)
                        ),
                        None => match new.parts.get(1) {
                            Some(next) => format!(
                                "ALTER TYPE {target} ADD VALUE {} BEFORE {}",
                                literal(&part.name),
                                literal(&next.name)
                            ),
                            None => {
                                format!("ALTER TYPE {target} ADD VALUE {}", literal(&part.name))
                            }
                        },
                    }),
                }
            }
        }
        TypeKind::Composite => {
            for part in old.parts.iter().filter(|p| !kept(p)) {
                statements.push(format!(
                    "ALTER TYPE {target} DROP ATTRIBUTE {}",
                    ddl::name(&part.name, quote)
                ));
            }
            for part in &new.parts {
                let Some(before) = part
                    .original
                    .as_ref()
                    .and_then(|o| old.parts.iter().find(|p| p.original.as_ref() == Some(o)))
                else {
                    statements.push(format!(
                        "ALTER TYPE {target} ADD ATTRIBUTE {}",
                        attribute(part, quote)
                    ));
                    continue;
                };
                if before.name != part.name {
                    statements.push(format!(
                        "ALTER TYPE {target} RENAME ATTRIBUTE {} TO {}",
                        ddl::name(&before.name, quote),
                        ddl::name(&part.name, quote)
                    ));
                }
                if (before.data_type.trim(), &before.collation)
                    != (part.data_type.trim(), &part.collation)
                {
                    let mut change = format!(
                        "ALTER TYPE {target} ALTER ATTRIBUTE {} TYPE {}",
                        ddl::name(&part.name, quote),
                        part.data_type.trim()
                    );
                    if !part.collation.is_empty() {
                        change.push_str(&format!(" COLLATE {}", part.collation));
                    }
                    statements.push(change);
                }
            }
        }
        TypeKind::Range | TypeKind::Other | TypeKind::Alias | TypeKind::Table => {}
    }
    if new.name != old.name {
        statements.push(format!(
            "ALTER TYPE {target} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        target = qualified(&old.schema, &new.name, quote);
    }
    if new.comment != old.comment {
        statements.push(comment_on(&target, &new.comment));
    }
    statements.extend(alter_grants(
        &format!("TYPE {target}"),
        &old.grants,
        &new.grants,
        quote,
    ));
    Ok(statements)
}

pub fn drop_def(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP TYPE {}", qualified(schema, name, quote))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level() -> TypeDef {
        let value = |name: &str| TypePart {
            original: Some(name.into()),
            name: name.into(),
            ..Default::default()
        };
        TypeDef {
            schema: "hydro".into(),
            name: "alert_level".into(),
            kind: TypeKind::Enum,
            parts: vec![value("green"), value("yellow"), value("red")],
            ..Default::default()
        }
    }

    #[test]
    fn enums_take_and_rename_values() {
        let old = level();
        let mut new = old.clone();
        new.parts[2].name = "crimson".into();
        let added = |name: &str| TypePart {
            name: name.into(),
            ..Default::default()
        };
        new.parts.insert(0, added("blue"));
        new.parts.insert(3, added("orange"));
        assert_eq!(
            alter_def(&old, &new, Quote::Needed).unwrap(),
            [
                "ALTER TYPE hydro.alert_level ADD VALUE 'blue' BEFORE 'green'",
                "ALTER TYPE hydro.alert_level ADD VALUE 'orange' AFTER 'yellow'",
                "ALTER TYPE hydro.alert_level RENAME VALUE 'red' TO 'crimson'",
            ]
        );
        let mut fewer = old.clone();
        fewer.parts.remove(1);
        assert!(alter_def(&old, &fewer, Quote::Needed).is_err());
    }

    #[test]
    fn composites_change_attributes() {
        let attribute = |name: &str, data_type: &str| TypePart {
            original: Some(name.into()),
            name: name.into(),
            data_type: data_type.into(),
            collation: String::new(),
        };
        let old = TypeDef {
            schema: "hydro".into(),
            name: "geo_point".into(),
            kind: TypeKind::Composite,
            parts: vec![
                attribute("lat", "double precision"),
                attribute("lon", "double precision"),
            ],
            ..Default::default()
        };
        let mut new = old.clone();
        new.parts.remove(0);
        new.parts[0].name = "longitude".into();
        new.parts[0].data_type = "numeric".into();
        new.parts.push(TypePart {
            name: "alt".into(),
            data_type: "real".into(),
            ..Default::default()
        });
        new.name = "point".into();
        assert_eq!(
            alter_def(&old, &new, Quote::Needed).unwrap(),
            [
                "ALTER TYPE hydro.geo_point DROP ATTRIBUTE lat",
                "ALTER TYPE hydro.geo_point RENAME ATTRIBUTE lon TO longitude",
                "ALTER TYPE hydro.geo_point ALTER ATTRIBUTE longitude TYPE numeric",
                "ALTER TYPE hydro.geo_point ADD ATTRIBUTE alt real",
                "ALTER TYPE hydro.geo_point RENAME TO point",
            ]
        );
    }

    #[test]
    fn names_multiranges_as_postgres_does() {
        assert_eq!(default_multirange("level_range"), "level_multirange");
        assert_eq!(default_multirange("span"), "span_multirange");
    }
}
