//! Walks the Oracle object tree of the test VM, scripts every object of the
//! HYDRO sample and re-creates some of them in a schema of their own. Needs
//! the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test oracle -- --ignored --nocapture

mod common;

use std::env;

use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
use wds_catalog::{Child, Dialect, Expand, Folder, Node, Quote, Row};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, StatementResult, drivers, jvm};

const ORACLE: Dialect = Dialect::Oracle;
const DB: &str = "freepdb1";
const HYDRO: &str = "HYDRO";
/// Where scripted objects are made again.
const COPY: &str = "WDS_SCRIPTED";

/// The tests change the sample, so they take turns.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn connect() -> Connection {
    connect_as("system")
}

fn connect_as(user: &str) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: format!("jdbc:oracle:thin:@//{host}:1521/{DB}"),
        user: Some(user.into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn children(conn: &Connection, node: &Node) -> Vec<Child> {
    match ORACLE.expand(node) {
        Expand::Fixed(children) => children,
        Expand::Query(query) => {
            let params: Vec<&str> = query.params.iter().map(String::as_str).collect();
            let table = conn
                .query(query.sql, &params)
                .unwrap_or_else(|err| panic!("{node:?}: {err}\n{}", query.sql));
            query.children.list(node, &table.rows)
        }
    }
}

fn labels(children: &[Child]) -> Vec<String> {
    children.iter().map(|c| ORACLE.label(&c.node)).collect()
}

/// Expands `node` and everything below it, checking that nodes counted as
/// empty list nothing.
fn walk(conn: &Connection, node: &Node, depth: usize, out: &mut Vec<String>) {
    for child in children(conn, node) {
        out.push(format!(
            "{}{}",
            "  ".repeat(depth),
            ORACLE.label(&child.node)
        ));
        if child.empty {
            assert!(
                child.node.is_leaf() || children(conn, &child.node).is_empty(),
                "{:?} is counted empty",
                child.node
            );
        } else {
            walk(conn, &child.node, depth + 1, out);
        }
    }
}

fn rows(conn: &Connection, sql: &str, params: &[&str]) -> Vec<Row> {
    conn.query(sql, params)
        .unwrap_or_else(|err| panic!("{sql}\n{err}"))
        .rows
}

fn run(conn: &Connection, statements: &[String]) {
    for sql in statements {
        if let Err(err) = conn.execute(sql, None) {
            panic!("{sql}\n{err}");
        }
    }
}

fn folder(f: Folder) -> Node {
    Node::Folder {
        db: DB.into(),
        schema: HYDRO.into(),
        folder: f,
    }
}

fn options(qualify: bool) -> ScriptOptions {
    ScriptOptions {
        quote: Quote::Needed,
        qualify,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    }
}

fn read_all(conn: &Connection, reads: &[(&'static str, Vec<String>)]) -> Vec<Vec<Row>> {
    reads
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(conn, sql, &params)
        })
        .collect()
}

fn script(conn: &Connection, object: &Scripted, verb: Verb, o: &ScriptOptions) -> Vec<String> {
    let scripts = ORACLE.scripts();
    let rows = read_all(conn, &scripts.reads(object, verb, o));
    scripts
        .script(object, verb, &rows, o)
        .unwrap_or_else(|err| panic!("{object:?} {verb:?}: {err}"))
}

fn object(f: Folder, name: &str, table: &str) -> Scripted {
    Scripted {
        folder: Some(f),
        schema: HYDRO.into(),
        name: name.into(),
        table: table.into(),
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_server() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let top = children(&conn, &Node::Server);
    assert_eq!(
        labels(&top),
        ["Schemas", "Storage", "Management", "Security"]
    );
    assert_eq!(top[0].node, ORACLE.schemas_node(DB));
    let schemas = children(&conn, &top[0].node);
    println!("schemas: {:?}", labels(&schemas));
    assert_eq!(
        labels(&schemas)[..4],
        ["System Schemas", HYDRO, "HYDRO_ANALYST", "PDBADMIN"]
    );
    assert!(!schemas[1].empty, "schemas hold their objects");
    let system = labels(&children(&conn, &schemas[0].node));
    assert!(system.contains(&"SYSTEM".to_owned()) && !system.contains(&HYDRO.to_owned()));
    let tablespaces = labels(&children(&conn, &Node::Tablespaces));
    assert!(tablespaces.contains(&"USERS".to_owned()), "{tablespaces:?}");
    let sessions = labels(&children(&conn, &Node::ProcessInfo));
    assert!(
        sessions.iter().any(|s| s.ends_with(" - SYSTEM")),
        "{sessions:?}"
    );
    let security = children(&conn, &Node::Security);
    let mut out = Vec::new();
    walk(&conn, &security[0].node, 0, &mut out);
    let roles = out.join("\n");
    assert!(roles.contains("DBA\n  Role Members\n"), "{roles}");
    assert_eq!(labels(&security), ["Roles", "Users", "Profiles"]);
    let profiles = labels(&children(&conn, &security[2].node));
    assert!(profiles.contains(&"DEFAULT".to_owned()), "{profiles:?}");
    let storage = children(&conn, &Node::Storage);
    assert_eq!(
        labels(&storage),
        ["Tablespaces", "Datafiles", "Directories", "Redo Log Groups"]
    );
    for folder in &storage[1..] {
        let listed = labels(&children(&conn, &folder.node));
        println!("{}: {listed:?}", ORACLE.label(&folder.node));
        assert!(!listed.is_empty(), "{:?}", folder.node);
    }
    let management = children(&conn, &Node::Management);
    assert_eq!(labels(&management), ["Jobs", "Current Activity"]);
    let jobs = labels(&children(&conn, &management[0].node));
    assert!(jobs.contains(&"HYDRO.NIGHTLY_JOB".to_owned()), "{jobs:?}");
    let activity = children(&conn, &Node::CurrentActivity);
    assert_eq!(labels(&activity), ["Process Info", "Locks"]);
    // A lock of this session's, to be listed.
    conn.begin().unwrap();
    run(&conn, &["LOCK TABLE HYDRO.RIVERS IN SHARE MODE".into()]);
    let locks = labels(&children(&conn, &activity[1].node));
    conn.rollback().unwrap();
    assert!(
        locks.iter().any(|l| l.ends_with("HYDRO.RIVERS (Share)")),
        "{locks:?}"
    );
    let users = labels(&children(&conn, &security[1].node));
    assert!(users.contains(&HYDRO.to_owned()));
}

/// Every folder of HYDRO lists something, and everything below the tables,
/// views, indexes and constraints expands.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_sample_schema() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let schema = Node::Schema {
        db: DB.into(),
        schema: HYDRO.into(),
    };
    let folders = children(&conn, &schema);
    assert_eq!(folders.len(), ORACLE.catalog().folders().len());
    for f in &folders {
        let objects = labels(&children(&conn, &f.node));
        println!("{}: {objects:?}", ORACLE.label(&f.node));
        // Another schema's domains and links show only to it.
        let Node::Folder { folder: f_kind, .. } = f.node else {
            unreachable!()
        };
        if !matches!(f_kind, Folder::Domains | Folder::DatabaseLinks) {
            assert!(!objects.is_empty() && !f.empty, "{:?} is empty", f.node);
        }
    }
    let tables = labels(&children(&conn, &folder(Folder::Tables)));
    assert_eq!(tables[0], "System Tables");
    for internal in ["AQ$", "MLOG$", "VECTOR$", "DM$", "ORA$", "SYS_IOT", "BIN$"] {
        assert!(
            tables.iter().all(|t| !t.starts_with(internal)),
            "{internal} tables: {tables:?}"
        );
    }
    assert!(
        !tables.contains(&"MAINTENANCE_CREW".to_owned()),
        "nested tables"
    );
    let system = labels(&children(&conn, &folder(Folder::SystemTables)));
    println!("System Tables: {system:?}");
    assert!(
        !system.contains(&"MAINTENANCE_CREW".to_owned()),
        "nested tables"
    );
    for expected in ["ALERT_QT", "DM$P5FLOW_MODEL", "MLOG$_MEASUREMENTS"] {
        assert!(system.contains(&expected.to_owned()), "{expected}");
    }
    let views = labels(&children(&conn, &folder(Folder::Views)));
    assert!(
        views
            .iter()
            .all(|v| !v.starts_with("DM$") && !v.starts_with("AQ$"))
    );
    let indexes = labels(&children(&conn, &folder(Folder::Indexes)));
    assert!(
        indexes
            .iter()
            .all(|i| !i.contains("[DM$") && !i.contains("[VECTOR$"))
    );
    let own = connect_as("hydro");
    for f in [Folder::Domains, Folder::DatabaseLinks] {
        let objects = labels(&children(&own, &folder(f)));
        println!("{f:?} to HYDRO: {objects:?}");
        assert!(!objects.is_empty(), "{f:?}");
    }
    let mut out = Vec::new();
    for f in [
        Folder::Tables,
        Folder::Views,
        Folder::MaterializedViews,
        Folder::Indexes,
        Folder::Constraints,
    ] {
        walk(&conn, &folder(f), 0, &mut out);
    }
    let text = out.join("\n");
    assert!(text.contains("NAME (VARCHAR2(60))"), "typed columns");
    assert!(text.contains("WARNING_LEVEL_CM (NUMBER(7,1))"), "{text}");
    assert!(
        text.contains("STATIONS_PK [STATIONS]"),
        "keys with their table"
    );
    assert!(
        text.contains("\n    RIVERS\n"),
        "foreign keys in dependencies"
    );
    assert!(
        !text.contains("HYDRO."),
        "the schema's own objects go unqualified"
    );
}

/// Every scripted verb of every HYDRO object scripts.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_every_object() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let scripts = ORACLE.scripts();
    let mut scripted = 0;
    let system = [Folder::SystemTables, Folder::SystemViews];
    for &f in ORACLE.catalog().folders().iter().chain(&system) {
        for child in children(&conn, &folder(f)) {
            let Node::Object {
                schema,
                name,
                table,
                ..
            } = &child.node
            else {
                continue;
            };
            let object = Scripted {
                folder: Some(f),
                schema: schema.clone(),
                name: name.clone(),
                table: table.clone(),
            };
            for &verb in scripts.scripted(Some(f)) {
                for o in [options(true), options(false)] {
                    let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
                    let statements = match scripts.script(&object, verb, &rows, &o) {
                        Err(err) if err.contains("domain") => continue,
                        done => done.unwrap_or_else(|err| panic!("{object:?} {verb:?}: {err}")),
                    };
                    common::says_what_it_does(verb, &statements);
                    if !matches!(verb, Verb::Grant | Verb::Revoke) {
                        assert!(!statements.is_empty(), "{object:?} {verb:?}");
                    }
                    if matches!(verb, Verb::Create | Verb::CreateOrReplace) {
                        let created = &statements[0];
                        let verb = if f == Folder::Constraints {
                            "ALTER TABLE"
                        } else {
                            "CREATE"
                        };
                        assert!(created.starts_with(verb), "{created}");
                        assert!(!created.contains(" EDITIONABLE "), "{created}");
                        let header = created.lines().next().unwrap_or_default();
                        if o.qualify {
                            assert!(header.contains("HYDRO."), "{created}");
                        }
                    }
                    scripted += 1;
                }
            }
        }
    }
    println!("{scripted} scripts");
    let stations = object(Folder::Tables, "STATIONS", "");
    let full = script(&conn, &stations, Verb::CreateFull, &options(true));
    println!("{}", full.join("\n/\n"));
    assert!(full[0].contains("TABLESPACE"), "with its storage");
    assert!(
        full.iter()
            .any(|s| s.starts_with("CREATE INDEX HYDRO.STATIONS_RIVER_IX"))
    );
    assert!(full.iter().any(|s| s.starts_with("COMMENT ON")));
    let grants = script(&conn, &stations, Verb::Grant, &options(true));
    println!("{grants:?}");
    assert!(grants.contains(&"GRANT SELECT ON HYDRO.STATIONS TO HYDRO_READER".to_owned()));
    let revokes = script(&conn, &stations, Verb::Revoke, &options(true));
    assert!(revokes.contains(&"REVOKE SELECT ON HYDRO.STATIONS FROM HYDRO_READER".to_owned()));
    assert_eq!(
        script(&conn, &stations, Verb::Delete, &options(true)),
        ["DELETE FROM HYDRO.STATIONS\nWHERE STATION_ID = <STATION_ID>"]
    );
    let insert = &script(&conn, &stations, Verb::Insert, &options(false))[0];
    assert!(
        insert.starts_with("INSERT INTO STATIONS(STATION_ID, CODE, "),
        "{insert}"
    );
    assert!(
        !insert.contains("CODE_HASH"),
        "virtual columns are left out"
    );
    let session = Scripted {
        folder: Some(Folder::Processes),
        schema: String::new(),
        name: "12,345".into(),
        table: String::new(),
    };
    assert_eq!(
        script(&conn, &session, Verb::Drop, &options(true)),
        ["ALTER SYSTEM KILL SESSION '12,345' IMMEDIATE"]
    );
}

/// CREATE scripts of HYDRO objects, unqualified, run in another schema
/// make the same objects; their DROP scripts drop them.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn recreates_scripted_objects() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let _ = conn.execute(&format!("DROP USER {COPY} CASCADE"), None);
    run(
        &conn,
        &[
            format!(
                "CREATE USER {COPY} NO AUTHENTICATION QUOTA UNLIMITED ON USERS \
             QUOTA UNLIMITED ON HYDRO_DATA"
            ),
            format!("ALTER SESSION SET CURRENT_SCHEMA = {COPY}"),
        ],
    );
    let o = options(false);
    let made = [
        (Folder::Sequences, "ALERT_NUMBER_SEQ"),
        (Folder::Domains, "STATION_CODE"),
        (Folder::Domains, "STATION_STATUS"),
        (Folder::Datatypes, "GEO_POINT"),
        (Folder::Datatypes, "COUNTRY_LIST"),
        (Folder::Tables, "RIVERS"),
        (Folder::Tables, "STATIONS"),
        (Folder::Views, "ACTIVE_STATIONS"),
        (Folder::Functions, "CM_TO_M"),
        (Folder::Procedures, "ACKNOWLEDGE_ALERTS"),
        (Folder::Packages, "HYDRO_PKG"),
    ];
    for (f, name) in made {
        let verb = if f == Folder::Tables {
            Verb::CreateFull
        } else {
            Verb::Create
        };
        let statements = script(&conn, &object(f, name, ""), verb, &o);
        // Grants, triggers and indexes of types the copy lacks are not the point.
        let created: Vec<String> = statements
            .into_iter()
            .filter(|s| !s.starts_with("GRANT") && !s.contains("TRIGGER"))
            .filter(|s| !s.contains("INDEXTYPE IS"))
            .collect();
        run(&conn, &created);
    }
    let copied = rows(
        &conn,
        "select object_type || ' ' || object_name from dba_objects where owner = ? \
         and object_name not like 'SYS%' order by 1",
        &[COPY],
    );
    let copied: Vec<String> = copied.into_iter().map(|r| r[0].clone().unwrap()).collect();
    println!("{copied:?}");
    for (f, name) in made {
        assert!(
            copied.iter().any(|c| c.ends_with(&format!(" {name}"))),
            "{f:?} {name} in {copied:?}"
        );
    }
    let invalid = rows(
        &conn,
        "select object_name from dba_objects where owner = ? and status <> 'VALID' \
         and object_type in ('FUNCTION', 'VIEW', 'TYPE', 'TYPE BODY')",
        &[COPY],
    );
    // ACKNOWLEDGE_ALERTS uses ALERTS, which is not copied.
    assert!(invalid.is_empty(), "invalid: {invalid:?}");
    for (f, name) in made.iter().rev() {
        let mut dropped = object(*f, name, "");
        dropped.schema = COPY.into();
        run(&conn, &script(&conn, &dropped, Verb::Drop, &options(true)));
    }
    let left = rows(
        &conn,
        "select object_name from dba_objects where owner = ? and object_name not like 'SYS%'",
        &[COPY],
    );
    assert!(left.is_empty(), "left: {left:?}");
    run(&conn, &[format!("DROP USER {COPY} CASCADE")]);
}

/// EXECUTE and EXECUTE BIND of HYDRO's functions and procedures run once
/// their values are filled in.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn executes_routines() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // Their owner runs them: SYSTEM's privileges are not theirs to inherit.
    let conn = connect_as("hydro");
    let o = options(true);
    let filled = |sql: &str| {
        sql.replace("<CM>", "250")
            .replace("<P_CODE>", "'DA001'")
            .replace("<P_FROM>", "TIMESTAMP '2020-01-01 00:00:00'")
            .replace("<P_TO>", "TIMESTAMP '2030-01-01 00:00:00'")
    };
    let cm_to_m = object(Folder::Functions, "CM_TO_M", "");
    let execute = script(&conn, &cm_to_m, Verb::Execute, &o);
    assert_eq!(execute, ["SELECT HYDRO.CM_TO_M(<CM>)\nFROM DUAL"]);
    let bound = script(&conn, &cm_to_m, Verb::ExecuteBind, &o);
    assert_eq!(
        bound,
        [
            "WITH ARGS AS (\n    SELECT <CM> CM FROM DUAL\n)\nSELECT HYDRO.CM_TO_M(ARGS.CM)\nFROM ARGS"
        ]
    );
    for sql in [&execute[0], &bound[0]] {
        let value = rows(&conn, &filled(sql), &[]);
        assert_eq!(value.len(), 1, "{sql}");
    }
    let stats = object(Folder::Functions, "STATION_STATS", "");
    for verb in [Verb::Execute, Verb::ExecuteBind] {
        let sql = &script(&conn, &stats, verb, &o)[0];
        assert!(sql.contains("TABLE(HYDRO.STATION_STATS("), "{sql}");
        rows(&conn, &filled(sql), &[]);
    }
    let acknowledge = object(Folder::Procedures, "ACKNOWLEDGE_ALERTS", "");
    let call = script(&conn, &acknowledge, Verb::Execute, &o);
    assert_eq!(call, ["CALL HYDRO.ACKNOWLEDGE_ALERTS(<P_CODE>)"]);
    let block = script(&conn, &acknowledge, Verb::ExecuteBind, &o);
    assert_eq!(
        block,
        [
            "DECLARE\n    P_CODE VARCHAR2(32767) := <P_CODE>;\nBEGIN\n    \
          HYDRO.ACKNOWLEDGE_ALERTS(P_CODE);\nEND;"
        ]
    );
    conn.begin().unwrap();
    for sql in [&call[0], &block[0]] {
        run(&conn, &[filled(sql).replace("'DA001'", "'XX999'")]);
    }
    conn.rollback().unwrap();
}

/// A batch of SQL and PL/SQL runs statement by statement.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn runs_batches_statement_by_statement() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let batch = "select 1 from dual;\n-- a block\nbegin\n  null;\nend;";
    let statements = ORACLE.statements(batch);
    assert_eq!(statements.len(), 2);
    for sql in &statements {
        let results = conn
            .execute(sql, None)
            .unwrap_or_else(|err| panic!("{sql}\n{err}"));
        assert!(!results.is_empty() || sql.contains("begin"));
        if sql.starts_with("select") {
            assert!(matches!(results[0], StatementResult::Rows(_)));
        }
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn completion_lists() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let queries = ORACLE.completion();
    let keywords = rows(&conn, queries.keywords, &[]);
    assert!(
        keywords
            .iter()
            .any(|row| row[0].as_deref() == Some("SELECT"))
    );
    let schemas = rows(&conn, queries.schemas, &[]);
    assert!(schemas.iter().any(|row| row[0].as_deref() == Some(HYDRO)));
    let objects = rows(&conn, queries.objects, &[HYDRO]);
    let names: Vec<String> = objects
        .iter()
        .map(|row| format!("{} {}", row[0].clone().unwrap(), row[1].clone().unwrap()))
        .collect();
    for expected in ["STATIONS table", "HYDRO_PKG package", "CM_TO_M function"] {
        assert!(names.contains(&expected.to_owned()), "{expected}");
    }
    let columns = rows(&conn, queries.columns, &[HYDRO, "STATIONS"]);
    assert_eq!(columns[2][0].as_deref(), Some("NAME"));
}

/// Data Compare reads a table's columns: its key, what is generated, what
/// is read as hexadecimal.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn data_compare_reads_columns() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let tables = rows(&conn, ORACLE.data_tables(), &[]);
    assert!(
        tables
            .iter()
            .any(|r| r[0].as_deref() == Some(HYDRO) && r[1].as_deref() == Some("STATIONS"))
    );
    let columns = wds_catalog::data_compare::table_columns(&rows(
        &conn,
        ORACLE.data_columns(),
        &[HYDRO, "STATIONS"],
    ));
    let column = |name: &str| columns.iter().find(|c| c.name == name).unwrap();
    assert_eq!(column("STATION_ID").key, Some(1));
    assert!(!column("STATION_ID").generated, "BY DEFAULT takes values");
    assert!(column("CODE_HASH").generated && column("CODE_HASH").hex);
    let select = wds_catalog::data_compare::select(
        ORACLE,
        HYDRO,
        "STATIONS",
        &columns,
        &["STATION_ID".into(), "CODE_HASH".into()],
        &["STATION_ID".into()],
        "",
        Quote::Needed,
    )
    .unwrap();
    println!("{select}");
    assert_eq!(rows(&conn, &select, &[]).len(), 16);
}

/// What a block prints with DBMS_OUTPUT is read after it, once.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn reads_server_output() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let output = ORACLE.server_output().expect("Oracle has DBMS_OUTPUT");
    run(
        &conn,
        &[
            output.enable.to_owned(),
            "begin dbms_output.put_line('one'); dbms_output.put_line('two'); end;".to_owned(),
        ],
    );
    let read = || rows(&conn, output.read, &[])[0][0].clone();
    assert_eq!(read().as_deref(), Some("one\ntwo"));
    assert_eq!(read(), None);
}

/// Procedures and functions list their parameters, packages their members
/// and theirs.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn routines_list_their_parameters() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let routine = |f, name: &str| Node::Object {
        db: DB.into(),
        schema: HYDRO.into(),
        folder: f,
        name: name.into(),
        table: String::new(),
    };
    let functions = children(&conn, &folder(Folder::Functions));
    assert!(functions.iter().all(|f| !f.empty), "routines expand");
    assert_eq!(
        labels(&children(&conn, &routine(Folder::Functions, "CM_TO_M"))),
        ["RETURN (VARCHAR2)", "CM (NUMBER)"]
    );
    assert_eq!(
        labels(&children(
            &conn,
            &routine(Folder::Procedures, "ACKNOWLEDGE_ALERTS")
        )),
        ["P_CODE (VARCHAR2)"]
    );
    assert_eq!(
        labels(&children(
            &conn,
            &routine(Folder::Functions, "GEO_DISTANCE_KM")
        ))[1],
        "A (GEO_POINT)"
    );
    let members = children(&conn, &routine(Folder::Packages, "HYDRO_PKG"));
    assert_eq!(
        labels(&members),
        [
            "ADD_READING",
            "CLASSIFY",
            "FLOW_FROM_LEVEL",
            "PUBLISH_ALERTS",
            "STAGE_FORECAST"
        ]
    );
    assert!(matches!(
        members[1].node,
        Node::Member { function: true, .. }
    ));
    assert!(matches!(
        members[0].node,
        Node::Member {
            function: false,
            ..
        }
    ));
    assert_eq!(
        labels(&children(&conn, &members[1].node)),
        [
            "RETURN (VARCHAR2)",
            "P_LEVEL (NUMBER)",
            "P_WARNING (NUMBER)",
            "P_ALARM (NUMBER)"
        ]
    );
}

/// Partitioned tables list their partitions; the server's directories,
/// profiles and jobs script.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn lists_partitions_and_scripts_server_objects() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let partitions = Node::TablePart {
        db: DB.into(),
        schema: HYDRO.into(),
        table: "MEASUREMENTS".into(),
        part: wds_catalog::TablePart::Partitions,
    };
    let listed = labels(&children(&conn, &partitions));
    println!("{listed:?}");
    assert!(!listed.is_empty());
    let o = options(true);
    let server = |folder, schema: &str, name: &str| Scripted {
        folder: Some(folder),
        schema: schema.into(),
        name: name.into(),
        table: String::new(),
    };
    let directory = server(Folder::Directories, "", "DATA_PUMP_DIR");
    let created = script(&conn, &directory, Verb::Create, &o);
    assert!(
        created[0].starts_with("CREATE DIRECTORY DATA_PUMP_DIR AS '"),
        "{created:?}"
    );
    assert_eq!(
        script(&conn, &directory, Verb::Drop, &o),
        ["DROP DIRECTORY DATA_PUMP_DIR"]
    );
    let profile = script(
        &conn,
        &server(Folder::Profiles, "", "DEFAULT"),
        Verb::Create,
        &o,
    );
    assert!(profile[0].contains("PROFILE"), "{profile:?}");
    let job = server(Folder::Jobs, HYDRO, "NIGHTLY_JOB");
    let created = script(&conn, &job, Verb::Create, &o);
    println!("{}", created[0]);
    assert!(
        created[0]
            .to_uppercase()
            .contains("DBMS_SCHEDULER.CREATE_JOB")
    );
    assert_eq!(
        script(&conn, &job, Verb::Drop, &o),
        ["BEGIN\n    DBMS_SCHEDULER.DROP_JOB('HYDRO.NIGHTLY_JOB');\nEND;"]
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn creates_alters_and_drops_users_and_roles() {
    use wds_catalog::accounts::{AccountDef, ObjectGrant};
    use wds_catalog::table::Privilege;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let accounts = ORACLE.accounts().expect("Oracle has accounts");
    for (name, role) in [("WDS_ACCOUNT_2026", false), ("WDS_ROLE_2026", true)] {
        let kind = if role { "role" } else { "user" };
        let _ = conn.execute(&format!("drop {kind} {name}"), None);
    }
    let lists = read_all(&conn, &accounts.lists());
    assert!(
        lists[2]
            .iter()
            .any(|r| r[0].as_deref() == Some("CREATE SESSION"))
    );
    assert!(
        lists[4]
            .iter()
            .any(|r| r[0].as_deref() == Some("HYDRO_DATA"))
    );

    let role = AccountDef {
        name: "WDS_ROLE_2026".into(),
        role: true,
        system: [("CREATE VIEW".to_owned(), false)].into(),
        ..Default::default()
    };
    run(&conn, &accounts.create(&role, Quote::Needed));
    let user = AccountDef {
        name: "WDS_ACCOUNT_2026".into(),
        password: "Wds_Test_2026".into(),
        settings: [("default_tablespace".to_owned(), "HYDRO_DATA".to_owned())].into(),
        roles: vec!["WDS_ROLE_2026".into(), "CONNECT".into()],
        default_roles: vec!["CONNECT".into()],
        system: [("CREATE SESSION".to_owned(), false)].into(),
        quotas: [("HYDRO_DATA".to_owned(), "10M".to_owned())].into(),
        ..Default::default()
    };
    run(&conn, &accounts.create(&user, Quote::Needed));

    let read = |name: &str, role: bool| {
        accounts.account_def(name, role, &read_all(&conn, &accounts.reads(name)))
    };
    let made = read("WDS_ACCOUNT_2026", false);
    assert_eq!(made.settings["default_tablespace"], "HYDRO_DATA");
    let mut roles = made.roles.clone();
    roles.sort();
    assert_eq!(roles, ["CONNECT", "WDS_ROLE_2026"]);
    assert_eq!(
        made.default_roles,
        ["CONNECT"],
        "the role left out is not in effect"
    );
    assert_eq!(made.system, [("CREATE SESSION".to_owned(), false)].into());
    assert_eq!(
        made.quotas,
        [("HYDRO_DATA".to_owned(), "10M".to_owned())].into()
    );
    assert_eq!(read("WDS_ROLE_2026", true).system, role.system);

    let mut changed = made.clone();
    changed.settings.insert("locked".into(), "1".into());
    changed
        .quotas
        .insert("HYDRO_DATA".into(), "UNLIMITED".into());
    changed.system.insert("CREATE SESSION".into(), true);
    changed.default_roles = changed.roles.clone();
    run(&conn, &accounts.alter(&made, &changed, Quote::Needed));
    let altered = read("WDS_ACCOUNT_2026", false);
    assert_eq!(
        altered.settings.get("locked").map(String::as_str),
        Some("1")
    );
    assert_eq!(altered.quotas["HYDRO_DATA"], "UNLIMITED");
    assert!(altered.system["CREATE SESSION"]);
    assert_eq!(altered.default_roles.len(), 2);
    assert!(accounts.alter(&altered, &altered, Quote::Needed).is_empty());

    let grants = |rows: Vec<Vec<wds_catalog::Row>>| accounts.object_grants(&rows);
    let before = grants(read_all(
        &conn,
        &accounts.object_reads("WDS_ACCOUNT_2026", HYDRO, Folder::Tables),
    ));
    assert!(before.iter().any(|g| g.object == "STATIONS"));
    assert!(
        before.iter().all(|g| !g.object.starts_with("AQ$")),
        "internal tables are left out"
    );
    let after: Vec<ObjectGrant> = before
        .iter()
        .map(|g| ObjectGrant {
            object: g.object.clone(),
            privileges: if g.object == "STATIONS" {
                [(Privilege::Select, true)].into()
            } else {
                g.privileges.clone()
            },
        })
        .collect();
    run(
        &conn,
        &accounts.alter_objects(
            "WDS_ACCOUNT_2026",
            HYDRO,
            Folder::Tables,
            &before,
            &after,
            Quote::Needed,
        ),
    );
    let granted = grants(read_all(
        &conn,
        &accounts.object_reads("WDS_ACCOUNT_2026", HYDRO, Folder::Tables),
    ));
    let stations = granted.iter().find(|g| g.object == "STATIONS").unwrap();
    assert_eq!(stations.privileges, [(Privilege::Select, true)].into());

    for (name, role) in [("WDS_ACCOUNT_2026", false), ("WDS_ROLE_2026", true)] {
        run(&conn, &[accounts.drop(name, role)]);
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn alters_views_and_triggers() {
    use wds_catalog::forms::{TriggerDef, ViewDef};
    use wds_catalog::table::{Grant, Privilege};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    for sql in [
        "drop view hydro.wds_form_view",
        "drop view hydro.wds_form_view2",
        "drop table hydro.wds_form_t purge",
    ] {
        let _ = conn.execute(sql, None);
    }
    run(
        &conn,
        &[
            "create view hydro.wds_form_view as select code, name from hydro.stations".into(),
            "create table hydro.wds_form_t (x number)".into(),
            "create trigger hydro.wds_form_trg before insert on hydro.wds_form_t for each row when (new.x < 0)
begin
  :new.x := 0;
end;"
                .into(),
        ],
    );

    let old = forms
        .view_def(
            HYDRO,
            "WDS_FORM_VIEW",
            &read_all(&conn, &forms.view_reads(HYDRO, "WDS_FORM_VIEW")),
            Quote::Needed,
        )
        .unwrap();
    assert!(
        old.source
            .starts_with("CREATE OR REPLACE VIEW HYDRO.WDS_FORM_VIEW AS\nselect code"),
        "{}",
        old.source
    );
    let new = ViewDef {
        name: "WDS_FORM_VIEW2".into(),
        comment: "Stations by code".into(),
        grants: vec![Grant {
            grantee: "HYDRO_ANALYST".into(),
            privileges: [(Privilege::Select, false)].into(),
        }],
        ..old.clone()
    };
    run(&conn, &forms.alter_view(&old, &new, Quote::Needed));
    let view = |name: &str| {
        rows(
            &conn,
            "select count(*) from all_views where owner = 'HYDRO' and view_name = ?",
            &[name],
        )[0][0]
            .clone()
    };
    assert_eq!(view("WDS_FORM_VIEW").as_deref(), Some("0"));
    assert_eq!(view("WDS_FORM_VIEW2").as_deref(), Some("1"));
    let again = forms
        .view_def(
            HYDRO,
            "WDS_FORM_VIEW2",
            &read_all(&conn, &forms.view_reads(HYDRO, "WDS_FORM_VIEW2")),
            Quote::Needed,
        )
        .unwrap();
    assert_eq!(again.comment, "Stations by code");
    assert_eq!(again.grants, new.grants);

    let reads = forms.trigger_reads(
        wds_catalog::Kind::Trigger,
        HYDRO,
        "WDS_FORM_T",
        "WDS_FORM_TRG",
    );
    let old = forms
        .trigger_def(
            wds_catalog::Kind::Trigger,
            HYDRO,
            "WDS_FORM_T",
            "WDS_FORM_TRG",
            &read_all(&conn, &reads),
            Quote::Needed,
        )
        .unwrap();
    assert!(old.body.contains("WHEN (new.x < 0)"), "{}", old.body);
    let new = TriggerDef {
        name: "WDS_FORM_TRG2".into(),
        body: old.body.replace(":new.x := 0", ":new.x := 7"),
        ..old.clone()
    };
    run(
        &conn,
        &forms.alter_trigger(wds_catalog::Kind::Trigger, &old, &new, Quote::Needed),
    );
    run(&conn, &["insert into hydro.wds_form_t values (-1)".into()]);
    assert_eq!(
        rows(&conn, "select x from hydro.wds_form_t", &[])[0][0].as_deref(),
        Some("7")
    );
    for sql in [
        "drop view hydro.wds_form_view2",
        "drop table hydro.wds_form_t purge",
    ] {
        conn.execute(sql, None).unwrap();
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn reads_makes_and_renames_indexes() {
    use wds_catalog::index::{IndexColumn, IndexDef};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let def = |table: &str, name: &str| {
        forms
            .index_def(
                HYDRO,
                table,
                name,
                &read_all(&conn, &forms.index_reads(HYDRO, table, name)),
            )
            .unwrap()
    };
    let time = def("ALERTS", "ALERTS_STATION_TIME_IX");
    assert_eq!(
        time.columns,
        [
            IndexColumn {
                name: "STATION_ID".into(),
                expression: false,
                descending: false
            },
            IndexColumn {
                name: "RAISED_AT".into(),
                expression: false,
                descending: true
            },
        ]
    );
    let lower = def("STATIONS", "STATIONS_NAME_LOWER_IX");
    assert!(lower.columns[0].expression, "{lower:?}");
    assert_eq!(def("ALERTS", "ALERTS_LEVEL_BIX").method, "BITMAP");
    assert!(def("STATIONS", "STATIONS_CODE_UQ").unique);

    let _ = conn.execute("drop table hydro.wds_form_ix purge", None);
    run(
        &conn,
        &["create table hydro.wds_form_ix (a number, b varchar2(10))".into()],
    );
    let new = IndexDef {
        schema: HYDRO.into(),
        table: "WDS_FORM_IX".into(),
        name: "WDS_FORM_IX_AB".into(),
        unique: true,
        columns: vec![
            IndexColumn {
                name: "A".into(),
                expression: false,
                descending: true,
            },
            IndexColumn {
                name: "LOWER(B)".into(),
                expression: true,
                descending: false,
            },
        ],
        ..IndexDef::default()
    };
    run(&conn, &forms.create_index(&new, Quote::Needed));
    let made = def("WDS_FORM_IX", "WDS_FORM_IX_AB");
    assert!(
        made.unique && made.columns[0].descending && made.columns[1].expression,
        "{made:?}"
    );
    let renamed = IndexDef {
        name: "WDS_FORM_IX_BA".into(),
        ..made.clone()
    };
    run(
        &conn,
        &forms.alter_index(&made, &renamed, "HYDRO_DATA", Quote::Needed),
    );
    assert_eq!(def("WDS_FORM_IX", "WDS_FORM_IX_BA").columns, made.columns);
    conn.execute("drop table hydro.wds_form_ix purge", None)
        .unwrap();
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn reads_makes_and_alters_tables() {
    use wds_catalog::table::{ColumnDef, ConstraintDef, ConstraintKind, TableDef};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let def = |name: &str| -> TableDef {
        forms.table_def(
            HYDRO,
            name,
            &read_all(&conn, &forms.table_reads(HYDRO, name)),
        )
    };
    // Every table of the sample reads.
    for child in children(&conn, &folder(Folder::Tables)) {
        if let Node::Object { name, .. } = &child.node {
            let read = def(name);
            assert!(!read.columns.is_empty(), "{name}");
        }
    }

    for sql in [
        "drop table hydro.wds_form_tab2 purge",
        "drop table hydro.wds_form_tab purge",
    ] {
        let _ = conn.execute(sql, None);
    }
    run(
        &conn,
        &["create table hydro.wds_form_tab (
  id number generated by default as identity constraint wds_form_tab_pk primary key,
  code varchar2(5 char) not null constraint wds_form_tab_uq unique,
  level_cm number(7,1) default 0,
  station_id number references hydro.stations (station_id) on delete cascade,
  label varchar2(40) generated always as (code || '!') virtual,
  constraint wds_form_tab_ck check (level_cm >= 0)
)"
        .into()],
    );
    let old = def("WDS_FORM_TAB");
    let copy = TableDef {
        name: "WDS_FORM_TAB2".into(),
        constraints: old
            .constraints
            .iter()
            .map(|c| ConstraintDef {
                name: format!("{}2", c.name),
                ..c.clone()
            })
            .collect(),
        ..old.clone()
    };
    run(&conn, &forms.create_table(&copy, Quote::Needed));
    let again = def("WDS_FORM_TAB2");
    let shape = |t: &TableDef| {
        t.columns
            .iter()
            .map(|c| {
                (
                    c.name.clone(),
                    c.data_type.clone(),
                    c.length.clone(),
                    c.precision.clone(),
                    c.scale.clone(),
                    c.nullable,
                    c.default.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&again), shape(&old));
    assert_eq!(
        again.constraints.len(),
        old.constraints.len(),
        "{:?}",
        again.constraints
    );

    let mut new = old.clone();
    let code = new.columns.iter_mut().find(|c| c.name == "CODE").unwrap();
    code.name = "STATION_CODE".into();
    let level = new
        .columns
        .iter_mut()
        .find(|c| c.name == "LEVEL_CM")
        .unwrap();
    level.nullable = false;
    level.precision = "9".into();
    level.comment = "Centimetres".into();
    new.columns.push(ColumnDef {
        name: "NOTE".into(),
        data_type: "VARCHAR2".into(),
        length: "100".into(),
        nullable: true,
        ..ColumnDef::default()
    });
    for c in &mut new.constraints {
        if c.name == "WDS_FORM_TAB_UQ" {
            c.name = "WDS_FORM_TAB_CODE_UQ".into();
            c.columns = vec!["STATION_CODE".into()];
        }
    }
    new.constraints.push(ConstraintDef {
        name: "WDS_FORM_TAB_NOTE_CK".into(),
        kind: ConstraintKind::Check,
        check: "length(note) > 2".into(),
        ..ConstraintDef::default()
    });
    new.comment = "A form's test".into();
    run(&conn, &forms.alter_table(&old, &new, Quote::Needed));
    let altered = def("WDS_FORM_TAB");
    let level = altered
        .columns
        .iter()
        .find(|c| c.name == "LEVEL_CM")
        .unwrap();
    assert!(!level.nullable && level.precision == "9" && level.comment == "Centimetres");
    assert!(altered.columns.iter().any(|c| c.name == "STATION_CODE"));
    assert!(altered.columns.iter().any(|c| c.name == "NOTE"));
    let names: Vec<&str> = altered
        .constraints
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert!(
        names.contains(&"WDS_FORM_TAB_CODE_UQ") && names.contains(&"WDS_FORM_TAB_NOTE_CK"),
        "{names:?}"
    );
    assert_eq!(altered.comment, "A form's test");
    for sql in [
        "drop table hydro.wds_form_tab2 purge",
        "drop table hydro.wds_form_tab purge",
    ] {
        conn.execute(sql, None).unwrap();
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn makes_and_alters_routines_and_sequences() {
    use wds_catalog::forms::{RoutineDef, SequenceDef};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    for sql in [
        "drop procedure hydro.wds_form_proc",
        "drop procedure hydro.wds_form_proc2",
        "drop sequence hydro.wds_form_seq",
    ] {
        let _ = conn.execute(sql, None);
    }
    let source = forms.new_routine_source(Folder::Procedures).unwrap();
    run(
        &conn,
        &forms.create_routine(
            Folder::Procedures,
            HYDRO,
            "WDS_FORM_PROC",
            source,
            Quote::Needed,
        ),
    );
    let def = |name: &str| -> RoutineDef {
        forms
            .routine_def(
                Folder::Procedures,
                HYDRO,
                name,
                &read_all(&conn, &forms.routine_reads(HYDRO, name)),
                Quote::Needed,
            )
            .unwrap()
    };
    let old = def("WDS_FORM_PROC");
    assert!(
        old.source
            .starts_with("CREATE OR REPLACE PROCEDURE HYDRO.WDS_FORM_PROC"),
        "{}",
        old.source
    );
    // What does not compile is told.
    let broken = RoutineDef {
        source: old.source.replace("NULL;", "no_such_thing;"),
        ..old.clone()
    };
    let statements = forms.alter_routine(&old, &broken, Quote::Needed);
    conn.execute(&statements[0], None).unwrap();
    let error = conn.execute(&statements[1], None).unwrap_err().to_string();
    assert!(
        error.contains("does not compile") && error.contains("NO_SUCH_THING"),
        "{error}"
    );
    let renamed = RoutineDef {
        name: "WDS_FORM_PROC2".into(),
        ..old.clone()
    };
    run(
        &conn,
        &forms.alter_routine(&def("WDS_FORM_PROC"), &renamed, Quote::Needed),
    );
    let status = rows(
        &conn,
        "select object_name, status from all_objects where owner = 'HYDRO' and object_name like 'WDS\\_FORM\\_PROC%' escape '\\'",
        &[],
    );
    assert_eq!(
        status,
        [vec![
            Some("WDS_FORM_PROC2".to_owned()),
            Some("VALID".to_owned())
        ]]
    );

    let new = SequenceDef {
        schema: HYDRO.into(),
        name: "WDS_FORM_SEQ".into(),
        start: "10".into(),
        increment: "5".into(),
        cache: "20".into(),
        ..SequenceDef::default()
    };
    run(&conn, &forms.create_sequence(&new, Quote::Needed));
    let read = |name: &str| {
        forms
            .sequence_def(
                HYDRO,
                name,
                &read_all(&conn, &forms.sequence_reads(HYDRO, name)),
            )
            .unwrap()
    };
    let old = read("WDS_FORM_SEQ");
    assert_eq!((old.increment.as_str(), old.cache.as_str()), ("5", "20"));
    let altered = SequenceDef {
        cache: "0".into(),
        cycle: true,
        maximum: "1000".into(),
        restart: "500".into(),
        ..old.clone()
    };
    run(
        &conn,
        &forms.alter_sequence(&old, &altered, Quote::Needed).unwrap(),
    );
    let again = read("WDS_FORM_SEQ");
    assert!(
        again.cycle && again.cache == "0" && again.maximum == "1000",
        "{again:?}"
    );
    assert_eq!(
        rows(&conn, "select hydro.wds_form_seq.nextval from dual", &[])[0][0].as_deref(),
        Some("500")
    );
    for sql in [
        "drop procedure hydro.wds_form_proc2",
        "drop sequence hydro.wds_form_seq",
    ] {
        conn.execute(sql, None).unwrap();
    }
}

/// A private and a public synonym made, pointed elsewhere, renamed and
/// dropped through the forms.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn synonyms_through_the_forms() {
    use wds_catalog::forms::SynonymDef;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let quote = Quote::Needed;
    let load = |schema: &str, name: &str| {
        forms.synonym_def(
            schema,
            name,
            &read_all(&conn, &forms.synonym_reads(schema, name)),
        )
    };
    for (schema, name) in [
        (HYDRO, "WDS_READINGS"),
        (HYDRO, "WDS_GAUGES"),
        ("PUBLIC", "WDS_PUBLIC_RIVERS"),
    ] {
        if load(schema, name).is_some() {
            run(&conn, &[forms.drop_synonym(schema, name, quote)]);
        }
    }
    let def = SynonymDef {
        schema: HYDRO.into(),
        name: "WDS_READINGS".into(),
        target: vec![HYDRO.into(), "MEASUREMENTS".into(), String::new()],
        ..SynonymDef::default()
    };
    run(&conn, &forms.create_synonym(&def, quote));
    assert_eq!(load(HYDRO, "WDS_READINGS").expect("made"), def);
    let moved = SynonymDef {
        name: "WDS_GAUGES".into(),
        target: vec![HYDRO.into(), "STATIONS".into(), String::new()],
        ..def.clone()
    };
    run(&conn, &forms.alter_synonym(&def, &moved, quote));
    assert!(load(HYDRO, "WDS_READINGS").is_none());
    assert_eq!(load(HYDRO, "WDS_GAUGES").expect("renamed"), moved);
    let public = SynonymDef {
        schema: "PUBLIC".into(),
        name: "WDS_PUBLIC_RIVERS".into(),
        public: true,
        target: vec![HYDRO.into(), "RIVERS".into(), String::new()],
        ..SynonymDef::default()
    };
    run(&conn, &forms.create_synonym(&public, quote));
    assert_eq!(load("PUBLIC", "WDS_PUBLIC_RIVERS").expect("public"), public);
    run(
        &conn,
        &[
            forms.drop_synonym(HYDRO, "WDS_GAUGES", quote),
            forms.drop_synonym("PUBLIC", "WDS_PUBLIC_RIVERS", quote),
        ],
    );
    assert!(load("PUBLIC", "WDS_PUBLIC_RIVERS").is_none());
}

/// A package made with its body, its body changed, renamed and dropped
/// through the forms; the sample package read back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn packages_through_the_forms() {
    use wds_catalog::forms::RoutineDef;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let quote = Quote::Needed;
    let load = |name: &str| -> Result<RoutineDef, String> {
        let rows = read_all(&conn, &forms.routine_reads(HYDRO, name));
        forms.routine_def(Folder::Packages, HYDRO, name, &rows, quote)
    };
    let sample = load("HYDRO_CTX_PKG").expect("sample package");
    assert!(
        sample
            .source
            .starts_with("CREATE OR REPLACE package HYDRO.HYDRO_CTX_PKG")
    );
    assert!(
        sample
            .body
            .starts_with("CREATE OR REPLACE package body HYDRO.HYDRO_CTX_PKG")
    );
    for name in ["WDS_DESK", "WDS_COUNTER"] {
        if load(name).is_ok() {
            run(
                &conn,
                &[forms.drop_routine(Folder::Packages, HYDRO, name, quote)],
            );
        }
    }
    let spec = "AS\n  FUNCTION next RETURN NUMBER;\nEND;";
    let body = "AS\n  n NUMBER := 0;\n  FUNCTION next RETURN NUMBER IS\n  BEGIN\n    n := n + 1;\n    RETURN n;\n  END next;\nEND;";
    let statements = forms.create_with_body(Folder::Packages, HYDRO, "WDS_DESK", spec, body, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    let made = load("WDS_DESK").expect("made");
    assert!(made.body.contains("n := n + 1"));
    let next = rows(&conn, "select HYDRO.WDS_DESK.next from dual", &[]);
    assert_eq!(next[0][0].as_deref(), Some("1"));
    // A body that does not compile is made, and told.
    let broken = RoutineDef {
        body: made.body.replace("RETURN n;", "RETURN m;"),
        ..made.clone()
    };
    let statements = forms.alter_routine(&made, &broken, quote);
    assert!(
        statements
            .iter()
            .any(|sql| conn.execute(sql, None).is_err())
    );
    let renamed = RoutineDef {
        name: "WDS_COUNTER".into(),
        ..made.clone()
    };
    let statements = forms.alter_routine(&broken, &renamed, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert!(load("WDS_DESK").is_err());
    let next = rows(&conn, "select HYDRO.WDS_COUNTER.next from dual", &[]);
    assert_eq!(next[0][0].as_deref(), Some("1"));
    run(
        &conn,
        &[forms.drop_routine(Folder::Packages, HYDRO, "WDS_COUNTER", quote)],
    );
}

/// An object type with a method made with its body, the body changed and
/// the type dropped through the forms.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn types_through_the_forms() {
    use wds_catalog::forms::RoutineDef;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let quote = Quote::Needed;
    assert!(forms.has_body(Folder::Datatypes));
    let load = |name: &str| -> Result<RoutineDef, String> {
        let rows = read_all(&conn, &forms.routine_reads(HYDRO, name));
        forms.routine_def(Folder::Datatypes, HYDRO, name, &rows, quote)
    };
    if load("WDS_READING_T").is_ok() {
        run(
            &conn,
            &[forms.drop_routine(Folder::Datatypes, HYDRO, "WDS_READING_T", quote)],
        );
    }
    let spec = "AS OBJECT (\n  level_cm NUMBER,\n  MEMBER FUNCTION metres RETURN NUMBER\n);";
    let body = "AS\n  MEMBER FUNCTION metres RETURN NUMBER IS\n  BEGIN\n    RETURN level_cm / 100;\n  END;\nEND;";
    let statements =
        forms.create_with_body(Folder::Datatypes, HYDRO, "WDS_READING_T", spec, body, quote);
    run(&conn, &statements);
    let made = load("WDS_READING_T").expect("made");
    println!("{made:?}");
    assert!(
        made.source
            .starts_with("CREATE OR REPLACE TYPE HYDRO.WDS_READING_T")
    );
    assert!(made.body.contains("level_cm / 100"));
    let metres = rows(
        &conn,
        "select HYDRO.WDS_READING_T(250).metres() from dual",
        &[],
    );
    assert_eq!(metres[0][0].as_deref(), Some("2.5"));
    let changed = RoutineDef {
        body: made.body.replace("level_cm / 100", "level_cm / 10"),
        ..made.clone()
    };
    let statements = forms.alter_routine(&made, &changed, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    let metres = rows(
        &conn,
        "select HYDRO.WDS_READING_T(250).metres() from dual",
        &[],
    );
    assert_eq!(metres[0][0].as_deref(), Some("25"));
    run(
        &conn,
        &[forms.drop_routine(Folder::Datatypes, HYDRO, "WDS_READING_T", quote)],
    );
    assert!(load("WDS_READING_T").is_err());
}

/// A directory, a profile and a scheduler job made and altered through the
/// form of fields; the sample job read back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn objects_of_fields() {
    use std::collections::BTreeMap;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let quote = Quote::Needed;
    let load = |folder: Folder, schema: &str, name: &str| {
        let rows = read_all(&conn, &forms.field_reads(folder, schema, Some(name)));
        wds_catalog::forms::setting_values(forms.fields(folder), &rows)
    };
    let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    for sql in [
        "DROP DIRECTORY WDS_EXPORTS",
        "DROP PROFILE WDS_GAUGE CASCADE",
        "BEGIN dbms_scheduler.drop_job('HYDRO.WDS_TICK'); END;",
    ] {
        let _ = conn.execute(sql, None);
    }

    let dir = map(&[("path", "/tmp/wds_exports")]);
    run(
        &conn,
        &forms.create_with_fields(Folder::Directories, "", "WDS_EXPORTS", &dir, quote),
    );
    assert_eq!(load(Folder::Directories, "", "WDS_EXPORTS"), dir);
    let moved = map(&[("path", "/tmp/wds_exports2")]);
    run(
        &conn,
        &forms.alter_with_fields(
            Folder::Directories,
            "",
            "WDS_EXPORTS",
            "WDS_EXPORTS",
            &dir,
            &moved,
            quote,
        ),
    );
    assert_eq!(load(Folder::Directories, "", "WDS_EXPORTS"), moved);
    run(&conn, &["DROP DIRECTORY WDS_EXPORTS".into()]);

    let profile = map(&[("SESSIONS_PER_USER", "3"), ("FAILED_LOGIN_ATTEMPTS", "5")]);
    run(
        &conn,
        &forms.create_with_fields(Folder::Profiles, "", "WDS_GAUGE", &profile, quote),
    );
    assert_eq!(load(Folder::Profiles, "", "WDS_GAUGE"), profile);
    let changed = map(&[("SESSIONS_PER_USER", "4"), ("IDLE_TIME", "30")]);
    let statements = forms.alter_with_fields(
        Folder::Profiles,
        "",
        "WDS_GAUGE",
        "WDS_GAUGE",
        &profile,
        &changed,
        quote,
    );
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(Folder::Profiles, "", "WDS_GAUGE"), changed);
    run(&conn, &["DROP PROFILE WDS_GAUGE CASCADE".into()]);

    let sample = load(Folder::Jobs, HYDRO, "NIGHTLY_JOB");
    println!("{sample:?}");
    assert!(sample.contains_key("job_action"));
    let job = map(&[
        ("job_type", "PLSQL_BLOCK"),
        ("job_action", "BEGIN NULL; END;"),
        ("start_date", "2030-01-01 02:00:00 +00:00"),
        ("repeat_interval", "FREQ=DAILY;BYHOUR=2"),
        ("comments", "Ticks"),
    ]);
    let statements = forms.create_with_fields(Folder::Jobs, HYDRO, "WDS_TICK", &job, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(Folder::Jobs, HYDRO, "WDS_TICK"), job);
    let changed = map(&[
        ("job_type", "PLSQL_BLOCK"),
        ("job_action", "BEGIN dbms_lock.sleep(0); END;"),
        ("start_date", "2030-01-01 02:00:00 +00:00"),
        ("enabled", "1"),
        ("comments", "Tocks"),
    ]);
    let statements = forms.alter_with_fields(
        Folder::Jobs,
        HYDRO,
        "WDS_TICK",
        "WDS_TICK",
        &job,
        &changed,
        quote,
    );
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(Folder::Jobs, HYDRO, "WDS_TICK"), changed);
    run(
        &conn,
        &["BEGIN dbms_scheduler.drop_job('HYDRO.WDS_TICK'); END;".into()],
    );
}

/// A tablespace made in a data file, resized, renamed, set read only and
/// dropped through the form of fields.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn tablespaces_through_the_form_of_fields() {
    use std::collections::BTreeMap;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let quote = Quote::Needed;
    let load = |name: &str| {
        let rows = read_all(
            &conn,
            &forms.field_reads(Folder::Tablespaces, "", Some(name)),
        );
        wds_catalog::forms::setting_values(forms.fields(Folder::Tablespaces), &rows)
    };
    for name in ["WDS_GAUGE", "WDS_GAUGES"] {
        let _ = conn.execute(
            &format!("DROP TABLESPACE {name} INCLUDING CONTENTS AND DATAFILES"),
            None,
        );
    }
    let sample = load("HYDRO_DATA");
    println!("{sample:?}");
    assert_eq!(
        sample.get("contents").map(String::as_str),
        Some("PERMANENT")
    );
    let file = "/opt/oracle/oradata/FREE/FREEPDB1/wds_gauge01.dbf";
    let values: BTreeMap<String, String> = [
        ("contents", "PERMANENT"),
        ("file", file),
        ("size", "10M"),
        ("autoextend", "1"),
        ("next", "1M"),
        ("maxsize", "100M"),
        ("logging", "1"),
        ("status", "ONLINE"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let statements = forms.create_with_fields(Folder::Tablespaces, "", "WDS_GAUGE", &values, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load("WDS_GAUGE"), values);
    let mut changed = values.clone();
    changed.insert("size".into(), "20M".into());
    changed.remove("logging");
    changed.insert("status".into(), "READ ONLY".into());
    let statements = forms.alter_with_fields(
        Folder::Tablespaces,
        "",
        "WDS_GAUGE",
        "WDS_GAUGES",
        &values,
        &changed,
        quote,
    );
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load("WDS_GAUGES"), changed);
    run(
        &conn,
        &[
            "ALTER TABLESPACE WDS_GAUGES READ WRITE".into(),
            "DROP TABLESPACE WDS_GAUGES INCLUDING CONTENTS AND DATAFILES".into(),
        ],
    );
}

/// A materialized view made, with its comment, read back and dropped
/// through the view forms; the sample one read back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn materialized_views_through_the_forms() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let quote = Quote::Needed;
    let load = |name: &str| {
        forms.view_def(
            HYDRO,
            name,
            &read_all(&conn, &forms.view_reads(HYDRO, name)),
            quote,
        )
    };
    let sample = load("DAILY_SUMMARY").expect("sample materialized view");
    println!("{}", sample.source);
    assert!(
        sample.source.starts_with(
            "CREATE MATERIALIZED VIEW HYDRO.DAILY_SUMMARY\nREFRESH FAST ON DEMAND\nAS\n"
        )
    );
    assert!(!sample.comment.is_empty());
    let _ = conn.execute("DROP MATERIALIZED VIEW HYDRO.WDS_RIVER_COUNT", None);
    let source = "REFRESH COMPLETE ON DEMAND\nAS\nSELECT COUNT(*) AS rivers FROM HYDRO.RIVERS";
    let statements = forms.create_view(
        HYDRO,
        "WDS_RIVER_COUNT",
        source,
        "How many rivers",
        true,
        quote,
    );
    println!("{statements:?}");
    run(&conn, &statements);
    let made = load("WDS_RIVER_COUNT").expect("made");
    assert!(
        made.source.starts_with(
            "CREATE MATERIALIZED VIEW HYDRO.WDS_RIVER_COUNT\nREFRESH COMPLETE ON DEMAND"
        )
    );
    assert_eq!(made.comment, "How many rivers");
    run(
        &conn,
        &[forms.drop_view(HYDRO, "WDS_RIVER_COUNT", true, quote)],
    );
    assert!(load("WDS_RIVER_COUNT").is_none());
}

/// A data file added to a tablespace, resized, set to grow and dropped
/// through the form of fields.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn datafiles_through_the_form_of_fields() {
    use std::collections::BTreeMap;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = ORACLE.forms();
    let quote = Quote::Needed;
    let load = |path: &str| {
        let rows = read_all(&conn, &forms.field_reads(Folder::Datafiles, "", Some(path)));
        wds_catalog::forms::setting_values(forms.fields(Folder::Datafiles), &rows)
    };
    let _ = conn.execute(
        "DROP TABLESPACE WDS_FILES INCLUDING CONTENTS AND DATAFILES",
        None,
    );
    let dir = "/opt/oracle/oradata/FREE/FREEPDB1";
    run(
        &conn,
        &[format!(
            "CREATE SMALLFILE TABLESPACE WDS_FILES DATAFILE '{dir}/wds_files01.dbf' SIZE 10M"
        )],
    );
    let path = format!("{dir}/wds_files02.dbf");
    let values: BTreeMap<String, String> = [
        ("tablespace", "WDS_FILES"),
        ("kind", "DATAFILE"),
        ("size", "5M"),
        ("status", "ONLINE"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let statements = forms.create_with_fields(Folder::Datafiles, "", &path, &values, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(&path), values);
    let mut changed = values.clone();
    changed.insert("size".into(), "8M".into());
    changed.insert("autoextend".into(), "1".into());
    changed.insert("maxsize".into(), "50M".into());
    let statements = forms.alter_with_fields(
        Folder::Datafiles,
        "",
        &path,
        &path,
        &values,
        &changed,
        quote,
    );
    println!("{statements:?}");
    run(&conn, &statements);
    let altered = load(&path);
    assert_eq!(altered.get("size").map(String::as_str), Some("8M"));
    assert_eq!(altered.get("maxsize").map(String::as_str), Some("50M"));
    run(
        &conn,
        &[forms.drop_with_fields(Folder::Datafiles, "", &path, quote)],
    );
    assert!(load(&path).is_empty());
    run(
        &conn,
        &["DROP TABLESPACE WDS_FILES INCLUDING CONTENTS AND DATAFILES".into()],
    );
}

/// Schema Script Generator: every object of HYDRO, scripted by SYSTEM, runs
/// as a new user once HYDRO's name is that user's, as it would in another
/// database. What it needs but does not script is made first: quota on
/// HYDRO's tablespaces, its directory, its cluster. Left out: the index of
/// an indextype, which is not scripted, and the vector index whose
/// partitions are learnt from rows the empty table lacks.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn schema_script_runs_in_an_empty_schema() {
    use wds_catalog::schema_script::{self, Settings};
    const TARGET: &str = "WDS_SCRIPT_TEST";
    let conn = connect();
    let mut objects = Vec::new();
    for f in schema_script::folders(ORACLE) {
        for child in children(&conn, &folder(f)) {
            if let Node::Object {
                schema,
                name,
                table,
                ..
            } = child.node
            {
                objects.push(Scripted {
                    folder: Some(f),
                    schema,
                    name,
                    table,
                });
            }
        }
    }
    let o = options(true);
    let settings = Settings::default();
    let plan = schema_script::plan(ORACLE, &objects, &settings, &o, DB, Some(HYDRO));
    let read = read_all(&conn, &plan.reads);
    let renamed = |sql: &str| {
        let sql = sql.replace("\"HYDRO\".", &format!("\"{TARGET}\"."));
        let mut out = String::new();
        let mut rest = sql.as_str();
        while let Some(at) = rest.find("HYDRO.") {
            let before = rest[..at].chars().last();
            out.push_str(&rest[..at]);
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                out.push_str("HYDRO.");
            } else {
                out.push_str(&format!("{TARGET}."));
            }
            rest = &rest[at + "HYDRO.".len()..];
        }
        out.push_str(rest);
        out
    };
    let statements: Vec<String> = plan
        .statements(ORACLE, &o, &read)
        .iter()
        .filter(|sql| !sql.contains("INDEXTYPE IS") && !sql.contains("NEIGHBOR PARTITIONS"))
        .map(|sql| renamed(sql))
        .collect();
    println!("{}", wds_catalog::script(&statements, "/"));

    let one = |sql: &str| {
        rows(&conn, sql, &[])
            .into_iter()
            .map(|row| row[0].clone().unwrap_or_default())
            .collect::<Vec<_>>()
    };
    let tablespaces = one(
        "select tablespace_name from dba_segments where owner = 'HYDRO' \
         union select tablespace_name from dba_tables \
         where owner = 'HYDRO' and tablespace_name is not null",
    );
    let clusters = one(
        "select dbms_metadata.get_ddl('CLUSTER', cluster_name, owner) from dba_clusters \
         where owner = 'HYDRO'",
    );
    let reset = format!(
        "begin execute immediate 'drop user {TARGET} cascade'; \
         exception when others then if sqlcode <> -1918 then raise; end if; end;"
    );
    let mut setup = vec![
        reset.clone(),
        format!("create user {TARGET} identified by Wds_Test_2026"),
        format!(
            "grant create session, create table, create view, create sequence, \
             create procedure, create trigger, create type, create synonym, \
             create materialized view, create job, create operator, create indextype, \
             create cluster, create domain to {TARGET}"
        ),
        format!("grant read, write on directory hydro_files to {TARGET}"),
    ];
    setup.extend(
        tablespaces
            .iter()
            .map(|t| format!("alter user {TARGET} quota unlimited on {t}")),
    );
    run(&conn, &setup);
    let target = connect_as(TARGET);
    run(
        &target,
        &clusters.iter().map(|ddl| renamed(ddl)).collect::<Vec<_>>(),
    );
    let failed: Vec<String> = statements
        .iter()
        .filter_map(|sql| {
            target.execute(sql, None).err().map(|err| {
                format!(
                    "{sql}\n  => {}",
                    err.to_string().lines().next().unwrap_or("")
                )
            })
        })
        .collect();
    // The kinds the generator scripts, not what a queue, a mining model or
    // an index makes for itself; the cluster's index comes with the cluster.
    let made = |owner: &str| {
        rows(
            &conn,
            "select object_type || ' ' || object_name from dba_objects where owner = ? \
             and object_name not like 'ISEQ$$%' and object_name not like 'SYS\\_%' escape '\\' \
             and generated = 'N' and object_type in ('TABLE', 'VIEW', 'MATERIALIZED VIEW', \
             'SEQUENCE', 'SYNONYM', 'PROCEDURE', 'FUNCTION', 'PACKAGE', 'PACKAGE BODY', 'TYPE', \
             'TYPE BODY', 'TRIGGER', 'INDEX', 'DOMAIN', 'OPERATOR') \
             and not regexp_like(object_name, '^(AQ|DM|VECTOR|ORA|MLOG|RUPD)\\$') \
             and object_name not in ('STATIONS_LOCATION_DIX', 'STATIONS_HYDROGRAPH_VIX', \
             'STATION_CLUSTER_IX', 'ALERT_QT') order by 1",
            &[owner],
        )
        .into_iter()
        .map(|row| row[0].clone().unwrap_or_default())
        .collect::<Vec<_>>()
    };
    let (source, made_there) = (made(HYDRO), made(TARGET));
    drop(target);
    run(&conn, &[reset]);
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
    assert_eq!(source, made_there);
}

/// The owner reads the grants on its objects as an administrator does,
/// without access to the DBA views.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn the_owner_reads_its_grants() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let object = Scripted {
        folder: Some(Folder::Tables),
        schema: "HYDRO".into(),
        name: "MEASUREMENTS".into(),
        table: String::new(),
    };
    let reads = ORACLE.scripts().reads(&object, Verb::Grant, &options(true));
    let administrator = read_all(&connect(), &reads);
    let owner = read_all(&connect_as("hydro"), &reads);
    println!("{owner:?}");
    assert!(
        owner[0]
            .iter()
            .any(|row| row[0].as_deref() == Some("HYDRO_WRITER")),
        "{owner:?}"
    );
    assert_eq!(owner, administrator);
}

/// A server script of a profile, a tablespace, a directory, a role and a
/// user of them all drops them and makes them again, with the user's role,
/// privileges, profile and quota; what Oracle maintains is not listed.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn server_script_drops_and_makes_again() {
    use wds_catalog::server_script::{self, Settings};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let file = "/opt/oracle/oradata/FREE/FREEPDB1/wds_server01.dbf";
    let cleanup = [
        "begin execute immediate 'drop user wds_server_user cascade'; exception when others then null; end;"
            .to_owned(),
        "begin execute immediate 'drop role wds_server_role'; exception when others then null; end;"
            .to_owned(),
        "begin execute immediate 'drop directory wds_server_files'; exception when others then null; end;"
            .to_owned(),
        "begin execute immediate 'drop tablespace wds_server_data including contents and datafiles'; \
         exception when others then null; end;"
            .to_owned(),
        "begin execute immediate 'drop profile wds_server_profile'; exception when others then null; end;"
            .to_owned(),
    ];
    run(&conn, &cleanup);
    run(
        &conn,
        &[
            "create profile wds_server_profile limit sessions_per_user 4".to_owned(),
            format!("create tablespace wds_server_data datafile '{file}' size 10m"),
            "create directory wds_server_files as '/tmp/wds_server'".to_owned(),
            "create role wds_server_role".to_owned(),
            "grant create session to wds_server_role".to_owned(),
            "create user wds_server_user identified by \"Wds_Test_2026\" \
             default tablespace wds_server_data quota 1m on wds_server_data profile wds_server_profile"
                .to_owned(),
            "grant wds_server_role to wds_server_user".to_owned(),
            "grant create table to wds_server_user".to_owned(),
        ],
    );
    let mut objects = Vec::new();
    for kind in server_script::kinds(ORACLE) {
        for row in rows(&conn, kind.list, &[]) {
            let name = row[1].clone().unwrap_or_default();
            assert!(
                !["SYS", "SYSTEM", "DBA", "DEFAULT", "SYSAUX", "DATA_PUMP_DIR"]
                    .contains(&name.as_str()),
                "{name} comes with the server"
            );
            if name.starts_with("WDS_SERVER_") {
                objects.push(Scripted {
                    folder: Some(kind.folder),
                    schema: String::new(),
                    name,
                    table: String::new(),
                });
            }
        }
    }
    assert_eq!(objects.len(), 5, "{objects:?}");
    let o = options(true);
    let settings = Settings {
        create: true,
        drop: true,
        grants: true,
    };
    let plan = server_script::plan(ORACLE, &objects, &settings, &o);
    let read = read_all(&conn, &plan.reads);
    let statements = plan.statements(ORACLE, &objects, &settings, &o, &read);
    println!("{}", wds_catalog::script(&statements, "/"));
    let statements: Vec<String> = statements
        .iter()
        .map(|sql| sql.replace("<password>", "Wds_Test_2026"))
        .collect();
    run(&conn, &statements);
    let made = rows(
        &conn,
        "select u.profile, u.default_tablespace,
           (select granted_role from dba_role_privs where grantee = u.username),
           (select privilege from dba_sys_privs where grantee = u.username),
           (select to_char(max_bytes) from dba_ts_quotas where username = u.username),
           (select directory_path from dba_directories where directory_name = 'WDS_SERVER_FILES')
         from dba_users u where u.username = 'WDS_SERVER_USER'",
        &[],
    );
    assert_eq!(
        made,
        vec![vec![
            Some("WDS_SERVER_PROFILE".into()),
            Some("WDS_SERVER_DATA".into()),
            Some("WDS_SERVER_ROLE".into()),
            Some("CREATE TABLE".into()),
            Some("1048576".into()),
            Some("/tmp/wds_server".into()),
        ]]
    );
    run(&conn, &cleanup);
}
