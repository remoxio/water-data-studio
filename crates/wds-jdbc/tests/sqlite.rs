//! End-to-end tests through the real JVM and the SQLite JDBC driver, which
//! needs no database server. Requires a Java runtime and `WDS_DRIVERS_DIR`
//! (set for cargo in `.cargo/config.toml`).

use std::thread;

use wds_jdbc::{ConnectOptions, Connection, Error, JvmOptions, StatementResult, drivers, jvm};

fn connect_memory() -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    wds_jdbc::connect(&ConnectOptions {
        url: "jdbc:sqlite::memory:".into(),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn rows(results: Vec<StatementResult>) -> Vec<Vec<Option<String>>> {
    match results.into_iter().next() {
        Some(StatementResult::Rows(table)) => table.rows,
        other => panic!("expected rows, got {other:?}"),
    }
}

#[test]
fn round_trip() {
    let conn = connect_memory();
    conn.execute("create table t (id integer, name text)", None)
        .unwrap();
    let inserted = conn
        .execute("insert into t values (1, 'Győr'), (2, null)", None)
        .unwrap();
    assert!(matches!(inserted[..], [StatementResult::UpdateCount(2)]));

    let result = rows(
        conn.execute("select id, name from t order by id", None)
            .unwrap(),
    );
    assert_eq!(
        result,
        vec![
            vec![Some("1".into()), Some("Győr".into())],
            vec![Some("2".into()), None],
        ]
    );
}

#[test]
fn max_rows_truncates() {
    let conn = connect_memory();
    let sql = "with recursive n(x) as (select 1 union all select x + 1 from n where x < 50) select x from n";
    match &conn.execute(sql, Some(10)).unwrap()[..] {
        [StatementResult::Rows(table)] => {
            assert_eq!(table.rows.len(), 10);
            assert!(table.truncated);
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn sql_error_is_reported_and_connection_stays_usable() {
    let conn = connect_memory();
    let err = conn
        .execute("select * from missing_table", None)
        .unwrap_err();
    assert!(
        matches!(&err, Error::Java { message, .. } if message.contains("missing_table")),
        "{err}"
    );
    assert_eq!(
        rows(conn.execute("select 42", None).unwrap()),
        vec![vec![Some("42".into())]]
    );
}

#[test]
fn connections_work_from_other_threads() {
    let handles: Vec<_> = (0..4)
        .map(|i| {
            thread::spawn(move || {
                let conn = connect_memory();
                rows(conn.execute(&format!("select {i}"), None).unwrap())
            })
        })
        .collect();
    for (i, handle) in handles.into_iter().enumerate() {
        assert_eq!(handle.join().unwrap(), vec![vec![Some(i.to_string())]]);
    }
}

#[test]
fn query_binds_parameters_as_values() {
    let conn = connect_memory();
    conn.execute("create table t (name text)", None).unwrap();
    conn.execute("insert into t values ('a'), ('it''s'), ('b')", None)
        .unwrap();
    // A quote in the value must not break the SQL.
    let table = conn
        .query(
            "select name from t where name = ? or name = ?",
            &["it's", "b"],
        )
        .unwrap();
    let mut names: Vec<_> = table.rows.into_iter().map(|r| r[0].clone()).collect();
    names.sort();
    assert_eq!(names, vec![Some("b".into()), Some("it's".into())]);
}

fn count(conn: &Connection) -> String {
    rows(conn.execute("select count(*) from t", None).unwrap())[0][0]
        .clone()
        .unwrap_or_default()
}

/// A batch whose statement failed while others ran, as SQL Server's run:
/// work that must succeed whole sees its error.
#[test]
fn checked_results_fail_on_a_failed_statement() {
    let failed = wds_jdbc::StatementError {
        message: "Divide by zero error encountered.".into(),
        sql_state: Some("22012".into()),
    };
    let batch = vec![
        StatementResult::UpdateCount(1),
        StatementResult::Error(failed.clone()),
        StatementResult::UpdateCount(1),
    ];
    match wds_jdbc::checked(batch) {
        Err(Error::Java { message, sql_state }) => {
            assert_eq!(message, failed.message);
            assert_eq!(sql_state.as_deref(), Some("22012"));
        }
        other => panic!("expected the statement's error, got {other:?}"),
    }
    let fine = vec![
        StatementResult::UpdateCount(1),
        StatementResult::Message("note".into()),
    ];
    assert_eq!(wds_jdbc::checked(fine).unwrap().len(), 2);
}

#[test]
fn transactions_commit_roll_back_and_nest() {
    let conn = connect_memory();
    conn.execute("create table t (id integer)", None).unwrap();

    let tx = conn.transaction().unwrap();
    conn.execute("insert into t values (1)", None).unwrap();
    tx.rollback().unwrap();
    assert_eq!(count(&conn), "0");
    assert!(conn.auto_commit());

    let tx = conn.transaction().unwrap();
    conn.execute("insert into t values (2)", None).unwrap();
    {
        // In the open one: back to a savepoint, the outer kept open.
        let inner = conn.transaction().unwrap();
        conn.execute("insert into t values (3)", None).unwrap();
        drop(inner);
    }
    assert!(!conn.auto_commit());
    tx.commit().unwrap();
    assert_eq!(count(&conn), "1");
    assert!(conn.auto_commit());
    assert!(!conn.is_uncertain());

    // Dropped without an end: rolled back.
    let tx = conn.transaction().unwrap();
    conn.execute("insert into t values (4)", None).unwrap();
    drop(tx);
    assert_eq!(count(&conn), "1");
}

/// A rollback that fails leaves auto commit off, as turning it on would
/// commit what waits, and the connection uncertain.
#[test]
fn failed_rollback_keeps_auto_commit_off() {
    let conn = connect_memory();
    conn.execute("create table t (id integer)", None).unwrap();
    let tx = conn.transaction().unwrap();
    // Ended behind the driver's back: its rollback finds none to end.
    conn.execute("rollback", None).unwrap();
    assert!(tx.rollback().is_err());
    assert!(!conn.auto_commit());
    assert!(conn.is_uncertain());

    let fine = connect_memory();
    let tx = fine.transaction().unwrap();
    let point = fine.transaction().unwrap();
    tx.commit().unwrap();
    // The savepoint ended with the transaction it was in.
    assert!(point.rollback().is_err());
    assert!(fine.is_uncertain());
}
