//! A database session: one JDBC connection owned by its own thread, so
//! blocking JDBC calls never run on the UI thread.

use std::sync::mpsc;
use std::thread;

use futures::channel::oneshot;
use wds_catalog::Dialect;
use wds_jdbc::{Connection, JvmOptions, ResultTable, drivers, jvm};
use wds_servers::Registration;

use crate::error_text;

type Job = Box<dyn FnOnce(&mut Option<Connection>) + Send>;

/// Opens the connection unless it is open, with the login in `reg`.
pub fn connect<'a>(
    conn: &'a mut Option<Connection>,
    reg: &Registration,
) -> wds_jdbc::Result<&'a Connection> {
    close_uncertain(conn);
    let open = match conn.take() {
        Some(open) => open,
        None => {
            jvm::start(&JvmOptions::default())?;
            let options = reg
                .open_options(drivers::default_drivers_dir())
                .map_err(|err| wds_jdbc::Error::Io(std::io::Error::other(err)))?;
            let opened = wds_jdbc::connect(&options)?;
            if wds_servers::dialect(&reg.server_type) == Some(Dialect::MySql4) {
                opened.read_with(legacy_catalog);
            }
            opened
        }
    };
    Ok(conn.insert(open))
}

/// MySQL 4.x's catalog, read with SHOW statements.
fn legacy_catalog(
    conn: &Connection,
    sql: &str,
    params: &[&str],
) -> Option<wds_jdbc::Result<ResultTable>> {
    let mut run = |sql: &str| {
        let shown = conn.query(sql, &[]).map_err(|err| err.to_string())?;
        let columns = shown.columns.into_iter().map(|c| c.name).collect();
        Ok((columns, shown.rows))
    };
    let rows = wds_catalog::mysql::legacy::read(sql, params, &mut run)?;
    Some(
        rows.map(|rows| ResultTable {
            columns: Vec::new(),
            rows,
            truncated: false,
        })
        .map_err(|message| wds_jdbc::Error::Java {
            message,
            sql_state: None,
        }),
    )
}

/// A connection whose commit or rollback failed is closed, not used on:
/// what its transaction kept is not known.
fn close_uncertain(conn: &mut Option<Connection>) {
    if conn.as_ref().is_some_and(Connection::is_uncertain) {
        *conn = None;
    }
}

/// `failed`, and what became of the work that ran before it: `undone`
/// once rolled back, else that it may be kept.
pub fn not_kept(failed: &str, rollback: wds_jdbc::Result<()>, undone: &str) -> String {
    match rollback {
        Ok(()) if undone.is_empty() => failed.to_owned(),
        Ok(()) => format!("{failed}\n\n{undone}"),
        Err(err) => format!("{failed}\n\n{}", rollback_failed(&err)),
    }
}

pub fn rollback_failed(err: &wds_jdbc::Error) -> String {
    format!(
        "Rolling back failed, so what ran may be kept: {}\nThe connection was closed.",
        error_text(&err.to_string())
    )
}

pub fn commit_failed(err: &wds_jdbc::Error) -> String {
    format!(
        "Committing failed: {}\nWhether it was saved is not known; the connection was closed.",
        error_text(&err.to_string())
    )
}

/// Clones queue jobs on the same connection.
#[derive(Clone)]
pub struct Session {
    jobs: mpsc::Sender<Job>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        let (jobs, queue) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("wds-session".into())
            .spawn(move || {
                let mut conn = None;
                for job in queue {
                    job(&mut conn);
                    close_uncertain(&mut conn);
                }
            })
            .expect("spawn session thread");
        Self { jobs }
    }

    /// Runs `f` on the session thread, after any jobs queued before it.
    /// The receiver yields `f`'s result; it is cancelled if the thread died.
    pub fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Option<Connection>) -> T + Send + 'static,
    ) -> oneshot::Receiver<T> {
        let (tx, rx) = oneshot::channel();
        // A send error means the thread is gone; dropping `tx` then cancels `rx`.
        let _ = self.jobs.send(Box::new(move |conn| {
            let _ = tx.send(f(conn));
        }));
        rx
    }
}
