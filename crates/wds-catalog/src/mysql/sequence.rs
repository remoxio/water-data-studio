//! Sequences of MariaDB: their numbers, comment and grants. A sequence is a
//! table to MariaDB, so it is renamed, commented and granted as one.

use super::alter::alter_grants;
use super::ddl;
use super::table::{MARIADB_GRANTS, literal, privilege_rows};
use crate::forms::{SequenceDef, SequenceFeatures};
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list};
use crate::tree::text;
use crate::{Quote, Row};

/// One row: (type, start, increment, minimum, maximum, cycle, comment).
/// Takes the database and name.
const SEQUENCE: &str = "\
select s.data_type, cast(s.start_value as char), cast(s.increment as char),
  cast(s.minimum_value as char), cast(s.maximum_value as char),
  if(s.cycle_option = 1, '1', '0'), t.table_comment
from information_schema.sequences s
join information_schema.tables t
  on t.table_schema = s.sequence_schema and t.table_name = s.sequence_name
where s.sequence_schema = ? and s.sequence_name = ?";

/// One row: the cache size, which only the sequence itself has; fails when
/// it is gone, as EXECUTE IMMEDIATE takes no subquery to check first. Takes
/// the database and name.
const CACHE: &str = "\
execute immediate concat('select cast(cache_size as char) from `',
  replace(?, '`', '``'), '`.`', replace(?, '`', '``'), '`')";

pub const PRIVILEGES: [Privilege; 4] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Alter,
    Privilege::Drop,
];

pub const FEATURES: SequenceFeatures = SequenceFeatures {
    data_types: &[
        "tinyint",
        "smallint",
        "mediumint",
        "int",
        "bigint",
        "tinyint unsigned",
        "smallint unsigned",
        "mediumint unsigned",
        "int unsigned",
        "bigint unsigned",
    ],
    retypes: true,
    alters_start: true,
    owned_by: false,
    caches_none: false,
};

pub fn reads(database: &str, name: &str) -> Reads {
    let params = vec![database.to_owned(), name.to_owned()];
    vec![
        (SEQUENCE, params.clone()),
        (CACHE, params.clone()),
        (MARIADB_GRANTS, params),
    ]
}

pub fn def(database: &str, name: &str, rows: &[Vec<Row>]) -> Option<SequenceDef> {
    let row = rows[0].first()?;
    Some(SequenceDef {
        schema: database.to_owned(),
        name: name.to_owned(),
        data_type: text(row, 0),
        start: text(row, 1),
        increment: text(row, 2),
        minimum: text(row, 3),
        maximum: text(row, 4),
        cycle: text(row, 5) == "1",
        comment: text(row, 6),
        cache: rows[1].first().map(|row| text(row, 0)).unwrap_or_default(),
        grants: grant_list(&privilege_rows(&rows[2], 1), &PRIVILEGES),
        ..Default::default()
    })
}

pub fn create(def: &SequenceDef, quote: Quote) -> Vec<String> {
    let mut options = Vec::new();
    for (clause, value) in [
        ("AS", &def.data_type),
        ("START WITH", &def.start),
        ("INCREMENT BY", &def.increment),
        ("MINVALUE", &def.minimum),
        ("MAXVALUE", &def.maximum),
        ("CACHE", &def.cache),
    ] {
        if !value.trim().is_empty() {
            options.push(format!("{clause} {}", value.trim()));
        }
    }
    if def.cycle {
        options.push("CYCLE".into());
    }
    if !def.comment.is_empty() {
        options.push(format!("COMMENT = {}", literal(&def.comment)));
    }
    vec![
        std::iter::once(format!(
            "CREATE SEQUENCE {}",
            ddl::qualified(&def.schema, &def.name, quote)
        ))
        .chain(options)
        .collect::<Vec<_>>()
        .join("\n    "),
    ]
}

/// The type changes in an ALTER of its own.
pub fn alter(old: &SequenceDef, new: &SequenceDef, quote: Quote) -> Vec<String> {
    let changed = |a: &str, b: &str| a.trim() != b.trim();
    let mut sequence = ddl::qualified(&old.schema, &old.name, quote);
    let mut statements = Vec::new();
    if changed(&old.data_type, &new.data_type) && !new.data_type.trim().is_empty() {
        statements.push(format!(
            "ALTER SEQUENCE {sequence} AS {}",
            new.data_type.trim()
        ));
    }
    let mut options = Vec::new();
    for (clause, before, after, none) in [
        ("START WITH", &old.start, &new.start, None),
        ("INCREMENT BY", &old.increment, &new.increment, None),
        ("MINVALUE", &old.minimum, &new.minimum, Some("NO MINVALUE")),
        ("MAXVALUE", &old.maximum, &new.maximum, Some("NO MAXVALUE")),
        ("CACHE", &old.cache, &new.cache, None),
    ] {
        if !changed(before, after) {
            continue;
        }
        match (after.trim(), none) {
            ("", Some(none)) => options.push(none.to_owned()),
            ("", None) => {}
            (value, _) => options.push(format!("{clause} {value}")),
        }
    }
    if new.cycle != old.cycle {
        options.push(if new.cycle { "CYCLE" } else { "NOCYCLE" }.into());
    }
    if !new.restart.trim().is_empty() {
        options.push(format!("RESTART WITH {}", new.restart.trim()));
    }
    if !options.is_empty() {
        statements.push(format!("ALTER SEQUENCE {sequence} {}", options.join(" ")));
    }
    if new.name != old.name {
        let renamed = ddl::qualified(&old.schema, &new.name, quote);
        statements.push(format!("RENAME TABLE {sequence} TO {renamed}"));
        sequence = renamed;
    }
    if new.comment != old.comment {
        statements.push(format!(
            "ALTER TABLE {sequence} COMMENT = {}",
            literal(&new.comment)
        ));
    }
    statements.extend(alter_grants(&sequence, &old.grants, &new.grants));
    statements
}

pub fn drop(database: &str, name: &str, quote: Quote) -> String {
    format!("DROP SEQUENCE {}", ddl::qualified(database, name, quote))
}

/// Script Object of a sequence, from the rows of [`reads`]. ALTER writes
/// what it has now, to be changed; it does not restart it.
pub fn script(
    database: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let mut def = def(database, name, rows)
        .ok_or_else(|| format!("The sequence {database}.{name} no longer exists."))?;
    let database = if o.qualify { database } else { "" };
    def.schema = database.to_owned();
    let sequence = ddl::qualified(database, name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP SEQUENCE {exists}{sequence}");
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant => alter_grants(&sequence, &[], &def.grants),
        Verb::Revoke => alter_grants(&sequence, &def.grants, &[]),
        Verb::Alter => {
            let mut options = Vec::new();
            for (clause, value) in [
                ("INCREMENT BY", &def.increment),
                ("MINVALUE", &def.minimum),
                ("MAXVALUE", &def.maximum),
                ("START WITH", &def.start),
                ("CACHE", &def.cache),
            ] {
                if !value.is_empty() {
                    options.push(format!("{clause} {value}"));
                }
            }
            options.push(if def.cycle { "CYCLE" } else { "NOCYCLE" }.into());
            let gap = format!("\n{}", " ".repeat(o.indent));
            vec![format!(
                "ALTER SEQUENCE {sequence}{gap}{}",
                options.join(&gap)
            )]
        }
        _ => {
            let mut statements = if o.drop_first { vec![drop] } else { Vec::new() };
            statements.extend(create(&def, o.quote));
            statements
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alters_the_type_on_its_own() {
        let old = SequenceDef {
            schema: "waterdata".into(),
            name: "alert_number_seq".into(),
            data_type: "bigint".into(),
            start: "1000".into(),
            increment: "1".into(),
            cache: "20".into(),
            ..Default::default()
        };
        assert_eq!(
            create(&old, Quote::Needed),
            [
                "CREATE SEQUENCE waterdata.alert_number_seq\n    AS bigint\n    START WITH 1000\n    INCREMENT BY 1\n    CACHE 20"
            ]
        );
        let new = SequenceDef {
            name: "alert_no_seq".into(),
            data_type: "int".into(),
            restart: "1".into(),
            comment: "Alert numbers".into(),
            ..old.clone()
        };
        assert_eq!(
            alter(&old, &new, Quote::Needed),
            [
                "ALTER SEQUENCE waterdata.alert_number_seq AS int",
                "ALTER SEQUENCE waterdata.alert_number_seq RESTART WITH 1",
                "RENAME TABLE waterdata.alert_number_seq TO waterdata.alert_no_seq",
                "ALTER TABLE waterdata.alert_no_seq COMMENT = 'Alert numbers'",
            ]
        );
    }
}
