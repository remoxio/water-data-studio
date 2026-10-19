//! Every built-in driver loads from its jars and claims its example URL.
//! Needs no database server; covers drivers the test VM cannot host
//! (cloud services, IBM i, VoltDB, ...).

use wds_jdbc::{ConnectOptions, JvmOptions, drivers, jvm};

/// Drivers with no public download, which `drivers/fetch.sh` copies from
/// the vendor's installation when it is there.
const FROM_INSTALL: [&str; 3] = ["sybase", "interbase", "paraccel"];

#[test]
fn every_builtin_driver_loads() {
    jvm::start(&JvmOptions::default()).expect("JVM starts");

    let mut failures = Vec::new();
    for spec in drivers::BUILTIN {
        let dir = drivers::default_drivers_dir();
        if FROM_INSTALL.contains(&spec.id) && !spec.jars.iter().all(|jar| dir.join(jar).exists()) {
            println!(
                "{:<13} skipped: copy its jar from the vendor's install",
                spec.id
            );
            continue;
        }
        let opts = ConnectOptions {
            url: spec.example_url.into(),
            drivers_dir: drivers::default_drivers_dir(),
            ..Default::default()
        };
        match wds_jdbc::probe_driver(&opts) {
            Ok(info) if info.accepts_url => {
                println!("{:<13} {} {}", spec.id, info.class, info.version)
            }
            Ok(_) => failures.push(format!("{}: does not accept {}", spec.id, spec.example_url)),
            Err(err) => failures.push(format!("{}: {err}", spec.id)),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
