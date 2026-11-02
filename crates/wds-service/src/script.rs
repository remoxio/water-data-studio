//! Scripts run as the Query Analyzer runs them, for what has none: batches
//! at the separator's lines, each split into the statements its server's
//! driver takes one at a time, and what each of them gave.

use std::time::Instant;

use wds_catalog::{Dialect, format, sql_edit};
use wds_jdbc::{Connection, ResultTable, StatementResult};
use wds_servers::Registration;

use crate::connections::catalog_for;
use crate::{error_text, masking, session};

/// The Query Analyzer's statement separator, as its settings start out.
pub fn default_separator(dialect: Option<Dialect>) -> &'static str {
    match dialect {
        Some(Dialect::Oracle) => "/",
        _ => "GO",
    }
}

/// What `script` runs as: its batches, at the lines that hold only
/// `separator`, each split into the statements its server runs one by one.
pub fn units(script: &str, separator: &str, dialect: Option<Dialect>) -> Vec<String> {
    let batches = wds_catalog::batches(script, separator);
    match dialect {
        Some(dialect) => batches.iter().flat_map(|b| dialect.statements(b)).collect(),
        // Most drivers run one statement at a time, or give one result.
        None => batches.iter().flat_map(|b| one_by_one(b)).collect(),
    }
}

/// A batch's statements for a server WDS knows no SQL of: without their
/// `;`, but a block's `END;`.
pub fn one_by_one(batch: &str) -> Vec<String> {
    let syntax = sql_edit::Syntax::of(None);
    format::statement_ranges(batch, None)
        .into_iter()
        .map(|range| batch[range].trim())
        .filter(|statement| !sql_edit::words(statement, syntax).is_empty())
        .map(|statement| {
            let block = statement
                .get(statement.len().saturating_sub(4)..)
                .is_some_and(|end| end.eq_ignore_ascii_case("END;"));
            match block {
                true => statement.to_owned(),
                false => statement.trim_end_matches(';').trim_end().to_owned(),
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Each statement commits as it ends.
    AutoCommit,
    /// In one transaction, committed when every statement succeeded and
    /// else rolled back.
    Transaction,
    /// In one transaction that is always rolled back: what would fail.
    Check,
}

pub struct Script {
    /// Statements and batches, as [`units`] splits them.
    pub units: Vec<String>,
    /// Of each result set; `None` for all.
    pub max_rows: Option<usize>,
    pub mode: Mode,
}

pub enum Outcome {
    /// Masked as the server's rules say.
    Rows(ResultTable),
    Count(i64),
    /// A notice, a PRINT, a warning, what DBMS_OUTPUT printed.
    Message(String),
    Error(String),
}

/// What one statement or batch gave.
pub struct Ran {
    pub sql: String,
    pub outcomes: Vec<Outcome>,
    pub millis: u128,
}

/// Runs `script` logged in with `reg`; `each` gets what each unit gave as
/// it ends. A unit the driver fails stops the script, as does any failure
/// in a transaction. An error when one failed, saying what became of the
/// rest.
pub fn run(
    conn: &mut Option<Connection>,
    reg: &Registration,
    script: &Script,
    mut each: impl FnMut(Ran),
) -> Result<(), String> {
    session::connect(conn, reg).map_err(|err| error_text(&err.to_string()))?;
    let open = conn.as_ref().expect("connected above");
    let output = catalog_for(reg).and_then(Dialect::server_output);
    if let Some(output) = output {
        open.execute_checked(output.enable, None)
            .map_err(|err| error_text(&err.to_string()))?;
    }
    let tx = match script.mode {
        Mode::AutoCommit => None,
        Mode::Transaction | Mode::Check => Some(
            open.transaction()
                .map_err(|err| error_text(&err.to_string()))?,
        ),
    };
    let (mut ran, mut failed, mut lost) = (0, 0, false);
    for sql in &script.units {
        let start = Instant::now();
        let result = open.execute(sql, script.max_rows);
        let millis = start.elapsed().as_millis();
        // What it printed shows after its results, or before its error.
        let printed = output
            .and_then(|output| open.query(output.read, &[]).ok())
            .and_then(|table| table.rows.into_iter().next()?.into_iter().next()?)
            .unwrap_or_default();
        let printed = printed
            .lines()
            .map(|line| Outcome::Message(line.to_owned()));
        let mut outcomes = Vec::new();
        let stopped = match result {
            Ok(mut results) => {
                masking::apply(reg, sql, &mut results);
                let errors = results.iter().any(|r| r.error().is_some());
                outcomes.extend(results.into_iter().map(Outcome::from));
                outcomes.extend(printed);
                failed += usize::from(errors);
                errors && tx.is_some()
            }
            Err(err) => {
                outcomes.extend(printed);
                // SQLState class 08: the connection is gone.
                lost = matches!(&err, wds_jdbc::Error::Java { sql_state: Some(state), .. } if state.starts_with("08"));
                outcomes.push(Outcome::Error(error_text(&err.to_string())));
                failed += 1;
                true
            }
        };
        ran += 1;
        each(Ran {
            sql: sql.clone(),
            outcomes,
            millis,
        });
        if stopped {
            break;
        }
    }
    let not_run = script.units.len() - ran;
    let failure = match (failed, not_run) {
        (0, _) => None,
        (1, 0) => Some("A statement failed.".to_owned()),
        (n, 0) => Some(format!("{n} statements failed.")),
        (_, n) => Some(format!(
            "A statement failed, so the {n} after it did not run."
        )),
    };
    let ended = match (tx, failure) {
        (None, None) => Ok(()),
        (None, Some(failure)) => Err(failure),
        (Some(tx), None) if script.mode == Mode::Transaction => {
            tx.commit().map_err(|err| session::commit_failed(&err))
        }
        (Some(tx), None) => tx.rollback().map_err(|err| session::rollback_failed(&err)),
        (Some(tx), Some(failure)) => Err(session::not_kept(
            &failure,
            tx.rollback(),
            "Nothing was kept: the transaction was rolled back.",
        )),
    };
    if lost {
        *conn = None;
    }
    ended
}

impl From<StatementResult> for Outcome {
    fn from(result: StatementResult) -> Self {
        match result {
            StatementResult::Rows(table) => Outcome::Rows(table),
            StatementResult::UpdateCount(count) => Outcome::Count(count),
            StatementResult::Message(text) => Outcome::Message(text),
            StatementResult::Error(err) => Outcome::Error(error_text(&err.message)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{one_by_one, units};
    use wds_catalog::Dialect;

    #[test]
    fn splits_scripts_of_unknown_servers() {
        assert_eq!(
            one_by_one(
                "create table t (a int);\n-- note\ninsert into t values (1); select * from t"
            ),
            [
                "create table t (a int)",
                "-- note\ninsert into t values (1)",
                "select * from t"
            ]
        );
        assert_eq!(
            one_by_one("begin insert into t values (1); end;"),
            ["begin insert into t values (1); end;"]
        );
        assert!(one_by_one("-- only a comment\n").is_empty());
    }

    #[test]
    fn batches_end_at_the_separator() {
        let script = "select 1\nGO\nselect 2; select 3\ngo\n";
        assert_eq!(
            units(script, "GO", Some(Dialect::SqlServer)),
            ["select 1", "select 2; select 3"]
        );
        assert_eq!(
            units(script, "GO", None),
            ["select 1", "select 2", "select 3"]
        );
    }
}
