//! Smoke tests against the database servers of the test VM (see `testenv/`).
//! Ignored by default because they need the VM; run them with
//!
//!     cargo test -p wds-jdbc --test servers -- --ignored
//!
//! `WDS_TESTENV_HOST` and `WDS_TESTENV_PASSWORD` override the defaults below.

use std::env;

use wds_jdbc::{ConnectOptions, JvmOptions, StatementResult, drivers, jvm};

const DEFAULT_HOST: &str = "192.168.122.60";
/// Same as `WDS_PASSWORD` in testenv/.env.
const DEFAULT_PASSWORD: &str = "Wds_Test_2026";

fn host() -> String {
    env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| DEFAULT_HOST.into())
}

fn password() -> String {
    env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| DEFAULT_PASSWORD.into())
}

/// Connects, then runs `statements` in order; the last one must return rows.
fn check(url: String, user: Option<&str>, password: Option<String>, statements: &[&str]) {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let conn = wds_jdbc::connect(&ConnectOptions {
        url: url.clone(),
        user: user.map(Into::into),
        password,
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .unwrap_or_else(|err| panic!("connect to {url}: {err}"));

    let info = conn.server_info().expect("server info");
    println!(
        "{} {} | {} {}",
        info.product_name, info.product_version, info.driver_name, info.driver_version
    );

    let (last, setup) = statements.split_last().expect("at least one statement");
    for sql in setup {
        conn.execute(sql, None)
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let results = conn
        .execute(last, Some(10))
        .unwrap_or_else(|err| panic!("{last}: {err}"));
    match results.first() {
        Some(StatementResult::Rows(table)) if !table.rows.is_empty() => {
            println!("{:?}", table.rows[0])
        }
        other => panic!("{last}: expected rows, got {other:?}"),
    }
}

/// One ignored test per server. `$url` may use `{host}`.
macro_rules! server_test {
    ($name:ident, $url:literal, $user:expr, $password:expr, $($sql:literal),+ $(,)?) => {
        #[test]
        #[ignore = "needs the test VM, see testenv/README.md"]
        fn $name() {
            check(format!($url, host = host()), $user, $password, &[$($sql),+]);
        }
    };
}

server_test!(
    postgresql,
    "jdbc:postgresql://{host}:5432/postgres",
    Some("postgres"),
    Some(password()),
    "select version()"
);

server_test!(
    mysql,
    "jdbc:mysql://{host}:3306/wds",
    Some("root"),
    Some(password()),
    "select version()"
);

server_test!(
    mariadb,
    "jdbc:mariadb://{host}:3307/wds",
    Some("root"),
    Some(password()),
    "select version()"
);

server_test!(
    mssql,
    "jdbc:sqlserver://{host}:1433;encrypt=true;trustServerCertificate=true",
    Some("sa"),
    Some(password()),
    "select @@version"
);

server_test!(
    mssql_jtds,
    "jdbc:jtds:sqlserver://{host}:1433/master",
    Some("sa"),
    Some(password()),
    "select @@version"
);

server_test!(
    oracle,
    "jdbc:oracle:thin:@//{host}:1521/FREEPDB1",
    Some("wds"),
    Some(password()),
    "select banner_full from v$version"
);

server_test!(
    db2,
    "jdbc:db2://{host}:50000/WDS",
    Some("db2inst1"),
    Some(password()),
    "select service_level from table(sysproc.env_get_inst_info())"
);

// The Informix image's built-in account.
server_test!(
    informix,
    "jdbc:informix-sqli://{host}:9088/sysmaster:INFORMIXSERVER=informix",
    Some("informix"),
    Some("in4mix".into()),
    "select dbinfo('version', 'full') from systables where tabid = 1"
);

// The datagrip/sybase image's built-in account.
server_test!(
    sybase,
    "jdbc:sybase:Tds:{host}:5000/master",
    Some("sa"),
    Some("myPassword".into()),
    "select @@version"
);

server_test!(
    sybase_jtds,
    "jdbc:jtds:sybase://{host}:5000/master",
    Some("sa"),
    Some("myPassword".into()),
    "select @@version"
);

server_test!(
    derby,
    "jdbc:derby://{host}:1527/wds;create=true",
    Some("wds"),
    None,
    "values syscs_util.syscs_get_database_property('DataDictionaryVersion')"
);

server_test!(
    hive,
    "jdbc:hive2://{host}:10000/default",
    Some("hive"),
    None,
    "show databases"
);

server_test!(
    cassandra,
    "jdbc:cassandra://{host}:9042/system?localdatacenter=datacenter1",
    None,
    None,
    "select release_version, cluster_name from system.local"
);

// Enterprise server; the SQL schema comes from the mongo-schema service.
server_test!(
    mongodb,
    "jdbc:mongodb://{host}:27018/wds?authSource=admin",
    Some("wds"),
    Some(password()),
    "select name, river, level_cm from stations order by name"
);

/// MongoDB's official JDBC driver refuses Community servers by design.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mongodb_community_is_refused() {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let err = wds_jdbc::connect(&ConnectOptions {
        url: format!("jdbc:mongodb://{}:27017/wds?authSource=admin", host()),
        user: Some("wds".into()),
        password: Some(password()),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .err()
    .expect("the driver must refuse a Community server");
    assert!(
        err.to_string().contains("Community edition detected"),
        "{err}"
    );
}
