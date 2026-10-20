//! Transactions on the servers of the test VM (see `testenv/`):
//!
//!     cargo test -p wds-jdbc --test transactions -- --ignored

use std::env;

use wds_jdbc::{ConnectOptions, Connection, JvmOptions, StatementResult, drivers, jvm};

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

fn run(conn: &Connection, sql: &str) {
    conn.execute(sql, None)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
}

fn count(conn: &Connection) -> String {
    match conn
        .execute("select count(*) from wds_tx_test", None)
        .unwrap()
        .first()
    {
        Some(StatementResult::Rows(table)) => table.rows[0][0].clone().unwrap_or_default(),
        other => panic!("expected rows, got {other:?}"),
    }
}

/// Rolled back, committed, and afterwards each statement commits again,
/// as another connection sees.
fn round_trip(url: &str, user: &str) {
    let conn = connect(url, user);
    let other = connect(url, user);
    let _ = conn.execute("drop table wds_tx_test", None);
    run(&conn, "create table wds_tx_test (id int)");

    conn.begin().unwrap();
    run(&conn, "insert into wds_tx_test values (1)");
    conn.rollback().unwrap();
    assert_eq!(count(&conn), "0", "{url}: rolled back");

    conn.begin().unwrap();
    run(&conn, "insert into wds_tx_test values (2)");
    conn.commit().unwrap();
    run(&conn, "insert into wds_tx_test values (3)");
    assert_eq!(count(&other), "2", "{url}: committed");

    run(&conn, "drop table wds_tx_test");
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn commit_and_rollback() {
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    round_trip(
        &format!("jdbc:postgresql://{host}:5432/postgres"),
        "postgres",
    );
    round_trip(
        &format!(
            "jdbc:sqlserver://{host}:1433;databaseName=waterdata;encrypt=true;trustServerCertificate=true"
        ),
        "sa",
    );
    round_trip(&format!("jdbc:mysql://{host}:3306/wds"), "root");
}
