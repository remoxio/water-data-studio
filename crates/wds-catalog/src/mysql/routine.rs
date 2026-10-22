//! Procedures and functions of MySQL and MariaDB. Neither alters a body,
//! so a changed one is made again: MariaDB replaces it in place and keeps
//! its grants; MySQL drops it, which takes its grants, so they are given
//! again. The DEFINER is left out, as for triggers.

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
where db = ? and name = ? and type in ('PROCEDURE', 'FUNCTION')";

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
    if folder == Folder::Functions {
        "FUNCTION"
    } else {
        "PROCEDURE"
    }
}

pub fn new_source(folder: Folder) -> &'static str {
    match folder {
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
    rows.iter()
        .filter(|row| text(row, 0) == keyword(folder))
        .map(|row| row[1..].to_vec())
        .collect()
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
    let grants = of_kind(rows.last().map_or(&[][..], Vec::as_slice), folder);
    Ok(RoutineDef {
        schema: database.to_owned(),
        name: name.to_owned(),
        procedure: folder == Folder::Procedures,
        source: lines.join("\n"),
        grants: grant_list(&privilege_rows(&grants, 1), &PRIVILEGES),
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
    at += word(&source[at..], "PROCEDURE").or_else(|| word(&source[at..], "FUNCTION"))?;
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

/// A free name for a copy that shows the new source compiles before the
/// routine is dropped.
fn check_name(name: &str) -> String {
    format!("wds_check_{name}").chars().take(64).collect()
}

pub fn alter(maria: bool, old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
    let folder = if old.procedure {
        Folder::Procedures
    } else {
        Folder::Functions
    };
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
        statements.push(named);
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

/// Script Object of a procedure or function, from the rows of [`reads`].
/// ALTER makes it again, with MySQL's grants.
pub fn script(
    maria: bool,
    folder: Folder,
    database: &str,
    name: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let def = def(maria, folder, database, name, rows, o.quote)?;
    let routine = ddl::qualified(database, name, o.quote);
    let object = format!("{} {routine}", keyword(folder));
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!("DROP {} {exists}{routine}", keyword(folder));
    Ok(match verb {
        Verb::Drop => vec![drop],
        Verb::Grant => alter_grants(&object, &[], &def.grants),
        Verb::Revoke => alter_grants(&object, &def.grants, &[]),
        Verb::Alter if maria => vec![replacing(&def.source)],
        Verb::Alter => {
            let mut statements = vec![
                format!("DROP {} IF EXISTS {routine}", keyword(folder)),
                def.source,
            ];
            statements.extend(alter_grants(&object, &[], &def.grants));
            statements
        }
        _ if o.drop_first => vec![drop, def.source],
        _ => vec![def.source],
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
