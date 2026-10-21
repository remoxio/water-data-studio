//! Data Compare against waterdata and waterdata2 of the test VM: the script
//! that makes waterdata2's rows like waterdata's leaves no differences. It
//! runs in a transaction that is rolled back. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test data_compare -- --ignored --nocapture

use std::env;

use wds_catalog::data_compare::{
    DataColumn, DataSide, Direction, RowStatus, Statements, ValueKind, compare, script, select,
    table_columns,
};
use wds_catalog::{Dialect, Quote};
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

fn host() -> String {
    env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into())
}

/// The table's rows as the app reads them.
fn read(
    conn: &Connection,
    dialect: Dialect,
    schema: &str,
    table: &str,
    key: &[String],
) -> DataSide {
    let described = conn
        .query(dialect.data_columns(), &[schema, table])
        .unwrap_or_else(|err| panic!("{table}: {err}"));
    let described = table_columns(&described.rows);
    assert!(!described.is_empty(), "{schema}.{table} has columns");
    let sql = select(
        dialect,
        schema,
        table,
        &described,
        &[],
        key,
        "",
        Quote::Needed,
    )
    .unwrap();
    let rows = match conn
        .execute(&sql, None)
        .unwrap_or_else(|err| panic!("{sql}: {err}"))
        .remove(0)
    {
        StatementResult::Rows(rows) => rows,
        other => panic!("{sql}: {other:?}"),
    };
    let columns = rows
        .columns
        .iter()
        .map(|column| {
            let about = described
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(&column.name));
            DataColumn {
                name: column.name.clone(),
                kind: if about.is_some_and(|c| c.hex) {
                    ValueKind::Binary
                } else {
                    ValueKind::of_sql_type(column.sql_type)
                },
                identity: column.auto_increment,
                generated: about.is_some_and(|c| c.generated),
            }
        })
        .collect();
    DataSide {
        columns,
        rows: rows.rows,
    }
}

/// Compares `table` of both databases, runs the script that makes the
/// target like the source and compares again, in the target's transaction.
fn round_trip(
    dialect: Dialect,
    source: &Connection,
    target: &Connection,
    (source_schema, target_schema): (&str, &str),
    table: &str,
    key: &[&str],
) {
    let key: Vec<String> = key.iter().map(|k| k.to_string()).collect();
    let before = read(source, dialect, source_schema, table, &key);
    let after = read(target, dialect, target_schema, table, &key);
    let comparison = compare(&before, &after, &key, false).unwrap();
    let differing = comparison.rows.len() - comparison.count(RowStatus::Same);
    println!(
        "{dialect:?} {table}: {} rows, {differing} differ ({} different, {} only in source, {} only in target)",
        comparison.rows.len(),
        comparison.count(RowStatus::Different),
        comparison.count(RowStatus::OnlySource),
        comparison.count(RowStatus::OnlyTarget),
    );
    assert!(differing > 0, "{dialect:?} {table}: waterdata2 differs");
    let statements = script(
        &comparison,
        &before,
        &after,
        Direction::TargetLikeSource,
        Statements {
            insert: true,
            update: true,
            delete: true,
        },
        &dialect.qualified(target_schema, table, Quote::Needed),
        dialect,
        Quote::Needed,
    );
    for sql in &statements {
        if let Err(err) = target.execute(sql, None) {
            let _ = target.rollback();
            panic!("{dialect:?} {table}: {sql}\n{err}");
        }
    }
    let fixed = read(target, dialect, target_schema, table, &key);
    let again = compare(&before, &fixed, &key, false).unwrap();
    let left: Vec<_> = again
        .rows
        .iter()
        .filter(|row| row.status != RowStatus::Same)
        .take(3)
        .collect();
    if !left.is_empty() {
        for row in &left {
            for &c in &row.different {
                let (sc, tc) = again.columns[c];
                println!(
                    "  {}: {:?} vs {:?}",
                    before.columns[sc].name,
                    row.source.map(|r| &before.rows[r][sc]),
                    row.target.map(|r| &fixed.rows[r][tc])
                );
            }
        }
        let _ = target.rollback();
        panic!("{dialect:?} {table}: still different after the script: {left:?}");
    }
}

/// Every table of [`TABLES`] in one transaction, rolled back.
fn round_trips(dialect: Dialect, source: &Connection, target: &Connection, schemas: (&str, &str)) {
    target.begin().unwrap();
    for (table, key) in TABLES {
        round_trip(dialect, source, target, schemas, table, key);
    }
    target.rollback().unwrap();
}

/// In an order the foreign keys allow: stations are deleted before their
/// river, and a station is there before its readings and alerts. Alerts go
/// before the readings, whose trigger raises new ones.
const TABLES: [(&str, &[&str]); 4] = [
    ("stations", &["station_id"]),
    ("rivers", &["river_id"]),
    ("alerts", &["alert_no"]),
    ("measurements", &["measurement_id"]),
];

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn postgres_scripts_make_the_rows_alike() {
    let url = |db: &str| format!("jdbc:postgresql://{}:5432/{db}", host());
    let source = connect(&url("waterdata"), "postgres");
    let target = connect(&url("waterdata2"), "postgres");
    round_trips(Dialect::Postgres, &source, &target, ("hydro", "hydro"));
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sqlserver_scripts_make_the_rows_alike() {
    let url = |db: &str| {
        format!(
            "jdbc:sqlserver://{}:1433;databaseName={db};encrypt=true;trustServerCertificate=true",
            host()
        )
    };
    let source = connect(&url("waterdata"), "sa");
    let target = connect(&url("waterdata2"), "sa");
    round_trips(Dialect::SqlServer, &source, &target, ("hydro", "hydro"));
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mysql_and_mariadb_scripts_make_the_rows_alike() {
    for (dialect, port) in [(Dialect::MySql, 3306), (Dialect::MariaDb, 3307)] {
        let prefix = if dialect == Dialect::MySql {
            "mysql"
        } else {
            "mariadb"
        };
        let url = |db: &str| format!("jdbc:{prefix}://{}:{port}/{db}", host());
        let source = connect(&url("waterdata"), "root");
        let target = connect(&url("waterdata2"), "root");
        round_trips(dialect, &source, &target, ("waterdata", "waterdata2"));
    }
}
