//! Synonyms of SQL Server: another name for an object, here or on a
//! linked server. They cannot be altered, so a changed one is dropped and
//! made again in the form's transaction, and its grants given again.

use super::alter::alter_grants;
use super::{ddl, table};
use crate::forms::SynonymDef;
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list};
use crate::tree::text;
use crate::{Quote, Row};

pub const PARTS: &[&str] = &["Server:", "Database:", "Schema:", "Object:"];

pub const PRIVILEGES: [Privilege; 8] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::Execute,
    Privilege::Control,
    Privilege::TakeOwnership,
    Privilege::ViewDefinition,
];

/// One row: the server, database, schema and object it stands for, empty
/// where its name leaves them out. Takes the schema and name.
const SYNONYM: &str = "\
select coalesce(parsename(base_object_name, 4), ''), coalesce(parsename(base_object_name, 3), ''),
  coalesce(parsename(base_object_name, 2), ''), coalesce(parsename(base_object_name, 1), '')
from sys.synonyms where schema_id = schema_id(?) and name = ?";

pub fn reads(schema: &str, name: &str) -> Reads {
    let named = vec![schema.to_owned(), name.to_owned()];
    vec![(SYNONYM, named.clone()), (table::GRANTS, named)]
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SynonymDef> {
    let row = rows[0].first()?;
    Some(SynonymDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        target: (0..4).map(|ix| text(row, ix)).collect(),
        grants: grant_list(&rows[1], &PRIVILEGES),
        ..SynonymDef::default()
    })
}

/// The object's name from its first given part on; parts left out in
/// between stay empty, as in `waterdata..stations`.
fn target(parts: &[String], quote: Quote) -> String {
    let first = parts
        .iter()
        .position(|p| !p.trim().is_empty())
        .unwrap_or(parts.len());
    parts[first..]
        .iter()
        .map(|p| match p.trim() {
            "" => String::new(),
            part => ddl::name(part, quote),
        })
        .collect::<Vec<_>>()
        .join(".")
}

fn create_one(def: &SynonymDef, quote: Quote) -> String {
    format!(
        "CREATE SYNONYM {} FOR {}",
        ddl::qualified(&def.schema, &def.name, quote),
        target(&def.target, quote)
    )
}

pub fn create(def: &SynonymDef, quote: Quote) -> Vec<String> {
    let name = ddl::qualified(&def.schema, &def.name, quote);
    let mut statements = vec![create_one(def, quote)];
    statements.extend(alter_grants(&name, &[], &def.grants, quote));
    statements
}

pub fn drop(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP SYNONYM {}", ddl::qualified(schema, name, quote))
}

pub fn alter(old: &SynonymDef, new: &SynonymDef, quote: Quote) -> Vec<String> {
    if old.name != new.name || target(&old.target, quote) != target(&new.target, quote) {
        let mut statements = vec![drop(&old.schema, &old.name, quote)];
        statements.extend(create(new, quote));
        return statements;
    }
    let name = ddl::qualified(&old.schema, &old.name, quote);
    alter_grants(&name, &old.grants, &new.grants, quote)
}

pub fn script(
    schema: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let def = def(schema, name, rows)
        .ok_or_else(|| format!("The synonym {schema}.{name} no longer exists."))?;
    let qualified = ddl::qualified(schema, name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP SYNONYM {exists}{qualified}");
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant => alter_grants(&qualified, &[], &def.grants, o.quote),
        Verb::Revoke => alter_grants(&qualified, &def.grants, &[], o.quote),
        _ if o.drop_first => vec![drop, create_one(&def, o.quote)],
        _ => vec![create_one(&def, o.quote)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_what_it_stands_for() {
        let def = SynonymDef {
            schema: "hydro".into(),
            name: "readings".into(),
            target: vec![
                "".into(),
                "waterdata".into(),
                "".into(),
                "measurements".into(),
            ],
            ..SynonymDef::default()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            ["CREATE SYNONYM hydro.readings FOR waterdata..measurements"]
        );
        let moved = SynonymDef {
            target: vec!["".into(), "".into(), "hydro".into(), "stations".into()],
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &moved, Quote::Needed),
            [
                "DROP SYNONYM hydro.readings",
                "CREATE SYNONYM hydro.readings FOR hydro.stations"
            ]
        );
    }
}
