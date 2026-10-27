//! The database a connection is in after `USE`, as the Query Analyzer's
//! Database list follows it, on the servers of the test VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test current_database -- --ignored

use std::env;

use wds_catalog::Dialect;
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

fn host() -> String {
    env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into())
}

fn connect(url: &str, user: &str) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: url.into(),
        user: Some(user.into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .unwrap_or_else(|err| panic!("connect to {url}: {err}"))
}

/// Connected to `from`, then in `to` after `USE`, and back.
fn follows_use(dialect: Dialect, url: &str, user: &str, from: &str, to: &str) {
    let conn = connect(url, user);
    let sql = dialect.current_database().expect("a USE");
    let current = || {
        let table = conn.query(sql, &[]).unwrap();
        table.rows[0][0].clone().unwrap_or_default()
    };
    assert_eq!(current(), from, "{dialect:?}");
    conn.execute(&format!("use {to}"), None).unwrap();
    assert_eq!(current(), to, "{dialect:?}");
    conn.execute(&format!("use {from}"), None).unwrap();
    assert_eq!(current(), from, "{dialect:?}");
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sql_server_follows_use() {
    follows_use(
        Dialect::SqlServer,
        &format!(
            "jdbc:sqlserver://{}:1433;databaseName=master;encrypt=true;trustServerCertificate=true",
            host()
        ),
        "sa",
        "master",
        "waterdata",
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mysql_and_mariadb_follow_use() {
    for (dialect, prefix, port) in [
        (Dialect::MySql, "mysql", 3306),
        (Dialect::MariaDb, "mariadb", 3307),
    ] {
        follows_use(
            dialect,
            &format!("jdbc:{prefix}://{}:{port}/waterdata", host()),
            "root",
            "waterdata",
            "mysql",
        );
    }
}
