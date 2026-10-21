//! A database session: one JDBC connection owned by its own thread, so
//! blocking JDBC calls never run on the UI thread.

use std::sync::mpsc;
use std::thread;

use futures::channel::oneshot;
use wds_jdbc::{Connection, JvmOptions, drivers, jvm};

use crate::servers::Registration;

type Job = Box<dyn FnOnce(&mut Option<Connection>) + Send>;

/// Opens the connection unless it is open, with the login in `reg`.
pub fn connect(conn: &mut Option<Connection>, reg: &Registration) -> wds_jdbc::Result<()> {
    if conn.is_none() {
        jvm::start(&JvmOptions::default())?;
        let options = reg
            .connect_options(drivers::default_drivers_dir())
            .ok_or_else(|| wds_jdbc::Error::UnknownDriver(reg.server_type.clone()))?;
        *conn = Some(wds_jdbc::connect(&options)?);
    }
    Ok(())
}

/// Clones queue jobs on the same connection.
#[derive(Clone)]
pub struct Session {
    jobs: mpsc::Sender<Job>,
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
