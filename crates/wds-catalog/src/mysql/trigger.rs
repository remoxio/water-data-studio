//! Triggers of MySQL and MariaDB tables. Forms run in the trigger's
//! database, so names go without it.

use super::ddl;
use crate::forms::{TABLE_PLACEHOLDER, TriggerDef};
use crate::scripts::{Reads, ScriptOptions, Scripted, Verb};
use crate::tree::text;
use crate::{Quote, Row};

const DEFINITION: &str = "\
select action_timing, event_manipulation, action_orientation, action_statement
from information_schema.triggers
where trigger_schema = ? and event_object_table = ? and trigger_name = ?";

fn table_name(table: &str, quote: Quote) -> String {
    if table.is_empty() {
        TABLE_PLACEHOLDER.to_owned()
    } else {
        ddl::name(table, quote)
    }
}

pub fn new_body(table: &str, quote: Quote) -> String {
    format!(
        "BEFORE INSERT ON {}\nFOR EACH ROW\nBEGIN\nEND",
        table_name(table, quote)
    )
}

pub fn reads(database: &str, table: &str, name: &str) -> Reads {
    vec![(DEFINITION, vec![database.into(), table.into(), name.into()])]
}

/// The DEFINER and the order among the table's triggers are left out.
pub fn trigger_def(
    database: &str,
    table: &str,
    name: &str,
    rows: &[Vec<Row>],
    quote: Quote,
) -> Option<TriggerDef> {
    let row = rows.first()?.first()?;
    Some(TriggerDef {
        schema: database.into(),
        table: table.into(),
        name: name.into(),
        body: format!(
            "{} {} ON {}\nFOR EACH {}\n{}",
            text(row, 0),
            text(row, 1),
            table_name(table, quote),
            text(row, 2),
            text(row, 3)
        ),
    })
}

pub fn create(def: &TriggerDef, quote: Quote) -> String {
    format!(
        "CREATE TRIGGER {} {}",
        ddl::name(&def.name, quote),
        def.body.trim()
    )
}

/// MariaDB replaces a trigger that keeps its name. MySQL drops it first,
/// IF EXISTS, so Alter can run again after the new one failed.
pub fn alter(maria: bool, old: &TriggerDef, new: &TriggerDef, quote: Quote) -> Vec<String> {
    if old.name == new.name && old.body.trim() == new.body.trim() {
        return Vec::new();
    }
    if maria && old.name == new.name {
        return vec![create(new, quote).replacen("CREATE", "CREATE OR REPLACE", 1)];
    }
    vec![
        format!("DROP TRIGGER IF EXISTS {}", ddl::name(&old.name, quote)),
        create(new, quote),
    ]
}

pub fn drop(name: &str, quote: Quote) -> String {
    format!("DROP TRIGGER {}", ddl::name(name, quote))
}

/// CREATE, ALTER or DROP of a table's trigger from the rows of [`reads`]:
/// ALTER makes it again, as the form's Alter does.
pub fn table_script(
    maria: bool,
    object: &Scripted,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let Scripted {
        schema,
        name,
        table,
        ..
    } = object;
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP TRIGGER {exists}{}", ddl::name(name, o.quote));
    if verb == Verb::Drop {
        return Ok(vec![drop]);
    }
    let def = trigger_def(schema, table, name, rows, o.quote)
        .ok_or_else(|| format!("The trigger {name} of {schema}.{table} no longer exists."))?;
    let create = create(&def, o.quote);
    if verb == Verb::Alter {
        return Ok(if maria {
            vec![create.replacen("CREATE", "CREATE OR REPLACE", 1)]
        } else {
            vec![drop, create]
        });
    }
    Ok(if o.drop_first {
        vec![drop, create]
    } else {
        vec![create]
    })
}
