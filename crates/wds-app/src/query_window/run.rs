//! What runs on a Query Analyzer's session thread: its scripts, Explain,
//! and the tables its results come from, apart from the view.

use super::*;

pub(super) enum Outcome {
    Rows {
        table: ResultTable,
        millis: u128,
        origin: Origin,
        /// The columns data masking hid.
        masked: Vec<usize>,
        unread: Option<Unread>,
    },
    Count {
        count: i64,
        millis: u128,
    },
    Error {
        message: String,
    },
    /// A notice, a PRINT, a warning.
    Message {
        text: String,
    },
}

/// A batch's statements for a server WDS knows no SQL of: without their
/// `;`, but a block's `END;`.
pub(super) fn one_by_one(batch: &str) -> Vec<String> {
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

/// What Execute runs without a selection.
#[derive(Clone, Copy)]
pub(super) enum Scope {
    Script,
    /// The statement at the caret.
    Current,
}

/// How a window's connection runs: what stops its statements, and
/// whether each commits as it ends.
#[derive(Clone)]
pub(super) struct Link {
    pub(super) canceller: Canceller,
    pub(super) auto_commit: bool,
}

/// Connects unless connected, and runs the connection `link`'s way; true
/// for a new connection.
pub(super) fn open(
    conn: &mut Option<Connection>,
    reg: &Registration,
    link: &Link,
) -> Result<bool, String> {
    let fresh = conn.is_none();
    session::connect(conn, reg).map_err(|err| error_text(&err.to_string()))?;
    let connection = conn.as_ref().expect("connected above");
    connection.cancelled_by(link.canceller.clone());
    connection
        .set_auto_commit(link.auto_commit)
        .map_err(|err| error_text(&err.to_string()))?;
    Ok(fresh)
}

/// Runs on the window's session thread: the plan texts of each statement
/// or batch, or why there are none. With auto commit off, what runs is
/// rolled back to a savepoint, the transaction kept.
#[allow(clippy::type_complexity)]
pub(super) fn run_explain(
    conn: &mut Option<Connection>,
    reg: &Registration,
    link: &Link,
    stop: &AtomicBool,
    units: Vec<String>,
    explain: &Explain,
) -> Vec<(String, Result<Vec<Vec<Row>>, String>)> {
    if let Err(message) = open(conn, reg, link) {
        return vec![(String::new(), Err(message))];
    }
    let connection = conn.as_ref().expect("connected above");
    for sql in explain.before {
        if let Err(err) = connection.execute_checked(sql, None) {
            return vec![(sql.to_string(), Err(error_text(&err.to_string())))];
        }
    }
    let mut lost = false;
    let plans = units
        .into_iter()
        .take_while(|_| !stop.load(Ordering::Acquire) && !connection.is_uncertain())
        .map(|sql| {
            let mut rows = Vec::new();
            let mut failed = None;
            // With auto commit off, back to a savepoint in the open one.
            let tx = match explain.transaction {
                true => match connection.transaction() {
                    Ok(tx) => Some(tx),
                    Err(err) => return (sql, Err(error_text(&err.to_string()))),
                },
                false => None,
            };
            for statement in (explain.wrap)(&sql) {
                match connection.execute(&statement, None) {
                    Ok(results) => match plan_rows(results) {
                        Ok(more) => rows.push(more),
                        Err(message) => failed = Some(message),
                    },
                    Err(err) => {
                        lost |= matches!(&err, wds_jdbc::Error::Java { sql_state: Some(state), .. } if state.starts_with("08"));
                        failed = Some(error_text(&err.to_string()));
                    }
                }
                if failed.is_some() {
                    break;
                }
            }
            // Undoes the run, whatever happened.
            if let Some(Err(err)) = tx.map(Transaction::rollback) {
                let undone = session::rollback_failed(&err);
                failed = Some(match failed {
                    Some(failed) => format!("{failed}\n\n{undone}"),
                    None => undone,
                });
            }
            (sql, failed.map_or(Ok(rows), Err))
        })
        .collect();
    for sql in explain.after {
        let _ = connection.execute(sql, None);
    }
    if lost {
        *conn = None;
    }
    plans
}

/// The rows a statement returned.
pub(super) fn plan_rows(results: Vec<StatementResult>) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    for result in results {
        match result {
            StatementResult::Rows(table) => rows.extend(table.rows),
            StatementResult::Error(message) => return Err(error_text(&message.message)),
            _ => {}
        }
    }
    Ok(rows)
}

pub(super) fn text_of(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

/// Runs on the window's session thread; stops at the first error.
/// What a result's rows are changed through.
pub(super) struct Writable {
    pub(super) schema: String,
    pub(super) table: String,
    /// The primary key's columns among the result's.
    pub(super) key: Vec<usize>,
    pub(super) writable: Vec<bool>,
    /// Each column's name in the table.
    pub(super) names: Vec<String>,
}

/// Whether the rows of the result `origin` gave can be changed: when its
/// columns are one table's, with its primary key among them.
pub(super) fn writable(
    conn: &Connection,
    dialect: Dialect,
    origin: &Origin,
    columns: &[wds_jdbc::Column],
    masked: &[usize],
) -> Result<Writable, String> {
    let unknown = || "the server does not tell where its columns come from".to_owned();
    let sources: Vec<ColumnSource> = match dialect.describe_result(&origin.sql) {
        Some(_) if origin.result > 0 => {
            return Err("only the first result of a batch can be changed".into());
        }
        Some(describe) => {
            let described = conn.query(&describe, &[]).map_err(|_| unknown())?;
            let names: Vec<String> = described.columns.iter().map(|c| c.name.clone()).collect();
            described_sources(&names, &described.rows)
        }
        None if dialect == Dialect::Oracle => {
            return Err("Oracle's driver does not tell which table a column comes from".into());
        }
        None => columns
            .iter()
            .map(|column| {
                let source = &column.source;
                let schema = match dialect {
                    Dialect::MySql | Dialect::MariaDb => source.catalog.trim(),
                    Dialect::Sqlite if source.schema.trim().is_empty() => "main",
                    _ => source.schema.trim(),
                };
                let known = !schema.is_empty() && !source.table.is_empty();
                (known && !source.column.is_empty()).then(|| {
                    (
                        schema.to_owned(),
                        source.table.clone(),
                        source.column.clone(),
                    )
                })
            })
            .collect(),
    };
    if sources.len() != columns.len() {
        return Err(unknown());
    }
    let mut tables: Vec<(&str, &str)> = sources
        .iter()
        .flatten()
        .map(|(schema, table, _)| (schema.as_str(), table.as_str()))
        .collect();
    tables.sort_unstable();
    tables.dedup();
    let (schema, table) = match tables.as_slice() {
        [] => return Err("its columns are not a table's".into()),
        [one] => *one,
        _ => return Err("its columns come from more than one table".into()),
    };
    let described = conn
        .query(dialect.data_columns(), &[schema, table])
        .map_err(|err| error_text(&err.to_string()))?;
    let described = table_columns(&described.rows);
    let key = primary_key(&described);
    if key.is_empty() {
        return Err(format!("{table} has no primary key"));
    }
    let at = |name: &str| {
        sources.iter().position(|source| {
            source
                .as_ref()
                .is_some_and(|(_, _, column)| column.eq_ignore_ascii_case(name))
        })
    };
    let Some(key_cols) = key
        .iter()
        .map(|name| at(name))
        .collect::<Option<Vec<usize>>>()
    else {
        return Err(format!(
            "the primary key's columns ({}) are not all read",
            key.join(", ")
        ));
    };
    if key_cols.iter().any(|col| masked.contains(col)) {
        return Err("the primary key is masked".into());
    }
    let generated = |name: &str| {
        described
            .iter()
            .any(|column| column.generated && column.name.eq_ignore_ascii_case(name))
    };
    let writable = sources
        .iter()
        .zip(columns)
        .enumerate()
        .map(|(ix, (source, column))| {
            source.as_ref().is_some_and(|(_, _, name)| !generated(name))
                && !column.auto_increment
                && !masked.contains(&ix)
        })
        .collect();
    let names = sources
        .iter()
        .zip(columns)
        .map(|(source, column)| match source {
            Some((_, _, name)) => name.clone(),
            None => column.name.clone(),
        })
        .collect();
    Ok(Writable {
        schema: schema.to_owned(),
        table: table.to_owned(),
        key: key_cols,
        writable,
        names,
    })
}

/// What a run gave.
pub(super) struct Ran {
    pub(super) outcomes: Vec<Outcome>,
    /// Where a USE left it.
    pub(super) database: Option<String>,
    /// It ran on a new connection.
    pub(super) fresh: bool,
    /// Its connection is still open.
    pub(super) open: bool,
}

/// With `paged`, a batch of one query that only reads gives its first page,
/// the rest left to read as its grid scrolls. `stop` ends it before the
/// next batch.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_script(
    conn: &mut Option<Connection>,
    reg: &Registration,
    link: &Link,
    stop: &AtomicBool,
    batches: Vec<String>,
    output: Option<ServerOutput>,
    current: Option<&str>,
    paged: Option<sql_edit::Syntax>,
) -> Ran {
    let fresh = match open(conn, reg, link) {
        Ok(fresh) => fresh,
        Err(message) => {
            return Ran {
                outcomes: vec![Outcome::Error { message }],
                database: None,
                fresh: true,
                open: conn.is_some(),
            };
        }
    };
    // The results they are of are gone.
    conn.as_ref().expect("connected above").close_cursors();
    let mut outcomes = Vec::new();
    if let Some(output) = output
        && let Err(err) = conn
            .as_ref()
            .expect("connected above")
            .execute_checked(output.enable, None)
    {
        outcomes.push(Outcome::Error {
            message: error_text(&err.to_string()),
        });
    }
    let count = batches.len();
    for (ix, sql) in batches.into_iter().enumerate() {
        if stop.load(Ordering::Acquire) {
            outcomes.push(Outcome::Message {
                text: format!("Stopped: {} of {count} batch(es) not run.", count - ix),
            });
            break;
        }
        let start = Instant::now();
        let connection = conn.as_ref().expect("connected above");
        let result = match paged.is_some_and(|syntax| sql_edit::single_query(&sql, syntax)) {
            true => connection.execute_paged(&sql, PAGE, None, Values::Summary),
            false => connection
                .execute_as(&sql, None, Values::Summary)
                .map(|results| (results, None)),
        };
        let millis = start.elapsed().as_millis();
        // What it printed shows after its results, or before its error.
        let printed: Vec<Outcome> = output
            .and_then(|output| conn.as_ref()?.query(output.read, &[]).ok())
            .and_then(|table| table.rows.into_iter().next()?.into_iter().next()?)
            .unwrap_or_default()
            .lines()
            .map(|line| Outcome::Message {
                text: line.to_owned(),
            })
            .collect();
        match result {
            Ok((mut results, cursor)) => {
                // The first result set's, as the driver told its columns.
                let mut unread = cursor.and_then(|cursor| {
                    results.iter().find_map(|result| match result {
                        StatementResult::Rows(table) => Some(Unread {
                            cursor,
                            columns: table.columns.clone(),
                        }),
                        _ => None,
                    })
                });
                let masked = crate::data_masking::apply(reg, &sql, &mut results);
                let mut sets = 0;
                outcomes.extend(results.into_iter().map(|result| match result {
                    StatementResult::Rows(table) => {
                        let origin = Origin {
                            sql: sql.clone(),
                            result: sets,
                        };
                        let masked = masked.get(sets).cloned().unwrap_or_default();
                        sets += 1;
                        Outcome::Rows {
                            table,
                            millis,
                            origin,
                            masked,
                            unread: unread.take(),
                        }
                    }
                    StatementResult::UpdateCount(count) => Outcome::Count { count, millis },
                    StatementResult::Message(text) => Outcome::Message { text },
                    StatementResult::Error(message) => Outcome::Error {
                        message: error_text(&message.message),
                    },
                }));
                outcomes.extend(printed);
            }
            Err(err) => {
                outcomes.extend(printed);
                // SQLState class 08: the connection is gone.
                if matches!(&err, wds_jdbc::Error::Java { sql_state: Some(state), .. } if state.starts_with("08"))
                {
                    *conn = None;
                }
                outcomes.push(Outcome::Error {
                    message: error_text(&err.to_string()),
                });
                break;
            }
        }
    }
    let database = current
        .and_then(|sql| conn.as_ref()?.query(sql, &[]).ok())
        .and_then(|table| table.rows.into_iter().next()?.into_iter().next()?);
    Ran {
        outcomes,
        database,
        fresh,
        open: conn.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::one_by_one;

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
}
