//! Database tasks run for real: a scratch SQL Server database taken
//! offline and back, shrunk, backed up, restored as a copy, detached and
//! attached; a SQLite file backed up and restored; a PostgreSQL database
//! closed and opened; MySQL's and MariaDB's tables optimized; an Oracle
//! schema exported and imported as a copy. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test admin -- --ignored --nocapture

use std::env;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use wds_catalog::admin::{
    self, Attach, Backup, BackupKind, Existing, Export, FileShrink, Import, Restore,
};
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
        run(
            &db,
            &admin.shrink_database(DATABASE, Some(10), &files, quote),
        );
        run(&db, &admin.shrink_database(DATABASE, None, &files, quote));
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
    run(
        &conn,
        &admin.shrink_database("main", None, &[], Quote::Needed),
    );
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
        &admin.shrink_database(DATABASE, None, &[], Quote::Needed),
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

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sql_server_detach_and_attach() {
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
    let db = mssql(DATABASE);
    run(
        &db,
        &[
            "create table t (id int)".into(),
            "insert t values (1), (2)".into(),
        ],
    );
    let paths = master.query(admin.file_paths(), &[DATABASE]).unwrap().rows;
    assert_eq!(paths.len(), 2);
    let primary = paths[0][2].clone().unwrap();

    // Its own session is closed for it, and it comes back for everyone.
    run(&master, &admin.detach(DATABASE, true, false, quote));
    drop(db);
    assert_eq!(
        one(
            &master,
            "select count(*) from sys.databases where name = ?",
            &[DATABASE]
        ),
        "0"
    );
    let name = admin.read_attach_name(
        &master
            .query(&admin.attach_name(&primary), &[])
            .unwrap()
            .rows,
    );
    assert_eq!(name, DATABASE);
    let files = admin.read_attach_files(
        &master
            .query(&admin.attach_files(&primary), &[])
            .unwrap()
            .rows,
    );
    assert_eq!(
        files.iter().map(|f| f.log).collect::<Vec<_>>(),
        [false, true]
    );
    let attach = Attach {
        database: COPY.into(),
        files: files.iter().map(|f| f.physical.clone()).collect(),
        rebuild_log: false,
    };
    run(&master, &admin.attach(&attach, quote));
    assert_eq!(one(&mssql(COPY), "select count(*) from t", &[]), "2");
    assert_eq!(
        one(
            &master,
            "select user_access_desc from sys.databases where name = ?",
            &[COPY]
        ),
        "MULTI_USER"
    );

    // Detached offline, attached without its log.
    run(&master, &admin.take_offline(COPY, true, quote));
    run(&master, &admin.detach(COPY, false, false, quote));
    let attach = Attach {
        database: COPY.into(),
        files: vec![primary.clone()],
        rebuild_log: true,
    };
    run(&master, &admin.attach(&attach, quote));
    assert_eq!(state(&master, COPY), "ONLINE");
    run(
        &master,
        &[
            format!("alter database {COPY} set single_user with rollback immediate"),
            format!("drop database {COPY}"),
        ],
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mysql_and_mariadb_optimize() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (dialect, port) in [(Dialect::MySql, 3306), (Dialect::MariaDb, 3307)] {
        let admin = dialect.admin().expect("MySQL has tasks");
        let driver = if dialect == Dialect::MySql {
            "mysql"
        } else {
            "mariadb"
        };
        let url = |db: &str| format!("jdbc:{driver}://{}:{port}/{db}", host());
        let server = connect(url("wds"), Some("root"));
        run(
            &server,
            &[
                format!("drop database if exists {DATABASE}"),
                format!("create database {DATABASE}"),
            ],
        );
        let db = connect(url(DATABASE), Some("root"));
        run(
            &db,
            &[
                "create table t (id int primary key auto_increment, v varchar(400))".into(),
                "insert into t (v) select repeat('x', 400) from information_schema.columns limit 2000".into(),
                "delete from t where id % 2 = 0".into(),
                "create table `order` (id int) engine = MyISAM".into(),
                "create view v as select id from t".into(),
            ],
        );
        let files = admin::database_files(&db.query(admin.files(), &[]).unwrap().rows);
        assert_eq!(
            files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["order", "t"],
            "{dialect:?}"
        );
        let statements = admin.shrink_database(DATABASE, None, &files, Quote::Needed);
        assert!(admin.stepped());
        for sql in &statements {
            for result in db
                .execute(sql, None)
                .unwrap_or_else(|err| panic!("{sql}: {err}"))
            {
                if let wds_jdbc::StatementResult::Rows(table) = result {
                    assert_eq!(admin.failed(&table.rows), None, "{sql}");
                }
            }
        }
        // A table gone by then is told in the rows, not as an error.
        let gone = format!("OPTIMIZE TABLE {DATABASE}.gone");
        let told = db
            .execute(&gone, None)
            .unwrap()
            .into_iter()
            .find_map(|result| match result {
                wds_jdbc::StatementResult::Rows(table) => admin.failed(&table.rows),
                _ => None,
            });
        assert!(
            told.is_some_and(|told| told.contains("gone")),
            "{dialect:?}"
        );
        run(&server, &[format!("drop database {DATABASE}")]);
    }
}

fn run_job(conn: &Connection, job: Option<admin::Job>) {
    let job = job.expect("a job");
    run(conn, &[job.start, job.wait]);
}

/// Removes the tests' files from the server's directory.
fn remove(conn: &Connection, files: &[&str]) {
    for file in files {
        let _ = conn.execute(
            &format!("begin utl_file.fremove('DATA_PUMP_DIR', '{file}'); end;"),
            None,
        );
    }
}

fn oracle() -> Connection {
    connect(
        format!("jdbc:oracle:thin:@//{}:1521/FREEPDB1", host()),
        Some("system"),
    )
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_export_and_import() {
    let admin = Dialect::Oracle.admin().expect("Oracle has tasks");
    let conn = oracle();
    let copy = "WDS_ADMIN_COPY";
    let _ = conn.execute(&format!("drop user {copy} cascade"), None);
    let directories = conn.query(admin.directories(), &[]).unwrap().rows;
    let directory = directories[0][0].clone().unwrap();
    assert_eq!(directory, "DATA_PUMP_DIR");
    let (file, log) = ("wds_admin_test.dmp", "wds_admin_test.log");

    // HYDRO is only read.
    let export = Export {
        job: "WDS_EXPORT_TEST".into(),
        schema: "HYDRO".into(),
        directory: directory.clone(),
        file: file.into(),
        log: log.into(),
        definitions_only: false,
        consistent: true,
    };
    run_job(&conn, admin.export(&export));
    let size = one(&conn, admin.file_size(), &[&directory, file]);
    assert!(size.parse::<u64>().unwrap() > 100_000, "{size}");
    assert_eq!(
        one(&conn, admin.file_size(), &[&directory, "not_there.dmp"]),
        ""
    );
    let text = one(&conn, admin.file_text(), &[&directory, log]);
    // The test schema's external table has no rows to export.
    let problems = admin.log_problems(&text);
    assert!(
        problems.iter().any(|p| p.starts_with("ORA-31693")),
        "{problems:?}"
    );
    assert_eq!(
        one(&conn, admin.file_schemas(), &[&directory, file]),
        "HYDRO"
    );
    assert_eq!(
        one(&conn, "select count(*) from user_datapump_jobs", &[]),
        "0"
    );

    let import = Import {
        job: "WDS_IMPORT_TEST".into(),
        directory: directory.clone(),
        file: file.into(),
        log: "wds_admin_test_restore.log".into(),
        from: "HYDRO".into(),
        into: copy.into(),
        existing: Existing::Replace,
    };
    run_job(&conn, admin.import(&import));
    let tables = "select count(*) from all_tables where owner = ?";
    assert_eq!(one(&conn, tables, &[copy]), one(&conn, tables, &["HYDRO"]));
    assert_eq!(
        one(&conn, &format!("select count(*) from {copy}.rivers"), &[]),
        one(&conn, "select count(*) from hydro.rivers", &[])
    );
    run(&conn, &[format!("drop user {copy} cascade")]);
    remove(&conn, &[file, log, "wds_admin_test_restore.log"]);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn oracle_export_stops_and_fails_cleanly() {
    let admin = Dialect::Oracle.admin().expect("Oracle has tasks");
    let conn = oracle();
    // Its own: another test may run a job of the same user meanwhile.
    let jobs = "select count(*) from user_datapump_jobs where job_name = ?";
    let export = Export {
        job: "WDS_EXPORT_STOPPED".into(),
        schema: "HYDRO".into(),
        directory: "DATA_PUMP_DIR".into(),
        file: "wds_admin_stopped.dmp".into(),
        log: "wds_admin_stopped.log".into(),
        definitions_only: false,
        consistent: false,
    };
    // Started, watched, then stopped by its name: the job and its file
    // go.
    let job = admin.export(&export).expect("Oracle exports");
    run(&conn, &[job.start]);
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert_eq!(one(&conn, admin.job_state(), &[&export.job]), "EXECUTING");
    run(&conn, &[admin.stop_job(&export.job)]);
    assert_eq!(one(&conn, jobs, &[&export.job]), "0");
    let size = one(&conn, admin.file_size(), &["DATA_PUMP_DIR", &export.file]);
    assert_eq!(size, "");
    // Stopping one that ended is no error.
    run(&conn, &[admin.stop_job(&export.job)]);

    // A directory it cannot use: the reason, and no job left.
    let bad = Export {
        job: "WDS_EXPORT_BAD".into(),
        directory: "NOT_A_DIRECTORY".into(),
        ..export
    };
    let err = conn
        .execute(&admin.export(&bad).expect("Oracle exports").start, None)
        .err()
        .map(|err| err.to_string())
        .unwrap_or_default();
    assert!(err.contains("ORA-"), "{err}");
    assert_eq!(one(&conn, jobs, &[&bad.job]), "0");
    let missing = Import {
        job: "WDS_IMPORT_MISSING".into(),
        directory: "DATA_PUMP_DIR".into(),
        file: "not_there.dmp".into(),
        log: "not_there.log".into(),
        from: "HYDRO".into(),
        into: "WDS_ADMIN_NONE".into(),
        existing: Existing::Skip,
    };
    let err = conn
        .execute(&admin.import(&missing).expect("Oracle imports").start, None)
        .err()
        .map(|err| err.to_string())
        .unwrap_or_default();
    assert!(err.contains("ORA-31640"), "{err}");
    assert_eq!(one(&conn, jobs, &[&missing.job]), "0");
    remove(&conn, &["wds_admin_stopped.log", "not_there.log"]);
}
