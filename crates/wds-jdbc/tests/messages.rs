//! Messages heard while a statement runs, on the test VM (see `testenv/`):
//!
//!     cargo test -p wds-jdbc --test messages -- --ignored

use std::env;
use std::time::{Duration, Instant};

use wds_jdbc::{ConnectOptions, JvmOptions, drivers, jvm};

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn hears_notices_while_running() {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    let conn = wds_jdbc::connect(&ConnectOptions {
        url: format!("jdbc:postgresql://{host}:5432/postgres"),
        user: Some("postgres".into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects");
    let started = Instant::now();
    let mut heard = Vec::new();
    let results = conn
        .execute_watched(
            "do $$ begin raise notice 'first'; perform pg_sleep(1.5); raise notice 'second'; end $$",
            None,
            |message| heard.push((message, started.elapsed())),
        )
        .expect("runs");
    let finished = started.elapsed();
    let messages: Vec<&str> = heard.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(messages, ["first", "second"]);
    assert!(
        heard[0].1 + Duration::from_secs(1) < finished,
        "the first came at {:?}, the statement ended at {finished:?}",
        heard[0].1
    );
    assert_eq!(results.len(), 3, "{results:?}");
}
