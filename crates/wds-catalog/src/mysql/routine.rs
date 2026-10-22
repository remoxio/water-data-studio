//! Procedures and functions of MySQL and MariaDB, and MariaDB's packages.
//! Neither server alters a body, so a changed one is made again: MariaDB
//! replaces it in place and keeps its grants; MySQL drops it, which takes
//! its grants, so they are given again. Replacing a package's specification
//! drops its body, which is then made again. MariaDB's forms show the
//! CREATE OR REPLACE that Alter runs; MySQL's the CREATE it runs after the
//! DROP. The DEFINER is left out, as for triggers.

use super::alter::alter_grants;
use super::ddl;
use super::table::{literal, privilege_rows};
use crate::forms::RoutineDef;
use crate::scripts::{Reads, ScriptOptions, Verb};
use crate::table::{Privilege, grant_list};
use crate::tree::text;
use crate::{Folder, Quote, Row};

pub const PRIVILEGES: [Privilege; 2] = [Privilege::Execute, Privilege::AlterRoutine];

/// (type, body, result type, deterministic, data access, security,
/// comment, '1' for an aggregate, parameters); MySQL's parameters are read
/// apart. Takes the database and name.
const MYSQL_ROUTINE: &str = "\
select routine_type, routine_definition, dtd_identifier, is_deterministic, sql_data_access,
  security_type, routine_comment, '0', ''
from information_schema.routines
where routine_schema = ? and routine_name = ? and routine_type in ('PROCEDURE', 'FUNCTION')";

/// MariaDB keeps the parameters as written, defaults too.
const MARIADB_ROUTINE: &str = "\
select type, convert(body using utf8mb4), convert(returns using utf8mb4), is_deterministic,
  replace(sql_data_access, '_', ' '), security_type, convert(comment using utf8mb4),
  if(aggregate = 'GROUP', '1', '0'), convert(param_list using utf8mb4)
from mysql.proc
where db = ? and name = ? and type in ('PROCEDURE', 'FUNCTION', 'PACKAGE', 'PACKAGE BODY')";

/// (type, mode, name, type), in order. Takes the database and name.
const PARAMETERS: &str = "\
select routine_type, parameter_mode, parameter_name, dtd_identifier
from information_schema.parameters
where specific_schema = ? and specific_name = ? and ordinal_position > 0
order by routine_type, ordinal_position";

/// (type, grantee, privileges as a set). Takes the database and name.
const GRANTS: &str = "\
select routine_type, case when host = '' then user else concat(user, '@', host) end, proc_priv
from mysql.procs_priv
where db = ? and routine_name = ?
order by 2";

fn keyword(folder: Folder) -> &'static str {
    match folder {
        Folder::Functions => "FUNCTION",
        Folder::Packages => "PACKAGE",
        _ => "PROCEDURE",
    }
}

/// A new package's body, after its name.
pub const NEW_PACKAGE_BODY: &str = "\n    PROCEDURE run()\n    BEGIN\n    END;\nEND";

pub fn new_source(folder: Folder) -> &'static str {
    match folder {
        Folder::Packages => "\n    PROCEDURE run();\nEND",
        Folder::Functions => {
            "(p_value int)\nRETURNS int\nDETERMINISTIC\nBEGIN\n    RETURN p_value;\nEND"
        }
        _ => "(IN p_value int)\nBEGIN\n    SELECT p_value;\nEND",
    }
}

pub fn reads(maria: bool, database: &str, name: &str) -> Reads {
    let params = vec![database.to_owned(), name.to_owned()];
    let mut reads = if maria {
        vec![(MARIADB_ROUTINE, params.clone())]
    } else {
        vec![
            (MYSQL_ROUTINE, params.clone()),
            (PARAMETERS, params.clone()),
        ]
    };
    reads.push((GRANTS, params));
    reads
}

/// The rows of `folder`'s kind, without the type.
fn of_kind(rows: &[Row], folder: Folder) -> Vec<Row> {
    of_type(rows, keyword(folder))
}

fn of_type(rows: &[Row], kind: &str) -> Vec<Row> {
    rows.iter()
        .filter(|row| text(row, 0) == kind)
        .map(|row| row[1..].to_vec())
        .collect()
}

/// What `source`, CREATE …, makes: Packages, Procedures or Functions.
fn folder_of(def: &RoutineDef) -> Folder {
    let kind = def
        .source
        .split_whitespace()
        .map(str::to_uppercase)
        .find(|word| !matches!(word.as_str(), "CREATE" | "OR" | "REPLACE" | "AGGREGATE"));
    match kind.as_deref() {
        Some("PACKAGE") => Folder::Packages,
        _ if def.procedure => Folder::Procedures,
        _ => Folder::Functions,
    }
}

/// MariaDB's package: its specification, with its security and comment,
/// and its body, each as it follows the name.
fn package(name: &str, rows: &[Vec<Row>]) -> (String, String) {
    let spec = of_type(&rows[0], "PACKAGE");
    let row = &spec[0];
    let mut lines = vec![format!("CREATE OR REPLACE PACKAGE {name}")];
    if text(row, 4) == "INVOKER" {
        lines.push("SQL SECURITY INVOKER".into());
    }
    let comment = text(row, 5);
    if !comment.is_empty() {
        lines.push(format!("COMMENT {}", literal(&comment)));
    }
    lines.push(format!("    {}", text(row, 0).trim()));
    let body = of_type(&rows[0], "PACKAGE BODY")
        .first()
        .map(|row| {
            format!(
                "CREATE OR REPLACE PACKAGE BODY {name}\n    {}",
                text(row, 0).trim()
            )
        })
        .unwrap_or_default();
    (lines.join("\n"), body)
}

pub fn def(
    maria: bool,
    folder: Folder,
    database: &str,
    name: &str,
    rows: &[Vec<Row>],
    quote: Quote,
) -> Result<RoutineDef, String> {
    let noun = folder.singular().to_lowercase();
    let routine = of_kind(&rows[0], folder);
    let row = routine
        .first()
        .ok_or_else(|| format!("The {noun} {database}.{name} no longer exists."))?;
    let body = text(row, 0);
    if body.trim().is_empty() {
        return Err(format!(
            "The {noun} {database}.{name} cannot be read: only its definer and accounts \
             with SHOW_ROUTINE see its body."
        ));
    }
    let grants = of_kind(rows.last().map_or(&[][..], Vec::as_slice), folder);
    let grants = grant_list(&privilege_rows(&grants, 1), &PRIVILEGES);
    if folder == Folder::Packages {
        let (source, body) = package(&ddl::qualified(database, name, quote), rows);
        return Ok(RoutineDef {
            schema: database.to_owned(),
            name: name.to_owned(),
            source,
            body,
            grants,
            privileges: &PRIVILEGES,
            ..RoutineDef::default()
        });
    }
    let parameters = if maria {
        text(row, 7)
    } else {
        of_kind(&rows[1], folder)
            .iter()
            .map(|p| {
                let mode = text(p, 0);
                let name = ddl::name(&text(p, 1), quote);
                let parameter = format!("{name} {}", text(p, 2));
                if folder == Folder::Functions || mode.is_empty() {
                    parameter
                } else {
                    format!("{mode} {parameter}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let aggregate = if text(row, 6) == "1" {
        "AGGREGATE "
    } else {
        ""
    };
    let mut lines = vec![format!(
        "CREATE {aggregate}{} {}({})",
        keyword(folder),
        ddl::qualified(database, name, quote),
        parameters.trim()
    )];
    if folder == Folder::Functions {
        lines.push(format!("RETURNS {}", text(row, 1)));
    }
    if text(row, 2) == "YES" {
        lines.push("DETERMINISTIC".into());
    }
    match text(row, 3).as_str() {
        "" | "CONTAINS SQL" => {}
        access => lines.push(access.to_owned()),
    }
    if text(row, 4) == "INVOKER" {
        lines.push("SQL SECURITY INVOKER".into());
    }
    let comment = text(row, 5);
    if !comment.is_empty() {
        lines.push(format!("COMMENT {}", literal(&comment)));
    }
    lines.push(body.trim().to_owned());
    Ok(RoutineDef {
        schema: database.to_owned(),
        name: name.to_owned(),
        procedure: folder == Folder::Procedures,
        source: if maria {
            replacing(&lines.join("\n"))
        } else {
            lines.join("\n")
        },
        grants,
        privileges: &PRIVILEGES,
        ..RoutineDef::default()
    })
}

/// `source` is what follows the name: its parameters first.
pub fn create(folder: Folder, database: &str, name: &str, source: &str, quote: Quote) -> String {
    let source = source.trim();
    let gap = if source.starts_with('(') { "" } else { " " };
    format!(
        "CREATE {} {}{gap}{source}",
        keyword(folder),
        ddl::qualified(database, name, quote)
    )
}

/// A new package, its specification and body as they follow its name; an
/// empty body makes none.
pub fn create_package(
    database: &str,
    name: &str,
    spec: &str,
    body: &str,
    quote: Quote,
) -> Vec<String> {
    let name = ddl::qualified(database, name, quote);
    let mut statements = vec![format!("CREATE PACKAGE {name}\n    {}", spec.trim())];
    if !body.trim().is_empty() {
        statements.push(format!("CREATE PACKAGE BODY {name}\n    {}", body.trim()));
    }
    statements
}

pub fn drop(folder: Folder, database: &str, name: &str, quote: Quote) -> String {
    format!(
        "DROP {} {}",
        keyword(folder),
        ddl::qualified(database, name, quote)
    )
}

/// The length of the keyword `word` at the start of `text`, and of the
/// space after it.
fn word(text: &str, word: &str) -> Option<usize> {
    let head = text.get(..word.len())?;
    let rest = &text[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| word.len() + rest.len() - rest.trim_start().len())
}

/// The statement's opening up to its name, and what follows the name.
fn split_name(source: &str) -> Option<(&str, &str)> {
    let mut at = source.len() - source.trim_start().len();
    at += word(&source[at..], "CREATE")?;
    for optional in ["OR REPLACE", "AGGREGATE"] {
        let mut rest = &source[at..];
        let mut taken = 0;
        let found = optional.split(' ').all(|part| {
            word(rest, part).is_some_and(|n| {
                rest = &rest[n..];
                taken += n;
                true
            })
        });
        if found {
            at += taken;
        }
    }
    at += ["PROCEDURE", "FUNCTION", "PACKAGE"]
        .iter()
        .find_map(|kind| word(&source[at..], kind))?;
    if source[..at].trim_end().to_uppercase().ends_with("PACKAGE") {
        at += word(&source[at..], "BODY").unwrap_or(0);
    }
    let start = at;
    loop {
        let rest = &source[at..];
        let part = match rest.strip_prefix('`') {
            Some(quoted) => {
                let mut end = 0;
                let bytes = quoted.as_bytes();
                loop {
                    let close = quoted[end..].find('`')? + end;
                    if bytes.get(close + 1) == Some(&b'`') {
                        end = close + 2;
                    } else {
                        break close + 2;
                    }
                }
            }
            None => rest
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
                .unwrap_or(rest.len()),
        };
        if part == 0 {
            return None;
        }
        at += part;
        if !source[at..].starts_with('.') {
            break;
        }
        at += 1;
    }
    Some((&source[..start], &source[at..]))
}

/// `source` with the routine named `name`.
fn renamed(source: &str, name: &str) -> Option<String> {
    split_name(source).map(|(opening, rest)| format!("{opening}{name}{rest}"))
}

/// `source` as CREATE OR REPLACE.
fn replacing(source: &str) -> String {
    let trimmed = source.trim_start();
    match word(trimmed, "CREATE") {
        Some(n) if word(&trimmed[n..], "OR").is_none() => {
            format!("CREATE OR REPLACE {}", &trimmed[n..])
        }
        _ => trimmed.to_owned(),
    }
}

/// `source` as a plain CREATE, which fails where the name is taken.
fn creating(source: &str) -> String {
    let trimmed = source.trim_start();
    let replace = word(trimmed, "CREATE").and_then(|n| {
        let or = word(&trimmed[n..], "OR")?;
        let replace = word(&trimmed[n + or..], "REPLACE")?;
        Some(n + or + replace)
    });
    match replace {
        Some(end) => format!("CREATE {}", &trimmed[end..]),
        None => trimmed.to_owned(),
    }
}

/// A free name for a copy that shows the new source compiles before the
/// routine is dropped.
fn check_name(name: &str) -> String {
    format!("wds_check_{name}").chars().take(64).collect()
}

/// A package made again: replacing its specification drops its body, so
/// that is made again too; renamed, it is made anew and the old one
/// dropped, its grants given again.
fn alter_package(old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
    let before = ddl::qualified(&old.schema, &old.name, quote);
    let after = ddl::qualified(&old.schema, &new.name, quote);
    let object = |name: &str| format!("PACKAGE {name}");
    let named = |source: &str| {
        let source = source.trim();
        renamed(source, &after).unwrap_or_else(|| source.to_owned())
    };
    let (spec, body) = (new.source.trim(), new.body.trim());
    let mut statements = Vec::new();
    if old.name != new.name {
        statements.push(creating(&named(spec)));
        if !body.is_empty() {
            statements.push(creating(&named(body)));
        }
        statements.push(format!("DROP PACKAGE {before}"));
        statements.extend(alter_grants(&object(&after), &[], &new.grants));
        return statements;
    }
    let spec_changed = old.source.trim() != spec;
    if spec_changed {
        statements.push(replacing(spec));
    }
    if !body.is_empty() && (spec_changed || old.body.trim() != body) {
        statements.push(replacing(body));
    } else if body.is_empty() && !old.body.trim().is_empty() && !spec_changed {
        statements.push(format!("DROP PACKAGE BODY {before}"));
    }
    statements.extend(alter_grants(&object(&before), &old.grants, &new.grants));
    statements
}

pub fn alter(maria: bool, old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
    let folder = folder_of(old);
    if folder == Folder::Packages {
        return alter_package(old, new, quote);
    }
    let before = ddl::qualified(&old.schema, &old.name, quote);
    let after = ddl::qualified(&old.schema, &new.name, quote);
    let object = |name: &str| format!("{} {name}", keyword(folder));
    let source = new.source.trim();
    let named = renamed(source, &after).unwrap_or_else(|| source.to_owned());
    let is_renamed = old.name != new.name;
    let mut statements = Vec::new();
    if !is_renamed && old.source.trim() == source {
        statements.extend(alter_grants(&object(&before), &old.grants, &new.grants));
        return statements;
    }
    if is_renamed {
        // Not OR REPLACE: the new name may be taken.
        statements.push(creating(&named));
        statements.push(drop(folder, &old.schema, &old.name, quote));
    } else if maria {
        statements.push(replacing(&named));
        statements.extend(alter_grants(&object(&after), &old.grants, &new.grants));
        return statements;
    } else {
        let check = ddl::qualified(&old.schema, &check_name(&new.name), quote);
        if let Some(copy) = renamed(&named, &check) {
            statements.push(copy);
            statements.push(format!("DROP {} {check}", keyword(folder)));
        }
        statements.push(drop(folder, &old.schema, &old.name, quote));
        statements.push(named);
    }
    statements.extend(alter_grants(&object(&after), &[], &new.grants));
    statements
}

/// Script Object of a procedure, function or package, from the rows of
/// [`reads`]. MariaDB alone has CREATE OR REPLACE.
pub fn script(
    maria: bool,
    folder: Folder,
    database: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let mut def = def(maria, folder, database, name, rows, o.quote)?;
    // Unqualified, it is made in the database the script runs in.
    if !o.qualify {
        let (qualified, bare) = (
            ddl::qualified(database, name, o.quote),
            ddl::name(name, o.quote),
        );
        def.source = def.source.replacen(&qualified, &bare, 1);
        def.body = def.body.replacen(&qualified, &bare, 1);
    }
    let database = if o.qualify { database } else { "" };
    let routine = ddl::qualified(database, name, o.quote);
    let object = format!("{} {routine}", keyword(folder));
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP {} {exists}{routine}", keyword(folder));
    // A package's body follows its specification.
    let made: Vec<String> = std::iter::once(creating(&def.source))
        .chain((!def.body.is_empty()).then(|| creating(&def.body)))
        .collect();
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant => alter_grants(&object, &[], &def.grants),
        Verb::Revoke => alter_grants(&object, &def.grants, &[]),
        Verb::CreateOrReplace => made.iter().map(|sql| replacing(sql)).collect(),
        _ if o.drop_first => std::iter::once(drop).chain(made).collect(),
        _ => made,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells.iter().map(|c| Some((*c).to_owned())).collect()
    }

    #[test]
    fn reads_a_mysql_function() {
        let rows = vec![
            vec![row(&[
                "FUNCTION",
                "return p_level * 2",
                "decimal(7,1)",
                "YES",
                "NO SQL",
                "DEFINER",
                "Twice it",
                "0",
                "",
            ])],
            vec![
                row(&["FUNCTION", "", "p_level", "decimal(7,1)"]),
                row(&["PROCEDURE", "IN", "other", "int"]),
            ],
            vec![row(&["FUNCTION", "app@%", "Execute,Grant"])],
        ];
        let def = def(
            false,
            Folder::Functions,
            "waterdata",
            "twice",
            &rows,
            Quote::Needed,
        )
        .unwrap();
        assert_eq!(
            def.source,
            "CREATE FUNCTION waterdata.twice(p_level decimal(7,1))\nRETURNS decimal(7,1)\n\
             DETERMINISTIC\nNO SQL\nCOMMENT 'Twice it'\nreturn p_level * 2"
        );
        assert_eq!(def.grants.len(), 1);
        assert_eq!(
            def.grants[0].privileges.get(&Privilege::Execute),
            Some(&true)
        );
    }

    #[test]
    fn makes_a_changed_routine_again() {
        let old = RoutineDef {
            schema: "waterdata".into(),
            name: "p".into(),
            procedure: true,
            source: "CREATE PROCEDURE waterdata.p(IN a int)\nBEGIN SELECT a; END".into(),
            ..RoutineDef::default()
        };
        let new = RoutineDef {
            source: "CREATE PROCEDURE `waterdata`.`p`(IN a int)\nBEGIN SELECT a + 1; END".into(),
            ..old.clone()
        };
        assert_eq!(
            alter(false, &old, &new, Quote::Needed),
            [
                "CREATE PROCEDURE waterdata.wds_check_p(IN a int)\nBEGIN SELECT a + 1; END",
                "DROP PROCEDURE waterdata.wds_check_p",
                "DROP PROCEDURE waterdata.p",
                "CREATE PROCEDURE waterdata.p(IN a int)\nBEGIN SELECT a + 1; END",
            ]
        );
        assert_eq!(
            alter(true, &old, &new, Quote::Needed),
            ["CREATE OR REPLACE PROCEDURE waterdata.p(IN a int)\nBEGIN SELECT a + 1; END"]
        );
        let moved = RoutineDef {
            name: "q".into(),
            ..old.clone()
        };
        assert_eq!(
            alter(true, &old, &moved, Quote::Needed),
            [
                "CREATE PROCEDURE waterdata.q(IN a int)\nBEGIN SELECT a; END",
                "DROP PROCEDURE waterdata.p",
            ]
        );
    }

    #[test]
    fn finds_the_name() {
        assert_eq!(
            renamed("create  aggregate function `a``b`.c (x int)", "d.e").unwrap(),
            "create  aggregate function d.e (x int)"
        );
        assert_eq!(renamed("select 1", "x"), None);
    }
}
