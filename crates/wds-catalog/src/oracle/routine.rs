//! Oracle's procedures, functions, packages and types as their form edits
//! them: the CREATE OR REPLACE that makes them, named with their schema,
//! which Oracle leaves out of the source it keeps; a package's or type's
//! specification and body apart. A source that does not compile is still made, so each is
//! checked after and its errors told.

use super::ddl;
use crate::forms::RoutineDef;
use crate::scripts::Reads;
use crate::table::{Grant, Privilege};
use crate::tree::text;
use crate::{Folder, Quote, Row};

/// (type, text) of each line. Takes the schema and the routine.
const SOURCE: &str = "\
select type, text from all_source where owner = ? and name = ?
  and type in ('PROCEDURE', 'FUNCTION', 'PACKAGE', 'PACKAGE BODY', 'TYPE', 'TYPE BODY')
order by type, line";

pub const NEW_PACKAGE_BODY: &str = "AS\n  PROCEDURE run IS\n  BEGIN\n    NULL;\n  END run;\nEND;";

pub fn new_source(folder: Folder) -> &'static str {
    match folder {
        Folder::Packages => "AS\n  PROCEDURE run;\nEND;",
        Folder::Datatypes => "AS OBJECT (\n  value NUMBER\n);",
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
    let (first, after) = rest.split_once(char::is_whitespace)?;
    // PACKAGE BODY, TYPE BODY
    let (kind, rest) = match after.trim_start().split_once(char::is_whitespace) {
        Some((body, rest))
            if (first.eq_ignore_ascii_case("package") || first.eq_ignore_ascii_case("type"))
                && body.eq_ignore_ascii_case("body") =>
        {
            (format!("{first} {body}"), rest)
        }
        _ => (first.to_owned(), after),
    };
    let rest = rest.trim_start();
    let end = match rest.strip_prefix('"') {
        Some(quoted) => quoted.find('"').map(|n| n + 2)?,
        None => rest
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '#' | '.')))
            .unwrap_or(rest.len()),
    };
    Some(format!("{kind} {name}{}", &rest[end..]))
}

/// The source of one type, its lines joined.
fn source_of(rows: &[Vec<Row>], kind: &str) -> String {
    rows.first()
        .into_iter()
        .flatten()
        .filter(|row| text(row, 0) == kind)
        .map(|row| text(row, 1))
        .collect()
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
    let source = source_of(rows, keyword(folder));
    if source.trim().is_empty() {
        return Err(format!("The {noun} {schema}.{name} no longer exists."));
    }
    let wrapped =
        |source: &str| source.lines().count() < 3 && source.to_lowercase().contains(" wrapped");
    if wrapped(&source) {
        return Err(format!(
            "The {noun} {schema}.{name} is wrapped: its source is hidden."
        ));
    }
    let qualified = ddl::qualified(schema, name, quote);
    let statement = |source: &str| {
        named(source, &qualified)
            .map(|named| format!("CREATE OR REPLACE {}", named.trim_end()))
            .ok_or_else(|| format!("The source of {schema}.{name} cannot be read."))
    };
    let body_kind = format!("{} BODY", keyword(folder));
    let body = match source_of(rows, &body_kind) {
        body if !matches!(folder, Folder::Packages | Folder::Datatypes)
            || body.trim().is_empty() =>
        {
            String::new()
        }
        body if wrapped(&body) => {
            return Err(format!(
                "The {} body of {schema}.{name} is wrapped: its source is hidden.",
                noun.to_lowercase()
            ));
        }
        body => statement(&body)?,
    };
    Ok(RoutineDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        procedure: folder == Folder::Procedures,
        source: statement(&source)?,
        body,
        grants,
        privileges,
        ..RoutineDef::default()
    })
}

fn keyword(folder: Folder) -> &'static str {
    match folder {
        Folder::Functions => "FUNCTION",
        Folder::Packages => "PACKAGE",
        Folder::Datatypes => "TYPE",
        _ => "PROCEDURE",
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

pub fn create_with_body(
    folder: Folder,
    schema: &str,
    name: &str,
    spec: &str,
    body: &str,
    quote: Quote,
) -> Vec<String> {
    let qualified = ddl::qualified(schema, name, quote);
    let kind = keyword(folder);
    let mut statements = vec![
        format!("CREATE {kind} {qualified} {}", spec.trim()),
        check(schema, name),
    ];
    if !body.trim().is_empty() {
        statements.push(format!("CREATE {kind} BODY {qualified} {}", body.trim()));
        statements.push(check(schema, name));
    }
    statements
}

/// A renamed routine is made under its new name and the old one dropped:
/// Oracle renames none.
/// What `source`, CREATE OR REPLACE …, makes: PACKAGE, TYPE, PROCEDURE…
fn kind_of(source: &str) -> String {
    source
        .split_whitespace()
        .map(str::to_uppercase)
        .find(|word| {
            !matches!(
                word.as_str(),
                "CREATE" | "OR" | "REPLACE" | "EDITIONABLE" | "NONEDITIONABLE"
            )
        })
        .unwrap_or_default()
}

pub fn alter(old: &RoutineDef, new: &RoutineDef, quote: Quote) -> (Vec<String>, bool) {
    let mut statements = Vec::new();
    let renamed = old.name != new.name;
    let qualified = ddl::qualified(&old.schema, &new.name, quote);
    // A renamed one's source names it anew.
    let made = |source: &str| {
        let source = source.trim();
        if renamed {
            source
                .strip_prefix("CREATE OR REPLACE ")
                .and_then(|rest| named(rest, &qualified))
                .map_or_else(
                    || source.to_owned(),
                    |rest| format!("CREATE OR REPLACE {rest}"),
                )
        } else {
            source.to_owned()
        }
    };
    if renamed || old.source.trim() != new.source.trim() {
        statements.push(made(&new.source));
        statements.push(check(&old.schema, &new.name));
    }
    let kind = kind_of(&old.source);
    let package = matches!(kind.as_str(), "PACKAGE" | "TYPE");
    if package && !new.body.trim().is_empty() && (renamed || old.body.trim() != new.body.trim()) {
        statements.push(made(&new.body));
        statements.push(check(&old.schema, &new.name));
    }
    if package && new.body.trim().is_empty() && !old.body.trim().is_empty() && !renamed {
        statements.push(format!("DROP {kind} BODY {qualified}"));
    }
    if renamed {
        let kind = match kind.as_str() {
            "PACKAGE" | "TYPE" => kind.as_str(),
            _ if old.procedure => "PROCEDURE",
            _ => "FUNCTION",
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
            vec![
                Some("PROCEDURE".into()),
                Some("procedure       wds_debug_sample(p_code in varchar2) is\n".into()),
            ],
            vec![Some("PROCEDURE".into()), Some("begin null; end;\n".into())],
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

    #[test]
    fn makes_a_package_again() {
        let line = |kind: &str, text: &str| vec![Some(kind.to_owned()), Some(text.to_owned())];
        let rows = vec![vec![
            line("PACKAGE", "package desk as\n"),
            line("PACKAGE", "  procedure run;\nend;\n"),
            line("PACKAGE BODY", "package body desk as\n"),
            line(
                "PACKAGE BODY",
                "  procedure run is begin null; end;\nend;\n",
            ),
        ]];
        let def = def(
            Folder::Packages,
            "HYDRO",
            "DESK",
            &rows,
            Vec::new(),
            &[],
            Quote::Needed,
        )
        .unwrap();
        assert_eq!(
            def.source,
            "CREATE OR REPLACE package HYDRO.DESK as\n  procedure run;\nend;"
        );
        assert_eq!(
            def.body,
            "CREATE OR REPLACE package body HYDRO.DESK as\n  procedure run is begin null; end;\nend;"
        );
        let renamed = RoutineDef {
            name: "COUNTER".into(),
            ..def.clone()
        };
        let (statements, _) = alter(&def, &renamed, Quote::Needed);
        assert!(statements[0].starts_with("CREATE OR REPLACE package HYDRO.COUNTER as"));
        assert!(statements[2].starts_with("CREATE OR REPLACE package body HYDRO.COUNTER as"));
        assert_eq!(statements[4], "DROP PACKAGE HYDRO.DESK");
    }
}
