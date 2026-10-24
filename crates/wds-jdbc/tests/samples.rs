//! The waterdata sample of each server (testenv/*/waterdata.*), through the
//! real JDBC drivers. Needs the test VM with the samples loaded
//! (testenv/load-samples.sh):
//!
//!     cargo test -p wds-jdbc --test samples -- --ignored

use std::env;

use wds_jdbc::{ConnectOptions, JvmOptions, StatementResult, drivers, jvm};

fn host() -> String {
    env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into())
}

fn password() -> String {
    env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into())
}

/// Runs each query and compares its first row, as text, with the expected
/// one; a value ending in `*` is the start of the value.
fn expect(url: String, user: Option<&str>, password: Option<String>, checks: &[(&str, &[&str])]) {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let conn = wds_jdbc::connect(&ConnectOptions {
        url: url.clone(),
        user: user.map(Into::into),
        password,
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .unwrap_or_else(|err| panic!("connect to {url}: {err}"));
    for (sql, expected) in checks {
        let results = conn
            .execute(sql, Some(1))
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
        let Some(StatementResult::Rows(table)) = results.first() else {
            panic!("{sql}: expected rows, got {results:?}");
        };
        let row: Vec<String> = table.rows[0]
            .iter()
            .map(|value| value.clone().unwrap_or_default())
            .collect();
        let matches = row.len() == expected.len()
            && row.iter().zip(*expected).all(|(value, expected)| {
                match expected.strip_suffix('*') {
                    Some(start) => value.starts_with(start),
                    None => value == expected,
                }
            });
        assert!(matches, "{sql}: {row:?}, expected {expected:?}");
    }
}

macro_rules! sample_test {
    ($name:ident, $url:literal, $user:expr, $password:expr, $($sql:literal => [$($value:literal),+]),+ $(,)?) => {
        #[test]
        #[ignore = "needs the test VM with the samples loaded, see testenv/README.md"]
        fn $name() {
            expect(
                format!($url, host = host()),
                $user,
                $password,
                &[$(($sql, &[$($value),+])),+],
            );
        }
    };
}

sample_test!(
    postgresql,
    "jdbc:postgresql://{host}:5432/waterdata",
    Some("postgres"),
    Some(password()),
    "select (select count(*) from hydro.measurements), (select count(*) from hydro.alerts)"
        => ["32175", "710"],
    "select count(*), sum(length(photo)) from hydro.station_photos" => ["12", "4931"],
    "select photo from hydro.station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    mysql,
    "jdbc:mysql://{host}:3306/waterdata",
    Some("root"),
    Some(password()),
    "select (select count(*) from measurements), (select count(*) from alerts), (select count(*) from open_alerts)"
        => ["32175", "743", "679"],
    "select count(*), sum(length(photo)) from station_photos" => ["12", "4931"],
    "select photo from station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    mariadb,
    "jdbc:mariadb://{host}:3307/waterdata",
    Some("root"),
    Some(password()),
    "select (select count(*) from measurements), (select count(*) from alerts), (select count(*) from open_alerts)"
        => ["32175", "743", "679"],
    "select count(*), sum(length(photo)) from station_photos" => ["12", "4931"],
    "select photo from station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    mssql,
    "jdbc:sqlserver://{host}:1433;databaseName=waterdata;encrypt=true;trustServerCertificate=true",
    Some("sa"),
    Some(password()),
    "select (select count(*) from hydro.measurements), (select count(*) from hydro.alerts), (select count(*) from hydro.stations)"
        => ["32175", "742", "16"],
    "select count(*), sum(datalength(photo)) from hydro.station_photos" => ["12", "4931"],
    "select photo from hydro.station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    sybase,
    "jdbc:sybase:Tds:{host}:5000/waterdata",
    Some("sa"),
    Some("myPassword".into()),
    "select (select count(*) from hydro.measurements), (select count(*) from hydro.alerts), (select count(*) from hydro.stations)"
        => ["32175", "742", "16"],
    "select count(*), sum(datalength(photo)) from hydro.station_photos" => ["12", "4931"],
    "select photo from hydro.station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    oracle,
    "jdbc:oracle:thin:@//{host}:1521/FREEPDB1",
    Some("hydro"),
    Some(password()),
    "select (select count(*) from hydro.measurements), (select count(*) from hydro.alerts), (select count(*) from hydro.open_alerts) from dual"
        => ["32175", "750", "686"],
    "select count(*), sum(dbms_lob.getlength(photo)) from hydro.station_photos" => ["12", "4931"],
    "select photo from hydro.station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    db2,
    "jdbc:db2://{host}:50000/WDS",
    Some("db2inst1"),
    Some(password()),
    "values ((select count(*) from hydro.measurements), (select count(*) from hydro.alerts), (select count(*) from hydro.open_alerts))"
        => ["32175", "739", "676"],
    "select count(*), sum(length(photo)) from hydro.station_photos" => ["12", "4931"],
    "select photo from hydro.station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    derby,
    "jdbc:derby://{host}:1527/waterdata",
    Some("wds"),
    None,
    "values ((select count(*) from hydro.measurements), (select count(*) from hydro.alerts), (select count(*) from hydro.open_alerts))"
        => ["32175", "739", "676"],
    "select count(*), sum(length(photo)) from hydro.station_photos" => ["12", "4931"],
    "select photo from hydro.station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    informix,
    "jdbc:informix-sqli://{host}:9088/waterdata:INFORMIXSERVER=informix",
    Some("informix"),
    Some("in4mix".into()),
    "select (select count(*) from measurements), (select count(*) from alerts) from systables where tabid = 1"
        => ["32175", "748"],
    "select count(*) from station_photos" => ["12"],
    "select photo from station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    hive,
    "jdbc:hive2://{host}:10000/waterdata",
    Some("hive"),
    None,
    "select count(*) from measurements" => ["32175"],
    "select count(*) from open_alerts" => ["687"],
    "select count(*) from station_photos" => ["12"],
    "select photo from station_photos order by station_id" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    cassandra,
    "jdbc:cassandra://{host}:9042/waterdata?localdatacenter=datacenter1",
    None,
    None,
    "select count(*) from measurements" => ["32175"],
    "select count(*) from alerts where acknowledged = false" => ["687"],
    "select count(*) from station_photos" => ["12"],
    "select photo from station_photos where station_id = 1" => ["0x89504E470D0A1A0A*"],
);

sample_test!(
    mongodb,
    "jdbc:mongodb://{host}:27018/waterdata?authSource=admin",
    Some("wds"),
    Some(password()),
    "select count(*) from measurements" => ["32175"],
    "select count(*) from open_alerts" => ["687"],
    "select count(*) from station_photos" => ["12"],
    "select photo from station_photos where _id = 1" => ["0x89504E470D0A1A0A*"],
);

/// Built on the host by testenv/sqlite/load-sample.sh.
#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn sqlite() {
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testenv/sqlite/waterdata.db"
    );
    expect(
        format!("jdbc:sqlite:{file}"),
        None,
        None,
        &[
            (
                "select (select count(*) from measurements), (select count(*) from alerts)",
                &["32175", "748"],
            ),
            (
                "select count(*), sum(length(photo)) from station_photos",
                &["12", "4931"],
            ),
            (
                "select photo from station_photos order by station_id",
                &["0x89504E470D0A1A0A*"],
            ),
        ],
    );
}
