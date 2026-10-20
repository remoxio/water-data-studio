//! Triggers of SQL Server tables and views.

use super::ddl;
use crate::forms::{TABLE_PLACEHOLDER, TriggerDef};
use crate::scripts::Reads;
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

/// Comments before CREATE are left out.
pub fn trigger_def(schema: &str, table: &str, name: &str, rows: &[Vec<Row>]) -> Option<TriggerDef> {
    let definition = text(rows.first()?.first()?, 0);
    let mut rest = keyword(skip_comments(&definition), "CREATE")?;
    if let Some(or) = keyword(rest, "OR") {
        rest = keyword(or, "ALTER")?;
    }
    let rest = keyword(rest, "TRIGGER")?;
    Some(TriggerDef {
        schema: schema.into(),
        table: table.into(),
        name: name.into(),
        body: rest[ddl::name_len(rest)..].trim().to_owned(),
    })
}

/// The trigger as written, its `CREATE TRIGGER … ON …` written again with
/// `name` and `table`: comments before it and all after the table stay.
pub fn with_opening(definition: &str, name: &str, table: &str) -> String {
    let rewritten = || {
        let start = skip_comments(definition);
        let lead = &definition[..definition.len() - start.len()];
        let mut rest = keyword(start, "CREATE")?;
        if let Some(or) = keyword(rest, "OR") {
            rest = keyword(or, "ALTER")?;
        }
        let rest = keyword(rest, "TRIGGER")?;
        let rest = keyword(&rest[ddl::name_len(rest)..], "ON")?;
        if keyword(rest, "DATABASE").is_some() || keyword(rest, "ALL").is_some() {
            return None;
        }
        let rest = &rest[ddl::name_len(rest)..];
        Some(format!("{lead}CREATE TRIGGER {name} ON {table}{rest}"))
    };
    rewritten().unwrap_or_else(|| definition.to_owned())
}

/// What follows `word` (any case) and the space after it.
fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let text = text.trim_start();
    let rest = text.get(word.len()..)?;
    (text[..word.len()].eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

fn skip_comments(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_start();
        if let Some(rest) = trimmed.strip_prefix("--") {
            text = rest.split_once('\n').map_or("", |(_, rest)| rest);
        } else if let Some(rest) = trimmed.strip_prefix("/*") {
            text = rest.split_once("*/").map_or("", |(_, rest)| rest);
        } else {
            return trimmed;
        }
    }
}

/// The trigger is made in its table's schema; a table not named yet
/// leaves the schema to the server.
pub fn create(def: &TriggerDef, quote: Quote) -> String {
    let name = if def.table.is_empty() {
        ddl::name(&def.name, quote)
    } else {
        ddl::qualified(&def.schema, &def.name, quote)
    };
    format!("CREATE TRIGGER {name} {}", def.body.trim())
}

/// ALTER TRIGGER keeps the name; a renamed trigger is made anew.
pub fn alter(old: &TriggerDef, new: &TriggerDef, quote: Quote) -> Vec<String> {
    if old.name != new.name {
        return vec![drop(&old.schema, &old.name, quote), create(new, quote)];
    }
    if old.body.trim() == new.body.trim() {
        return Vec::new();
    }
    vec![format!(
        "ALTER TRIGGER {} {}",
        ddl::qualified(&old.schema, &old.name, quote),
        new.body.trim()
    )]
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
        let def = trigger_def("hydro", "windows", "no overlap", &rows).unwrap();
        assert_eq!(def.body, "on hydro.windows\nafter insert\nas\nbegin\nend;");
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
