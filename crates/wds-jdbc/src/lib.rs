//! Database access for Water Data Studio: JDBC drivers driven from Rust
//! through an embedded JVM, using the JNI invocation API.
//!
//! ```no_run
//! use wds_jdbc::{ConnectOptions, JvmOptions, drivers, jvm};
//!
//! jvm::start(&JvmOptions::default())?;
//! let conn = wds_jdbc::connect(&ConnectOptions {
//!     url: "jdbc:postgresql://localhost:5432/postgres".into(),
//!     user: Some("postgres".into()),
//!     password: Some("secret".into()),
//!     drivers_dir: drivers::default_drivers_dir(),
//!     ..Default::default()
//! })?;
//! let results = conn.execute("select version()", Some(100))?;
//! # Ok::<(), wds_jdbc::Error>(())
//! ```

pub mod download;
pub mod drivers;
mod error;
mod java;
pub mod jdbc;
pub mod jvm;
mod spatial;

pub use error::{Error, Result};
pub use jdbc::{
    Canceller, Column, ConnectOptions, Connection, Cursor, DriverInfo, DriverProperty, Reader,
    ResultTable, Savepoint, ServerInfo, Source, StatementError, StatementResult, Transaction,
    Value, ValueAt, ValueData, Values, checked, connect, driver_properties, probe_driver,
};
pub use jvm::JvmOptions;
