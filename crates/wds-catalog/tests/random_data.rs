//! Random rows and tables against the test VM's servers: the rows go in, in
//! a transaction rolled back after; a random table is made, filled and
//! dropped. Ignored by default because they need the VM:
//!
//!     cargo test -p wds-catalog --test random_data -- --ignored

use std::env;

use wds_catalog::random_data::{self, Rng};
use wds_catalog::table::TableDef;
use wds_catalog::{Dialect, Quote, Row};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

fn connect(url: &str, user: &str) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: url.replace("{host}", &host),
        user: Some(user.into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn rows(conn: &Connection, sql: &str, params: &[&str]) -> Vec<Row> {
    conn.query(sql, params)
        .unwrap_or_else(|err| panic!("{sql}: {err}"))
        .rows
}

fn table(conn: &Connection, dialect: Dialect, schema: &str, name: &str) -> TableDef {
    let forms = dialect.forms();
    let read: Vec<Vec<Row>> = forms
        .table_reads(schema, name)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(conn, sql, &params)
        })
        .collect();
    forms.table_def(schema, name, &read)
}

/// Random rows of `tables`, parents first, go in: each table takes some; a
/// row refused is rolled back to its savepoint.
fn fills(conn: &Connection, dialect: Dialect, schema: &str, tables: &[&str]) {
    let (save, back) = match dialect {
        Dialect::SqlServer => ("SAVE TRANSACTION wds_row", "ROLLBACK TRANSACTION wds_row"),
        _ => ("SAVEPOINT wds_row", "ROLLBACK TO SAVEPOINT wds_row"),
    };
    let types = dialect
        .forms()
        .user_types()
        .map(|sql| random_data::user_types(&rows(conn, sql, &[])))
        .unwrap_or_default();
    let defs: Vec<TableDef> = tables
        .iter()
        .map(|name| table(conn, dialect, schema, name))
        .collect();
    conn.begin().expect("begin");
    // Oracle's driver commits on closing: roll back even on a panic.
    struct Back<'a>(&'a Connection);
    impl Drop for Back<'_> {
        fn drop(&mut self) {
            let _ = self.0.rollback();
        }
    }
    let _back = Back(conn);
    // SQL Server saves only within a transaction begun.
    if dialect == Dialect::SqlServer {
        conn.execute("BEGIN TRANSACTION", None).expect("begin");
    }
    let mut rng = Rng::new(7);
    for ix in random_data::order(&defs) {
        let plan = match random_data::plan(&defs[ix], dialect, Quote::Needed, &types, true, true) {
            Ok(plan) => plan,
            Err(err) => {
                println!("{dialect:?}: skipped, {err}");
                continue;
            }
        };
        let read: Vec<Vec<Row>> = plan
            .reads()
            .iter()
            .map(|sql| rows(conn, sql, &[]))
            .collect();
        let made = plan
            .rows(&read, 10, &mut rng)
            .unwrap_or_else(|err| panic!("{dialect:?}: {err}"));
        let mut went = 0;
        for sql in plan.inserts(&made, Quote::Needed) {
            conn.execute(save, None).expect("savepoint");
            match conn.execute(&sql, None) {
                Ok(_) => went += 1,
                Err(err) => {
                    println!("{dialect:?}: {sql}: {err}");
                    // A trigger's error can end SQL Server's transaction.
                    if conn.execute(back, None).is_err() && dialect == Dialect::SqlServer {
                        conn.execute("BEGIN TRANSACTION", None)
                            .expect("begin again");
                    }
                }
            }
        }
        println!("{dialect:?}: {} took {went} of {}", plan.table, made.len());
        // Triggers and assertions turn some down.
        assert!(
            went > 0 || made.is_empty(),
            "{dialect:?}: {} took none",
            plan.table
        );
    }
}

/// A random table is made, filled and dropped.
fn makes(conn: &Connection, dialect: Dialect, schema: &str, name: &str) {
    let mut rng = Rng::new(11);
    let types = dialect.forms().sample_types();
    let def = random_data::random_table(schema, name, "COL_", 6, types, true, &mut rng);
    let quote = Quote::Needed;
    let made = dialect.forms().create_table(&def, quote);
    for sql in &made {
        conn.execute(sql, None)
            .unwrap_or_else(|err| panic!("{dialect:?}: {sql}: {err}"));
    }
    let plan = random_data::plan(&def, dialect, quote, &[], true, false).expect("a plan");
    let rows = plan.rows(&[], 10, &mut rng).expect("rows");
    let filled = plan.inserts(&rows, quote).iter().try_for_each(|sql| {
        conn.execute(sql, None)
            .map(|_| ())
            .map_err(|err| format!("{sql}: {err}"))
    });
    let drop = format!(
        "DROP TABLE {}",
        match schema {
            "" => dialect.name(name, quote),
            schema => format!(
                "{}.{}",
                dialect.name(schema, quote),
                dialect.name(name, quote)
            ),
        }
    );
    conn.execute(&drop, None).expect("drop");
    filled.unwrap_or_else(|err| panic!("{dialect:?}: {err}"));
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn postgres_takes_random_rows() {
    let conn = connect("jdbc:postgresql://{host}:5432/waterdata", "postgres");
    let tables = [
        "rivers",
        "stations",
        "measurements",
        "alerts",
        "maintenance_windows",
        "station_audit",
    ];
    fills(&conn, Dialect::Postgres, "hydro", &tables);
    makes(&conn, Dialect::Postgres, "public", "wds_random_test");
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mysql_and_mariadb_take_random_rows() {
    let tables = [
        "rivers",
        "stations",
        "measurements",
        "alerts",
        "maintenance_windows",
    ];
    for (url, dialect) in [
        ("jdbc:mysql://{host}:3306/waterdata", Dialect::MySql),
        ("jdbc:mariadb://{host}:3307/waterdata", Dialect::MariaDb),
    ] {
        let conn = connect(url, "root");
        // MariaDB's measurements trigger turns down every insert there.
        let tables: Vec<&str> = tables
            .iter()
            .copied()
            .filter(|t| !(dialect == Dialect::MariaDb && *t == "measurements"))
            .collect();
        fills(&conn, dialect, "waterdata", &tables);
        makes(&conn, dialect, "waterdata", "wds_random_test");
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sql_server_takes_random_rows() {
    let conn = connect(
        "jdbc:sqlserver://{host}:1433;databaseName=waterdata;encrypt=true;trustServerCertificate=true",
        "sa",
    );
    let tables = [
        "rivers",
        "stations",
        "measurements",
        "alerts",
        "maintenance_windows",
    ];
    fills(&conn, Dialect::SqlServer, "hydro", &tables);
    makes(&conn, Dialect::SqlServer, "dbo", "wds_random_test");
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_takes_random_rows() {
    let conn = connect("jdbc:oracle:thin:@//{host}:1521/FREEPDB1", "system");
    let tables = [
        "RIVERS",
        "STATIONS",
        "MEASUREMENTS",
        "ALERT_LEVELS",
        "ALERTS",
    ];
    fills(&conn, Dialect::Oracle, "HYDRO", &tables);
    makes(&conn, Dialect::Oracle, "HYDRO", "WDS_RANDOM_TEST");
}
