//! Every built-in driver loads from its jars and claims its example URL.
//! Needs no database server.

use wds_jdbc::{ConnectOptions, JvmOptions, drivers, jvm};

/// Drivers with no public download, which `drivers/fetch.sh` copies from
/// the vendor's installation when it is there.
const FROM_INSTALL: [&str; 1] = ["sybase"];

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

/// Drivers describe the properties they take, without connecting.
#[test]
fn drivers_list_their_properties() {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let mut counts = Vec::new();
    for spec in drivers::BUILTIN {
        let dir = drivers::default_drivers_dir();
        if !spec.jars.iter().all(|jar| dir.join(jar).exists()) {
            continue;
        }
        let opts = ConnectOptions {
            url: spec.example_url.into(),
            drivers_dir: dir,
            ..Default::default()
        };
        match wds_jdbc::driver_properties(&opts) {
            Ok(properties) => counts.push((spec.id, properties)),
            Err(err) => println!("{:<13} {err}", spec.id),
        }
    }
    for (id, properties) in &counts {
        println!("{id:<13} {} properties", properties.len());
        let mut names: Vec<&str> = properties.iter().map(|p| p.name.as_str()).collect();
        names.sort_unstable();
        let told = names.len();
        names.dedup();
        assert_eq!(names.len(), told, "{id} tells a property twice");
    }
    let of = |id: &str| &counts.iter().find(|(i, _)| *i == id).expect(id).1;
    let ssl = of("postgresql")
        .iter()
        .find(|p| p.name == "sslmode")
        .expect("sslmode");
    assert!(!ssl.description.is_empty());
    assert!(ssl.choices.contains(&"verify-full".to_owned()), "{ssl:?}");
    let trust = of("mssql")
        .iter()
        .find(|p| p.name == "trustServerCertificate");
    assert!(trust.is_some());
    assert!(of("oracle").iter().any(|p| p.name == "internal_logon"));
}
