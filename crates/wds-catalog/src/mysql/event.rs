//! Scheduled events of MySQL and MariaDB. ALTER EVENT changes each part,
//! so Alter is one statement.

use super::ddl;
use super::table::literal;
use crate::forms::EventDef;
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::tree::text;
use crate::{Quote, Row};

/// One row: (type, at, interval value, interval unit, starts, ends,
/// status, on completion, comment, body). Takes the database and name.
const EVENT: &str = "\
select event_type, coalesce(cast(execute_at as char), ''), coalesce(interval_value, ''),
  coalesce(interval_field, ''), coalesce(cast(starts as char), ''), coalesce(cast(ends as char), ''),
  status, on_completion, event_comment, event_definition
from information_schema.events where event_schema = ? and event_name = ?";

pub fn reads(database: &str, name: &str) -> Reads {
    vec![(EVENT, vec![database.to_owned(), name.to_owned()])]
}

/// The schedule as ON SCHEDULE takes it.
fn schedule(row: &Row) -> String {
    if text(row, 0) == "ONE TIME" {
        return format!("AT {}", literal(&text(row, 1)));
    }
    let value = text(row, 2);
    let value = if value.chars().all(|c| c.is_ascii_digit()) {
        value
    } else {
        literal(&value)
    };
    let mut schedule = format!("EVERY {value} {}", text(row, 3));
    for (clause, ix) in [("STARTS", 4), ("ENDS", 5)] {
        if !text(row, ix).is_empty() {
            schedule.push_str(&format!(" {clause} {}", literal(&text(row, ix))));
        }
    }
    schedule
}

pub fn def(database: &str, name: &str, rows: &[Vec<Row>]) -> Option<EventDef> {
    let row = rows[0].first()?;
    Some(EventDef {
        schema: database.to_owned(),
        name: name.to_owned(),
        schedule: schedule(row),
        preserve: text(row, 7) == "PRESERVE",
        status: match text(row, 6).as_str() {
            "DISABLED" => "DISABLE",
            "SLAVESIDE_DISABLED" => "DISABLE ON SLAVE",
            _ => "ENABLE",
        }
        .to_owned(),
        comment: text(row, 8),
        body: text(row, 9),
    })
}

fn completion(def: &EventDef) -> &'static str {
    if def.preserve {
        "ON COMPLETION PRESERVE"
    } else {
        "ON COMPLETION NOT PRESERVE"
    }
}

fn status(def: &EventDef) -> &str {
    match def.status.trim() {
        "" => "ENABLE",
        status => status,
    }
}

pub fn create(def: &EventDef, quote: Quote) -> Vec<String> {
    let mut lines = vec![
        format!(
            "CREATE EVENT {}",
            ddl::qualified(&def.schema, &def.name, quote)
        ),
        format!("ON SCHEDULE {}", def.schedule.trim()),
        completion(def).to_owned(),
        status(def).to_owned(),
    ];
    if !def.comment.trim().is_empty() {
        lines.push(format!("COMMENT {}", literal(def.comment.trim())));
    }
    lines.push(format!("DO {}", def.body.trim()));
    vec![lines.join("\n")]
}

pub fn alter(old: &EventDef, new: &EventDef, quote: Quote) -> Vec<String> {
    let mut clauses = Vec::new();
    if old.schedule.trim() != new.schedule.trim() {
        clauses.push(format!("ON SCHEDULE {}", new.schedule.trim()));
    }
    if old.preserve != new.preserve {
        clauses.push(completion(new).to_owned());
    }
    if old.name != new.name {
        clauses.push(format!(
            "RENAME TO {}",
            ddl::qualified(&old.schema, &new.name, quote)
        ));
    }
    if status(old) != status(new) {
        clauses.push(status(new).to_owned());
    }
    if old.comment.trim() != new.comment.trim() {
        clauses.push(format!("COMMENT {}", literal(new.comment.trim())));
    }
    if old.body.trim() != new.body.trim() {
        clauses.push(format!("DO {}", new.body.trim()));
    }
    if clauses.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "ALTER EVENT {}\n{}",
        ddl::qualified(&old.schema, &old.name, quote),
        clauses.join("\n")
    )]
}

pub fn drop(database: &str, name: &str, quote: Quote) -> String {
    format!("DROP EVENT {}", ddl::qualified(database, name, quote))
}

/// Script Object: CREATE, an ALTER of every part, and DROP.
pub fn script(
    database: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let mut def = def(database, name, rows)
        .ok_or_else(|| format!("The event {database}.{name} no longer exists."))?;
    let database = if o.qualify { database } else { "" };
    def.schema = database.to_owned();
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!(
        "DROP EVENT {exists}{}",
        ddl::qualified(database, name, o.quote)
    );
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Alter => vec![format!(
            "ALTER EVENT {}\nON SCHEDULE {}\n{}\n{}\nCOMMENT {}\nDO {}",
            ddl::qualified(database, name, o.quote),
            def.schedule,
            completion(&def),
            status(&def),
            literal(&def.comment),
            def.body
        )],
        _ if o.drop_first => [vec![drop], create(&def, o.quote)].concat(),
        _ => create(&def, o.quote),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_alters() {
        let def = EventDef {
            schema: "waterdata".into(),
            name: "purge_rows".into(),
            schedule: "EVERY 1 WEEK".into(),
            status: "DISABLE".into(),
            comment: "Old rows".into(),
            body: "delete from station_audit".into(),
            ..EventDef::default()
        };
        assert_eq!(
            create(&def, Quote::Needed),
            [
                "CREATE EVENT waterdata.purge_rows\nON SCHEDULE EVERY 1 WEEK\nON COMPLETION NOT PRESERVE\nDISABLE\nCOMMENT 'Old rows'\nDO delete from station_audit"
            ]
        );
        let changed = EventDef {
            name: "purge_audit".into(),
            status: "ENABLE".into(),
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &changed, Quote::Needed),
            ["ALTER EVENT waterdata.purge_rows\nRENAME TO waterdata.purge_audit\nENABLE"]
        );
    }
}
