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
