//! Oracle's sequences as their form edits them. Oracle keeps no start value
//! once a sequence is made: Restart With moves it on.

use super::ddl;
use crate::forms::{SequenceDef, SequenceFeatures};
use crate::scripts::Reads;
use crate::table::Grant;
use crate::tree::text;
use crate::{Quote, Row};

pub const FEATURES: SequenceFeatures = SequenceFeatures {
    data_types: &[],
    retypes: false,
    alters_start: false,
    owned_by: false,
    caches_none: true,
};

/// One row: (increment, minimum, maximum, 'Y' to cycle, cache, the next
/// value it keeps). Takes the schema and the sequence.
const SEQUENCE: &str = "\
select increment_by, min_value, max_value, cycle_flag, cache_size, last_number
from all_sequences where sequence_owner = ? and sequence_name = ?";

pub fn reads(schema: &str, name: &str, grants: &'static str) -> Reads {
    let named = vec![schema.to_owned(), name.to_owned()];
    vec![(SEQUENCE, named.clone()), (grants, named)]
}

pub fn def(schema: &str, name: &str, rows: &[Vec<Row>], grants: Vec<Grant>) -> Option<SequenceDef> {
    let row = rows.first()?.first()?;
    Some(SequenceDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        increment: text(row, 0),
        minimum: text(row, 1),
        maximum: text(row, 2),
        cycle: text(row, 3) == "Y",
        cache: text(row, 4),
        current: text(row, 5),
        grants,
        ..SequenceDef::default()
    })
}

/// Its options; `None` where it keeps one as it is.
fn options(def: &SequenceDef, start: bool) -> Vec<String> {
    let mut options = Vec::new();
    if start && !def.start.trim().is_empty() {
        options.push(format!("START WITH {}", def.start.trim()));
    }
    for (clause, value, none) in [
        ("INCREMENT BY", &def.increment, None),
        ("MINVALUE", &def.minimum, Some("NOMINVALUE")),
        ("MAXVALUE", &def.maximum, Some("NOMAXVALUE")),
    ] {
        match (value.trim(), none) {
            ("", Some(none)) => options.push(none.to_owned()),
            ("", None) => {}
            (value, _) => options.push(format!("{clause} {value}")),
        }
    }
    options.push(match def.cache.trim() {
        "0" => "NOCACHE".to_owned(),
        "" => String::new(),
        cache => format!("CACHE {cache}"),
    });
    options.push(if def.cycle { "CYCLE" } else { "NOCYCLE" }.into());
    options.retain(|o| !o.is_empty());
    options
}

pub fn create(def: &SequenceDef, quote: Quote) -> String {
    std::iter::once(format!(
        "CREATE SEQUENCE {}",
        ddl::qualified(&def.schema, &def.name, quote)
    ))
    .chain(options(def, true))
    .collect::<Vec<_>>()
    .join("\n    ")
}

pub fn alter(old: &SequenceDef, new: &SequenceDef, quote: Quote) -> Result<Vec<String>, String> {
    if old.name != new.name {
        return Err(
            "Oracle renames a sequence only in a session of its owner: run RENAME there.".into(),
        );
    }
    if old.start.trim() != new.start.trim() && !new.start.trim().is_empty() {
        return Err(
            "Oracle keeps no start value to change: Restart With moves the sequence on.".into(),
        );
    }
    let before = options(old, false);
    let mut changed: Vec<String> = options(new, false)
        .into_iter()
        .filter(|o| !before.contains(o))
        .collect();
    if !new.restart.trim().is_empty() {
        changed.push(format!("RESTART START WITH {}", new.restart.trim()));
    }
    if changed.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "ALTER SEQUENCE {} {}",
        ddl::qualified(&old.schema, &old.name, quote),
        changed.join(" ")
    )])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alters_what_changed() {
        let old = SequenceDef {
            schema: "HYDRO".into(),
            name: "S".into(),
            increment: "1".into(),
            minimum: "1".into(),
            maximum: "9999999999".into(),
            cache: "20".into(),
            ..SequenceDef::default()
        };
        assert_eq!(
            create(&old, Quote::Needed),
            "CREATE SEQUENCE HYDRO.S\n    INCREMENT BY 1\n    MINVALUE 1\n    MAXVALUE 9999999999\n    CACHE 20\n    NOCYCLE"
        );
        let new = SequenceDef {
            cache: "0".into(),
            cycle: true,
            restart: "100".into(),
            ..old.clone()
        };
        assert_eq!(
            alter(&old, &new, Quote::Needed).unwrap(),
            ["ALTER SEQUENCE HYDRO.S NOCACHE CYCLE RESTART START WITH 100"]
        );
    }
}
