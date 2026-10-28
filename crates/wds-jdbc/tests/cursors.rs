//! A query's rows read a page at a time, with other statements run on the
//! connection between pages, on the servers of the test VM (see `testenv/`):
//!
//!     cargo test -p wds-jdbc --test cursors -- --ignored

use std::env;

use wds_jdbc::{ConnectOptions, Connection, JvmOptions, StatementResult, Values, drivers, jvm};

fn host() -> String {
    env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into())
}

fn connect(url: &str, user: Option<&str>) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: url.into(),
        user: user.map(Into::into),
        password: user.map(|_| password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .unwrap_or_else(|err| panic!("connect to {url}: {err}"))
}

/// `rows` gives 1200 rows, numbered from 1; `other` is any other query.
fn pages(conn: &Connection, rows: &str, other: &str) {
    let (results, cursor) = conn
        .execute_paged(rows, 500, None, Values::Summary)
        .unwrap_or_else(|err| panic!("{rows}: {err}"));
    let Some(StatementResult::Rows(first)) = results.first() else {
        panic!("{rows}: no rows, {results:?}");
    };
    assert_eq!(first.rows.len(), 500);
    assert!(first.truncated);
    let cursor = cursor.expect("left open");
    conn.query(other, &[])
        .unwrap_or_else(|err| panic!("{other} between pages: {err}"));
    let (second, more) = conn.fetch(cursor, 500).expect("second page");
    assert_eq!((second.len(), more), (500, true));
    assert_eq!(second[0][0].as_deref(), Some("501"));
    let (last, more) = conn.fetch(cursor, 500).expect("last page");
    assert_eq!((last.len(), more), (200, false));
    assert_eq!(last[199][0].as_deref(), Some("1200"));
    assert!(conn.fetch(cursor, 500).is_err(), "closed at its end");

    // A maximum: its one row more tells there are more.
    let (_, cursor) = conn
        .execute_paged(rows, 500, Some(700), Values::Summary)
        .unwrap();
    let cursor = cursor.expect("left open");
    let (rest, more) = conn.fetch(cursor, 200).unwrap();
    assert_eq!((rest.len(), more), (200, true));
    conn.close_cursor(cursor);
    assert!(conn.fetch(cursor, 500).is_err(), "closed");

    // Read whole, nothing left open.
    let (results, cursor) = conn
        .execute_paged(other, 500, None, Values::Summary)
        .unwrap();
    assert!(cursor.is_none());
    assert!(matches!(results.first(), Some(StatementResult::Rows(t)) if !t.truncated));
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn postgres_pages() {
    let conn = connect(
        &format!("jdbc:postgresql://{}:5432/postgres", host()),
        Some("postgres"),
    );
    pages(
        &conn,
        "select g from generate_series(1, 1200) g",
        "select 1",
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sql_server_pages() {
    let conn = connect(
        &format!(
            "jdbc:sqlserver://{}:1433;encrypt=true;trustServerCertificate=true",
            host()
        ),
        Some("sa"),
    );
    let rows = "select top 1200 row_number() over (order by (select null)) as n \
                from sys.all_objects a cross join sys.all_objects b";
    pages(&conn, rows, "select 1");
    // Two cursors open at once, each read on.
    let (_, one) = conn
        .execute_paged(rows, 500, None, Values::Summary)
        .unwrap();
    let (_, two) = conn
        .execute_paged(rows, 500, None, Values::Summary)
        .unwrap();
    let (one, two) = (one.unwrap(), two.unwrap());
    assert_eq!(conn.fetch(two, 1).unwrap().0[0][0].as_deref(), Some("501"));
    assert_eq!(conn.fetch(one, 1).unwrap().0[0][0].as_deref(), Some("501"));
    conn.close_cursors();
    assert!(conn.fetch(one, 1).is_err());
    // Not a cursor's: read whole.
    let (results, cursor) = conn
        .execute_paged(
            "select name from sys.all_objects for json path",
            500,
            None,
            Values::Summary,
        )
        .unwrap();
    assert!(cursor.is_none());
    assert!(matches!(results.first(), Some(StatementResult::Rows(t)) if !t.truncated));
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mysql_and_mariadb_page() {
    for (prefix, port) in [("mysql", 3306), ("mariadb", 3307)] {
        let conn = connect(
            &format!("jdbc:{prefix}://{}:{port}/mysql", host()),
            Some("root"),
        );
        let rows = "select n from (select row_number() over () as n \
                    from information_schema.columns a cross join information_schema.columns b \
                    limit 1200) t";
        pages(&conn, rows, "select 1");
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_pages() {
    let conn = connect(
        &format!("jdbc:oracle:thin:@//{}:1521/FREEPDB1", host()),
        Some("wds"),
    );
    pages(
        &conn,
        "select level from dual connect by level <= 1200",
        "select 1 from dual",
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn db2_pages() {
    let conn = connect(
        &format!("jdbc:db2://{}:50000/WDS", host()),
        Some("db2inst1"),
    );
    pages(
        &conn,
        "with t(n) as (select 1 from sysibm.sysdummy1 union all \
         select n + 1 from t where n < 1200) select n from t",
        "values 1",
    );
}

#[test]
fn sqlite_pages() {
    let file = env::temp_dir().join(format!("wds-cursors-{}.db", std::process::id()));
    let conn = connect(&format!("jdbc:sqlite:{}", file.display()), None);
    pages(
        &conn,
        "with recursive t(n) as (select 1 union all select n + 1 from t where n < 1200) \
         select n from t",
        "select 1",
    );
    drop(conn);
    let _ = std::fs::remove_file(file);
}
