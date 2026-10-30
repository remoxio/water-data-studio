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

/// With auto commit off: a savepoint undoes only what followed it, the
/// connection closed rolls back, and a commit keeps.
fn manual(url: &str, user: &str, table: &str) {
    let conn = connect(url, user);
    let other = connect(url, user);
    let count = |conn: &Connection| match conn
        .execute(&format!("select count(*) from {table}"), None)
        .unwrap()
        .first()
    {
        Some(StatementResult::Rows(table)) => table.rows[0][0].clone().unwrap_or_default(),
        other => panic!("expected rows, got {other:?}"),
    };
    let _ = conn.execute(&format!("drop table {table}"), None);
    run(&conn, &format!("create table {table} (id int)"));

    conn.set_auto_commit(false).unwrap();
    run(&conn, &format!("insert into {table} values (1)"));
    let point = conn.savepoint().unwrap();
    run(&conn, &format!("insert into {table} values (2)"));
    conn.rollback_to(&point).unwrap();
    assert_eq!(count(&conn), "1", "{url}: back to the savepoint");
    conn.end(true).unwrap();
    assert_eq!(count(&other), "1", "{url}: committed");
    assert!(!conn.auto_commit(), "{url}: still manual");

    run(&conn, &format!("insert into {table} values (3)"));
    drop(conn);
    assert_eq!(count(&other), "1", "{url}: closed, rolled back");
    run(&other, &format!("drop table {table}"));
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn manual_commit_and_savepoints() {
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    manual(
        &format!("jdbc:postgresql://{host}:5432/wds_scratch"),
        "postgres",
        "wds_tx_manual",
    );
    manual(
        &format!(
            "jdbc:sqlserver://{host}:1433;databaseName=wds_scratch;encrypt=true;trustServerCertificate=true"
        ),
        "sa",
        "wds_tx_manual",
    );
    manual(
        &format!("jdbc:mysql://{host}:3306/wds"),
        "root",
        "wds_tx_manual",
    );
    manual(
        &format!("jdbc:oracle:thin:@//{host}:1521/FREEPDB1"),
        "system",
        "wds_tx_manual",
    );
}

/// A statement sleeping on the server stops when cancelled from another
/// thread, with the server's message.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn cancels_a_running_statement() {
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let servers = [
        (
            format!("jdbc:postgresql://{host}:5432/postgres"),
            "postgres",
            "select pg_sleep(30)",
        ),
        (
            format!("jdbc:sqlserver://{host}:1433;encrypt=true;trustServerCertificate=true"),
            "sa",
            "waitfor delay '00:00:30'",
        ),
        (
            format!("jdbc:mysql://{host}:3306/wds"),
            "root",
            "select sleep(30)",
        ),
        (
            format!("jdbc:oracle:thin:@//{host}:1521/FREEPDB1"),
            "system",
            "select count(*) from all_objects a, all_objects b, all_objects c",
        ),
    ];
    for (url, user, sleep) in servers {
        let conn = connect(&url, user);
        let canceller = wds_jdbc::Canceller::default();
        conn.cancelled_by(canceller.clone());
        let started = std::time::Instant::now();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            canceller.cancel();
        });
        let ran = conn.execute(sleep, None);
        stopper.join().unwrap();
        let took = started.elapsed();
        assert!(took.as_secs() < 15, "{url}: took {took:?}, {ran:?}");
        // MySQL's SLEEP() gives 1 when interrupted rather than failing.
        assert!(ran.is_err() || url.contains("mysql"), "{url}: {ran:?}");
        eprintln!(
            "{url}: stopped after {took:?}: {:?}",
            ran.err().map(|e| e.to_string())
        );
        // The connection still runs statements.
        conn.execute("select 1", None)
            .or_else(|_| conn.execute("select 1 from dual", None))
            .unwrap_or_else(|err| panic!("{url}: after a cancel: {err}"));
    }
}
