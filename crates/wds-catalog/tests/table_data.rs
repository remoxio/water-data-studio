//! A table's rows read a page at a time, as its data tab reads them: the
//! sample's measurements on the test VM, only read, and a SQLite file's
//! table. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test table_data -- --ignored --nocapture

use std::env;

use wds_catalog::data_compare::{primary_key, table_columns};
use wds_catalog::table_data::Page;
use wds_catalog::{Dialect, Quote};
use wds_jdbc::{
    ConnectOptions, Connection, JvmOptions, ResultTable, StatementResult, drivers, jvm,
};

fn host() -> String {
    env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into())
}

fn connect(url: String, user: Option<&str>) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: url.clone(),
        user: user.map(Into::into),
        password: user.map(|_| password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .unwrap_or_else(|err| panic!("connect to {url}: {err}"))
}

fn rows(conn: &Connection, sql: &str) -> ResultTable {
    let results = conn
        .execute(sql, None)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    results
        .into_iter()
        .find_map(|result| match result {
            StatementResult::Rows(table) => Some(table),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sql} gives rows"))
}

/// Pages follow on from each other in the key's order; the count, a
/// filter by a date as read, and a typed order with a comment work.
fn pages(conn: &Connection, dialect: Dialect, schema: &str, table: &str, date: &str) {
    let q = Quote::Needed;
    let described = conn
        .query(dialect.data_columns(), &[schema, table])
        .unwrap_or_else(|err| panic!("{dialect:?} {table}: {err}"));
    let key = primary_key(&table_columns(&described.rows));
    assert!(!key.is_empty(), "{dialect:?}: {table} has a primary key");
    let page = |filter: &str, order: &str, offset, count| {
        let sql = dialect.table_page(
            &Page {
                schema,
                table,
                filter,
                order,
                key: &key,
                offset,
                rows: count,
            },
            q,
        );
        rows(conn, &sql)
    };
    let whole = page("", "", 0, 6);
    let first = page("", "", 0, 3);
    let second = page("", "", 3, 3);
    assert_eq!(whole.rows.len(), 6, "{dialect:?}");
    assert_eq!(
        [first.rows, second.rows].concat(),
        whole.rows,
        "{dialect:?}"
    );

    let count = |filter: &str| -> u64 {
        let sql = dialect.table_count(schema, table, filter, q);
        let counted = rows(conn, &sql);
        let text = counted.rows[0][0].clone().unwrap_or_default();
        text.parse()
            .unwrap_or_else(|_| panic!("{dialect:?}: {sql} counts: {text}"))
    };
    let all = count("");
    assert!(all >= 6, "{dialect:?}");
    assert_eq!(count("1 = 0"), 0, "{dialect:?}");

    let col = whole
        .columns
        .iter()
        .position(|c| c.name.eq_ignore_ascii_case(date))
        .unwrap_or_else(|| panic!("{dialect:?}: {date} is read"));
    let column = &whole.columns[col];
    let value = whole.rows[2][col].clone().expect("a date");
    let name = dialect.name(&column.name, q);
    let filter = format!(
        "{name} = {}",
        dialect.value_literal(&value, column.sql_type)
    );
    let matching = count(&filter);
    assert!(matching >= 1, "{dialect:?}: {filter}");

    let typed = page("1 = 1 -- every row", &format!("{name} DESC"), 0, 2);
    assert_eq!(typed.rows.len(), 2, "{dialect:?}");
    println!(
        "{dialect:?}: {all} rows by {key:?}; {matching} with {filter} ({})",
        column.type_name
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn postgres_pages() {
    let conn = connect(
        format!("jdbc:postgresql://{}:5432/waterdata", host()),
        Some("postgres"),
    );
    pages(
        &conn,
        Dialect::Postgres,
        "hydro",
        "measurements",
        "measured_at",
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sql_server_pages() {
    let conn = connect(
        format!(
            "jdbc:sqlserver://{}:1433;databaseName=waterdata;encrypt=true;trustServerCertificate=true",
            host()
        ),
        Some("sa"),
    );
    pages(
        &conn,
        Dialect::SqlServer,
        "hydro",
        "measurements",
        "measured_at",
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mysql_and_mariadb_pages() {
    for (dialect, prefix, port) in [
        (Dialect::MySql, "mysql", 3306),
        (Dialect::MariaDb, "mariadb", 3307),
    ] {
        let conn = connect(
            format!("jdbc:{prefix}://{}:{port}/waterdata", host()),
            Some("root"),
        );
        pages(&conn, dialect, "waterdata", "measurements", "measured_at");
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_pages() {
    let conn = connect(
        format!("jdbc:oracle:thin:@//{}:1521/FREEPDB1", host()),
        Some("system"),
    );
    pages(
        &conn,
        Dialect::Oracle,
        "HYDRO",
        "MEASUREMENTS",
        "MEASURED_AT",
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn db2_pages() {
    let conn = connect(format!("jdbc:db2://{}:50000/WDS", host()), Some("db2inst1"));
    pages(&conn, Dialect::Db2, "HYDRO", "MEASUREMENTS", "MEASURED_AT");
}

#[test]
fn sqlite_pages() {
    let dir = env::temp_dir().join(format!("wds-table-data-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pages.db");
    let _ = std::fs::remove_file(&file);
    let conn = connect(format!("jdbc:sqlite:{}", file.display()), None);
    for sql in [
        "create table readings (id integer primary key, taken text not null)",
        "insert into readings select value, '2026-10-' || (10 + value) || ' 08:00:00' \
         from (with recursive n(value) as (select 1 union all select value + 1 from n where value < 20) select value from n)",
    ] {
        conn.execute(sql, None)
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    pages(&conn, Dialect::Sqlite, "main", "readings", "taken");
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}
