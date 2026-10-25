//! Database tasks run for real: a scratch SQL Server database taken
//! offline and back, shrunk, backed up, restored as a copy; a SQLite file
//! backed up and restored; a PostgreSQL database closed and opened. Needs
//! the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test admin -- --ignored --nocapture

use std::env;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use wds_catalog::admin::{self, Backup, BackupKind, FileShrink, Restore};
use wds_catalog::{Dialect, Quote};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

const DATABASE: &str = "wds_admin_test";
const COPY: &str = "wds_admin_copy";

/// The tests make and drop the same databases.
static SERIAL: Mutex<()> = Mutex::new(());

fn host() -> String {
    env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into())
}

fn password() -> String {
    env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into())
}

fn connect(url: String, user: Option<&str>) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    wds_jdbc::connect(&ConnectOptions {
        url,
        user: user.map(Into::into),
        password: user.map(|_| password()),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn mssql(db: &str) -> Connection {
    connect(
        format!(
            "jdbc:sqlserver://{}:1433;databaseName={db};encrypt=true;trustServerCertificate=true",
            host()
        ),
        Some("sa"),
    )
}

fn run(conn: &Connection, statements: &[String]) {
    for sql in statements {
        conn.execute(sql, None)
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

fn one(conn: &Connection, sql: &str, params: &[&str]) -> String {
    let table = conn
        .query(sql, params)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
    table.rows[0][0].clone().unwrap_or_default()
}

fn state(conn: &Connection, database: &str) -> String {
    one(
        conn,
        "select state_desc from sys.databases where name = ?",
        &[database],
    )
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sql_server_tasks() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let admin = Dialect::SqlServer.admin().expect("SQL Server has tasks");
    let quote = Quote::Needed;
    let master = mssql("master");
    for db in [COPY, DATABASE] {
        let _ = master.execute(
            &format!("if db_id('{db}') is not null begin alter database {db} set single_user with rollback immediate; drop database {db}; end"),
            None,
        );
    }
    run(&master, &[format!("create database {DATABASE}")]);
    {
        let db = mssql(DATABASE);
        run(
            &db,
            &[
                "create table t (id int primary key, v nvarchar(400))".into(),
                "insert into t select top 5000 row_number() over (order by (select 0)), replicate(N'x', 400) from sys.all_objects a cross join sys.all_objects b".into(),
                "delete from t where id % 2 = 0".into(),
            ],
        );
        let files = admin::database_files(&db.query(admin.files(), &[]).unwrap().rows);
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files[1].log && files[0].megabytes > 0.);
        run(&db, &admin.shrink_database(DATABASE, Some(10), quote));
        run(&db, &admin.shrink_database(DATABASE, None, quote));
        run(&db, &admin.shrink_file(&files[1].name, FileShrink::Release));
        run(
            &db,
            &admin.shrink_file(&files[0].name, FileShrink::Reorganize(8)),
        );
    }
    assert_eq!(one(&master, admin.sessions(), &[DATABASE]), "0");

    // A full backup, verified, its progress heard as it runs.
    let folders = master.query(admin.folders(), &[]).unwrap().rows.remove(0);
    let (backups, data, logs) = (
        folders[0].clone().unwrap(),
        folders[1].clone().unwrap(),
        folders[2].clone().unwrap(),
    );
    let path = admin::join(&backups, "wds_admin_test.bak");
    let backup = Backup {
        database: DATABASE.into(),
        kind: BackupKind::Full,
        path: path.clone(),
        copy_only: false,
        overwrite: true,
        compress: false,
        checksum: true,
        verify: true,
    };
    let mut heard = Vec::new();
    for sql in admin.backup(&backup, quote) {
        master
            .execute_stoppable(&sql, None, |m| heard.push(m), &AtomicBool::new(false))
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert!(
        heard.iter().any(|m| admin.progress(m) == Some(100)),
        "{heard:?}"
    );
    let listed: Vec<String> = admin
        .read_folder(&master.query(&admin.folder(&backups), &[]).unwrap().rows)
        .into_iter()
        .filter(|(_, file)| *file)
        .map(|(name, _)| name)
        .collect();
    assert!(
        listed.contains(&"wds_admin_test.bak".to_owned()),
        "{listed:?}"
    );

    // Restored as a copy, its files named after it.
    let sets = admin.read_backup_sets(&master.query(&admin.backup_sets(&path), &[]).unwrap().rows);
    assert_eq!(sets.len(), 1);
    assert_eq!(
        (sets[0].kind, sets[0].database.as_str()),
        (BackupKind::Full, DATABASE)
    );
    let files = admin.read_backup_set_files(
        &master
            .query(&admin.backup_set_files(&path, sets[0].position), &[])
            .unwrap()
            .rows,
    );
    assert_eq!(files.iter().filter(|f| f.log).count(), 1);
    let restore = Restore {
        database: COPY.into(),
        path: path.clone(),
        position: sets[0].position,
        files: admin::relocated(&files, COPY, &data, &logs),
        replace: false,
        recovery: true,
        close_connections: true,
    };
    run(&master, &admin.restore(&restore, quote));
    assert_eq!(one(&mssql(COPY), "select count(*) from t", &[]), "2500");

    // Offline and back.
    run(&master, &admin.take_offline(COPY, true, quote));
    assert_eq!(state(&master, COPY), "OFFLINE");
    run(&master, &admin.bring_online(COPY, quote));
    assert_eq!(state(&master, COPY), "ONLINE");

    // Dropped online: an offline database leaves its files behind.
    for db in [COPY, DATABASE] {
        run(
            &master,
            &[
                format!("alter database {db} set single_user with rollback immediate"),
                format!("drop database {db}"),
            ],
        );
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn a_running_statement_stops() {
    let master = mssql("master");
    let stop = AtomicBool::new(false);
    let started = std::time::Instant::now();
    let ran = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            stop.store(true, std::sync::atomic::Ordering::Release);
        });
        master.execute_stoppable("waitfor delay '00:00:20'", None, |_| {}, &stop)
    });
    assert!(started.elapsed().as_secs() < 10, "it ran on");
    assert!(ran.is_err(), "{ran:?}");
}

#[test]
#[ignore = "needs testenv/sqlite/waterdata.db"]
fn sqlite_backup_and_restore() {
    let admin = Dialect::Sqlite.admin().expect("SQLite has tasks");
    let dir = env::temp_dir().join(format!("wds admin {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("water data.db");
    let sample = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testenv/sqlite/waterdata.db"
    );
    std::fs::copy(sample, &file).unwrap();
    let conn = connect(format!("jdbc:sqlite:{}", file.display()), None);
    let backup_file = dir.join("it's a backup.db");
    let backup = Backup {
        database: "main".into(),
        kind: BackupKind::Full,
        path: backup_file.display().to_string(),
        copy_only: false,
        overwrite: true,
        compress: false,
        checksum: false,
        verify: false,
    };
    run(&conn, &admin.backup(&backup, Quote::Needed));
    assert!(backup_file.exists());
    run(&conn, &["delete from station_photos".into()]);
    run(&conn, &admin.shrink_database("main", None, Quote::Needed));
    let restore = Restore {
        database: "main".into(),
        path: backup_file.display().to_string(),
        position: 1,
        files: Vec::new(),
        replace: true,
        recovery: true,
        close_connections: false,
    };
    for sql in admin.restore(&restore, Quote::Needed) {
        conn.execute_update(&sql)
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(one(&conn, "select count(*) from station_photos", &[]), "12");
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn postgres_offline_and_vacuum() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let admin = Dialect::Postgres.admin().expect("PostgreSQL has tasks");
    let pg = |db: &str| {
        connect(
            format!("jdbc:postgresql://{}:5432/{db}", host()),
            Some("postgres"),
        )
    };
    let postgres = pg("postgres");
    run(
        &postgres,
        &[
            format!("drop database if exists {DATABASE} with (force)"),
            format!("create database {DATABASE}"),
        ],
    );
    run(
        &pg(DATABASE),
        &admin.shrink_database(DATABASE, None, Quote::Needed),
    );
    run(
        &postgres,
        &admin.take_offline(DATABASE, true, Quote::Needed),
    );
    let allows = "select datallowconn::text from pg_database where datname = ?";
    assert_eq!(one(&postgres, allows, &[DATABASE]), "false");
    run(&postgres, &admin.bring_online(DATABASE, Quote::Needed));
    assert_eq!(one(&postgres, allows, &[DATABASE]), "true");
    run(
        &postgres,
        &[format!("drop database {DATABASE} with (force)")],
    );
}
