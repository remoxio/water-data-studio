//! Oracle's procedures and functions as their form edits them: the CREATE
//! OR REPLACE that makes them, named with their schema, which Oracle leaves
//! out of the source it keeps. A source that does not compile is still
//! made, so each is checked after and its errors told.

use super::ddl;
use crate::forms::RoutineDef;
use crate::scripts::Reads;
use crate::table::{Grant, Privilege};
use crate::tree::text;
use crate::{Folder, Quote, Row};

/// (text) of each line. Takes the schema and the routine.
const SOURCE: &str = "\
select text from all_source where owner = ? and name = ? and type in ('PROCEDURE', 'FUNCTION')
order by line";

pub fn new_source(folder: Folder) -> &'static str {
    match folder {
        Folder::Functions => {
            "(p_value IN NUMBER)\nRETURN NUMBER\nIS\nBEGIN\n  RETURN p_value;\nEND;"
        }
        _ => "(p_value IN NUMBER)\nIS\nBEGIN\n  NULL;\nEND;",
    }
}

pub fn reads(schema: &str, name: &str, grants: &'static str) -> Reads {
    let named = vec![schema.to_owned(), name.to_owned()];
    vec![(SOURCE, named.clone()), (grants, named)]
}

/// The kept source's first line from its name on, `name` instead.
fn named(source: &str, name: &str) -> Option<String> {
    let rest = source.trim_start();
    let (kind, rest) = rest.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let end = match rest.strip_prefix('"') {
        Some(quoted) => quoted.find('"').map(|n| n + 2)?,
        None => rest
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '#' | '.')))
            .unwrap_or(rest.len()),
    };
    Some(format!("{kind} {name}{}", &rest[end..]))
}

pub fn def(
    folder: Folder,
    schema: &str,
    name: &str,
    rows: &[Vec<Row>],
    grants: Vec<Grant>,
    privileges: &'static [Privilege],
    quote: Quote,
) -> Result<RoutineDef, String> {
    let noun = folder.singular();
    let source: String = rows
        .first()
        .into_iter()
        .flatten()
        .map(|row| text(row, 0))
        .collect();
    if source.trim().is_empty() {
        return Err(format!("The {noun} {schema}.{name} no longer exists."));
    }
    if source.lines().count() < 3 && source.to_lowercase().contains(" wrapped") {
        return Err(format!(
            "The {noun} {schema}.{name} is wrapped: its source is hidden."
        ));
    }
    let qualified = ddl::qualified(schema, name, quote);
    let statement = named(&source, &qualified)
        .ok_or_else(|| format!("The source of {schema}.{name} cannot be read."))?;
    Ok(RoutineDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        procedure: folder == Folder::Procedures,
        source: format!("CREATE OR REPLACE {}", statement.trim_end()),
        grants,
        privileges,
        ..RoutineDef::default()
    })
}

fn keyword(folder: Folder) -> &'static str {
    if folder == Folder::Functions {
        "FUNCTION"
    } else {
        "PROCEDURE"
    }
}

/// What raises the routine's compile errors, if it has any.
pub fn check(schema: &str, name: &str) -> String {
    let literal = |text: &str| format!("'{}'", text.replace('\'', "''"));
    format!(
        "declare
  m varchar2(4000);
begin
  select listagg('line ' || line || ': ' || text, '; ') within group (order by sequence) into m
  from all_errors where owner = {} and name = {};
  if m is not null then
    raise_application_error(-20000, 'It is made, but does not compile: ' || substr(m, 1, 3900));
  end if;
end;",
        literal(schema),
        literal(name)
    )
}

pub fn create(folder: Folder, schema: &str, name: &str, source: &str, quote: Quote) -> Vec<String> {
    vec![
        format!(
            "CREATE {} {} {}",
            keyword(folder),
            ddl::qualified(schema, name, quote),
            source.trim()
        ),
        check(schema, name),
    ]
}

/// A renamed routine is made under its new name and the old one dropped:
/// Oracle renames none.
pub fn alter(old: &RoutineDef, new: &RoutineDef, quote: Quote) -> (Vec<String>, bool) {
    let mut statements = Vec::new();
    let renamed = old.name != new.name;
    if renamed || old.source.trim() != new.source.trim() {
        let source = new.source.trim();
        let qualified = ddl::qualified(&old.schema, &new.name, quote);
        let made = if renamed {
            source
                .strip_prefix("CREATE OR REPLACE ")
                .and_then(|rest| named(rest, &qualified))
                .map_or_else(
                    || source.to_owned(),
                    |rest| format!("CREATE OR REPLACE {rest}"),
                )
        } else {
            source.to_owned()
        };
        statements.push(made);
        statements.push(check(&old.schema, &new.name));
    }
    if renamed {
        let kind = if old.procedure {
            "PROCEDURE"
        } else {
            "FUNCTION"
        };
        statements.push(format!(
            "DROP {kind} {}",
            ddl::qualified(&old.schema, &old.name, quote)
        ));
    }
    (statements, renamed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_source_with_its_schema() {
        let rows = vec![vec![
            vec![Some(
                "procedure       wds_debug_sample(p_code in varchar2) is\n".into(),
            )],
            vec![Some("begin null; end;\n".into())],
        ]];
        let def = def(
            Folder::Procedures,
            "HYDRO",
            "WDS_DEBUG_SAMPLE",
            &rows,
            Vec::new(),
            &[],
            Quote::Needed,
        )
        .unwrap();
        assert_eq!(
            def.source,
            "CREATE OR REPLACE procedure HYDRO.WDS_DEBUG_SAMPLE(p_code in varchar2) is\nbegin null; end;"
        );
        let renamed = RoutineDef {
            name: "WDS_SAMPLE".into(),
            ..def.clone()
        };
        let (statements, _) = alter(&def, &renamed, Quote::Needed);
        assert!(statements[0].starts_with("CREATE OR REPLACE procedure HYDRO.WDS_SAMPLE(p_code"));
        assert_eq!(statements[2], "DROP PROCEDURE HYDRO.WDS_DEBUG_SAMPLE");
    }
}
