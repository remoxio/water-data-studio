//! Triggers of SQL Server tables and views.

use super::ddl;
use crate::forms::{TABLE_PLACEHOLDER, TriggerDef};
use crate::scripts::{Reads, ScriptOptions, Scripted, Verb};
use crate::tree::text;
use crate::{Quote, Row};

/// The CREATE TRIGGER as written.
const DEFINITION: &str = "\
select m.definition from sys.triggers tr
join sys.sql_modules m on m.object_id = tr.object_id
where tr.parent_id = object_id(quotename(?) + '.' + quotename(?)) and tr.name = ?";

pub fn new_body(schema: &str, table: &str, quote: Quote) -> String {
    let table = if table.is_empty() {
        TABLE_PLACEHOLDER.to_owned()
    } else {
        ddl::qualified(schema, table, quote)
    };
    format!("ON {table}\nAFTER INSERT, UPDATE, DELETE\nAS\nBEGIN\n    SET NOCOUNT ON;\nEND")
}

pub fn reads(schema: &str, table: &str, name: &str) -> Reads {
    vec![(DEFINITION, vec![schema.into(), table.into(), name.into()])]
}

/// The body is the whole ALTER TRIGGER, opening with the trigger's name as
/// it is now; comments before CREATE are left out.
pub fn trigger_def(
    schema: &str,
    table: &str,
    name: &str,
    rows: &[Vec<Row>],
    quote: Quote,
) -> Option<TriggerDef> {
    let definition = text(rows.first()?.first()?, 0);
    let (_, rest) = ddl::split_opening(&definition, "TRIGGER")?;
    let trigger = ddl::qualified(schema, name, quote);
    Some(TriggerDef {
        schema: schema.into(),
        table: table.into(),
        name: name.into(),
        body: format!("ALTER TRIGGER {trigger}{}", rest.trim_end()),
    })
}

/// The trigger as written, its `CREATE TRIGGER … ON …` written again with
/// `name` and `table`: comments before it and all after the table stay.
pub fn with_opening(definition: &str, name: &str, table: &str) -> String {
    opening(definition, "CREATE", name, table)
}

/// [`with_opening`], opening with `verb`.
fn opening(definition: &str, verb: &str, name: &str, table: &str) -> String {
    let rewritten = || {
        let (lead, rest) = ddl::split_opening(definition, "TRIGGER")?;
        let rest = ddl::keyword(rest, "ON")?;
        if ddl::keyword(rest, "DATABASE").is_some() || ddl::keyword(rest, "ALL").is_some() {
            return None;
        }
        let rest = &rest[ddl::name_len(rest)..];
        Some(format!("{lead}{verb} TRIGGER {name} ON {table}{rest}"))
    };
    rewritten().unwrap_or_else(|| definition.to_owned())
}

/// CREATE, ALTER or DROP of a table's trigger from the rows of [`reads`].
pub fn table_script(
    object: &Scripted,
    verb: Verb,
    rows: &[Row],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let Scripted {
        schema,
        name,
        table,
        ..
    } = object;
    let trigger = ddl::qualified(schema, name, o.quote);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP TRIGGER {exists}{trigger}");
    if verb == Verb::Drop {
        return Ok(vec![drop]);
    }
    let row = rows
        .first()
        .ok_or_else(|| format!("The trigger {schema}.{name} no longer exists."))?;
    let definition = text(row, 0);
    if definition.trim().is_empty() {
        return Err(format!("The trigger {schema}.{name} is encrypted."));
    }
    let table = ddl::qualified(schema, table, o.quote);
    Ok(match verb {
        Verb::Alter => vec![opening(definition.trim(), "ALTER", &trigger, &table)],
        _ => {
            let create = opening(definition.trim(), "CREATE", &trigger, &table);
            if o.drop_first {
                vec![drop, create]
            } else {
                vec![create]
            }
        }
    })
}

/// A database trigger's CREATE TRIGGER as written. Takes the name.
pub const DATABASE_DEFINITION: &str = "\
select m.definition from sys.triggers t
join sys.sql_modules m on m.object_id = t.object_id
where t.parent_class = 0 and t.name = ?";

/// CREATE or DROP of a database trigger from the rows of
/// [`DATABASE_DEFINITION`]: CREATE opens with the name the script's way
/// and keeps the rest as written.
pub fn database_script(
    name: &str,
    verb: Verb,
    rows: &[Row],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let trigger = ddl::name(name, o.quote);
    let drop = format!("DROP TRIGGER {trigger} ON DATABASE");
    if verb == Verb::Drop {
        return Ok(vec![drop]);
    }
    let definition = rows
        .first()
        .map(|row| text(row, 0))
        .ok_or_else(|| format!("The database trigger {name} no longer exists."))?;
    let definition = definition.trim();
    let create = match ddl::split_opening(definition, "TRIGGER") {
        Some((lead, rest)) => format!("{lead}CREATE TRIGGER {trigger}{rest}"),
        None => definition.to_owned(),
    };
    Ok(if o.drop_first {
        vec![drop, create]
    } else {
        vec![create]
    })
}

/// The trigger's schema must be its table's.
pub fn create(def: &TriggerDef, quote: Quote) -> String {
    format!(
        "CREATE TRIGGER {} {}",
        ddl::qualified(&def.schema, &def.name, quote),
        def.body.trim()
    )
}

/// The body is the ALTER TRIGGER to run; a renamed trigger is made anew
/// from what follows the name in it.
pub fn alter(old: &TriggerDef, new: &TriggerDef, quote: Quote) -> Vec<String> {
    let body = new.body.trim();
    if old.name != new.name {
        let rest = ddl::split_opening(body, "TRIGGER").map_or(body, |(_, rest)| rest);
        let renamed = TriggerDef {
            body: rest.trim().to_owned(),
            ..new.clone()
        };
        return vec![drop(&old.schema, &old.name, quote), create(&renamed, quote)];
    }
    if old.body.trim() == body {
        return Vec::new();
    }
    vec![body.to_owned()]
}

pub fn drop(schema: &str, name: &str, quote: Quote) -> String {
    format!("DROP TRIGGER {}", ddl::qualified(schema, name, quote))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_opening_again() {
        let definition = "-- keeps windows apart\ncreate trigger hydro.no_overlap on hydro.windows\nafter insert\nas\nbegin\nend;";
        assert_eq!(
            with_opening(definition, "[hydro].[no_overlap]", "[hydro].[windows]"),
            "-- keeps windows apart\nCREATE TRIGGER [hydro].[no_overlap] ON [hydro].[windows]\nafter insert\nas\nbegin\nend;"
        );
        let database = "create trigger audit on database for create_table as print 1";
        assert_eq!(with_opening(database, "audit", "x"), database);
    }

    #[test]
    fn reads_what_follows_the_name() {
        let definition = "-- keeps windows apart\n/* v2 */\ncreate or alter trigger [hydro].[no overlap] on hydro.windows\nafter insert\nas\nbegin\nend;";
        let rows = vec![vec![vec![Some(definition.to_owned())]]];
        let def = trigger_def("hydro", "windows", "no overlap", &rows, Quote::Always).unwrap();
        assert_eq!(
            def.body,
            "ALTER TRIGGER [hydro].[no overlap] on hydro.windows\nafter insert\nas\nbegin\nend;"
        );
        let changed = TriggerDef {
            body: def.body.replace("insert", "update"),
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &changed, Quote::Needed),
            std::slice::from_ref(&changed.body)
        );
        let renamed = TriggerDef {
            name: "apart".into(),
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &renamed, Quote::Needed),
            [
                "DROP TRIGGER hydro.[no overlap]",
                "CREATE TRIGGER hydro.apart on hydro.windows\nafter insert\nas\nbegin\nend;"
            ]
        );
    }
}
