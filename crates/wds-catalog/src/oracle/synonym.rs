//! Synonyms of Oracle, a schema's own or public. CREATE OR REPLACE changes
//! one in place; a renamed one is made under its new name and the old one
//! dropped. Grants go to the object it stands for, not to it.

use super::ddl;
use crate::forms::SynonymDef;
use crate::scripts::Reads;
use crate::tree::text;
use crate::{Quote, Row};

pub const PARTS: &[&str] = &["Object Schema:", "Object:", "Database Link:"];

/// Where public synonyms are listed.
pub const PUBLIC: &str = "PUBLIC";

/// One row: the schema, object and database link it stands for. Takes the
/// schema and name.
const SYNONYM: &str = "\
select table_owner, table_name, db_link from all_synonyms where owner = ? and synonym_name = ?";

pub fn reads(schema: &str, name: &str) -> Reads {
    vec![(SYNONYM, vec![schema.to_owned(), name.to_owned()])]
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SynonymDef> {
    let row = rows[0].first()?;
    Some(SynonymDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        public: schema == PUBLIC,
        target: (0..3).map(|ix| text(row, ix)).collect(),
        ..SynonymDef::default()
    })
}

/// `[PUBLIC] SYNONYM name`.
fn synonym(def: &SynonymDef, name: &str, quote: Quote) -> String {
    if def.public {
        format!("PUBLIC SYNONYM {}", ddl::name(name, quote))
    } else {
        format!("SYNONYM {}", ddl::qualified(&def.schema, name, quote))
    }
}

fn target(def: &SynonymDef, quote: Quote) -> String {
    let part = |ix: usize| def.target.get(ix).map_or("", |p| p.trim());
    let object = ddl::qualified(part(0), part(1), quote);
    match part(2) {
        "" => object,
        link => format!("{object}@{link}"),
    }
}

fn create_as(def: &SynonymDef, name: &str, quote: Quote) -> String {
    format!(
        "CREATE OR REPLACE {} FOR {}",
        synonym(def, name, quote),
        target(def, quote)
    )
}

pub fn create(def: &SynonymDef, quote: Quote) -> Vec<String> {
    vec![create_as(def, &def.name, quote)]
}

pub fn drop(schema: &str, name: &str, quote: Quote) -> String {
    let def = SynonymDef {
        schema: schema.to_owned(),
        public: schema == PUBLIC,
        ..SynonymDef::default()
    };
    format!("DROP {}", synonym(&def, name, quote))
}

pub fn alter(old: &SynonymDef, new: &SynonymDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    if old.name != new.name || target(old, quote) != target(new, quote) {
        statements.push(create_as(new, &new.name, quote));
    }
    if old.name != new.name {
        statements.push(drop(&old.schema, &old.name, quote));
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_private_and_public_synonyms() {
        let def = SynonymDef {
            schema: "HYDRO".into(),
            name: "READINGS".into(),
            target: vec!["HYDRO".into(), "MEASUREMENTS".into(), "".into()],
            ..SynonymDef::default()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            ["CREATE OR REPLACE SYNONYM HYDRO.READINGS FOR HYDRO.MEASUREMENTS"]
        );
        let public = SynonymDef {
            schema: PUBLIC.into(),
            public: true,
            target: vec!["HYDRO".into(), "STATIONS".into(), "REMOTE".into()],
            ..def.clone()
        };
        assert_eq!(
            alter(
                &public,
                &SynonymDef {
                    name: "GAUGES".into(),
                    ..public.clone()
                },
                Quote::Needed
            ),
            [
                "CREATE OR REPLACE PUBLIC SYNONYM GAUGES FOR HYDRO.STATIONS@REMOTE",
                "DROP PUBLIC SYNONYM READINGS"
            ]
        );
    }
}
