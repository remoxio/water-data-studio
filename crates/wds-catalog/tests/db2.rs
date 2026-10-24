//! Walks the Db2 object tree of the test VM, scripts every object of the
//! HYDRO sample, re-creates some of them in a schema of their own and reads
//! plans. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test db2 -- --ignored --nocapture

mod common;

use std::env;

use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
use wds_catalog::{Child, Dialect, Expand, Folder, Node, Quote, Row};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, StatementResult, drivers, jvm};

const DB2: Dialect = Dialect::Db2;
const DB: &str = "WDS";
const HYDRO: &str = "HYDRO";
/// Where scripted objects are made again.
const COPY: &str = "WDS_SCRIPTED";

/// The tests change the sample, so they take turns.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn connect() -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: format!("jdbc:db2://{host}:50000/{DB}"),
        user: Some("db2inst1".into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn children(conn: &Connection, node: &Node) -> Vec<Child> {
    match DB2.expand(node) {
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
    children.iter().map(|c| DB2.label(&c.node)).collect()
}

/// Expands `node` and everything below it, checking that nodes counted as
/// empty list nothing.
fn walk(conn: &Connection, node: &Node, depth: usize, out: &mut Vec<String>) {
    for child in children(conn, node) {
        out.push(format!("{}{}", "  ".repeat(depth), DB2.label(&child.node)));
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
    let scripts = DB2.scripts();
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
    assert_eq!(top[0].node, DB2.schemas_node(DB));
    let schemas = labels(&children(&conn, &top[0].node));
    println!("schemas: {schemas:?}");
    assert_eq!(schemas[0], "System Schemas");
    assert!(schemas.contains(&HYDRO.to_owned()));
    assert!(!schemas.iter().any(|s| s.starts_with("SYS")), "{schemas:?}");
    let system = children(&conn, &children(&conn, &top[0].node)[0].node);
    let system = labels(&system);
    assert!(system.contains(&"SYSCAT".to_owned()) && system.contains(&"NULLID".to_owned()));
    let storage = children(&conn, &Node::Storage);
    assert_eq!(labels(&storage), ["Buffer Pools", "Tablespaces"]);
    let pools = labels(&children(&conn, &storage[0].node));
    assert!(pools.contains(&"IBMDEFAULTBP".to_owned()), "{pools:?}");
    let tablespaces = labels(&children(&conn, &storage[1].node));
    assert!(
        tablespaces.contains(&"USERSPACE1".to_owned()),
        "{tablespaces:?}"
    );
    let management = children(&conn, &Node::Management);
    assert_eq!(
        labels(&management),
        ["Wrappers", "Remote Servers", "Current Activity"]
    );
    assert_eq!(
        labels(&children(&conn, &management[0].node)),
        ["HYDRO_DRDA"]
    );
    assert_eq!(
        labels(&children(&conn, &management[1].node)),
        ["HYDRO_LOOP"]
    );
    let sessions = labels(&children(&conn, &Node::ProcessInfo));
    println!("sessions: {sessions:?}");
    assert!(
        sessions.iter().any(|s| s.contains(" - DB2INST1")),
        "{sessions:?}"
    );
    let activity = children(&conn, &Node::CurrentActivity);
    assert_eq!(labels(&activity), ["Process Info", "Locks"]);
    // A lock of this session's, to be listed.
    conn.begin().unwrap();
    run(&conn, &["LOCK TABLE HYDRO.RIVERS IN SHARE MODE".into()]);
    let locks = labels(&children(&conn, &activity[1].node));
    conn.rollback().unwrap();
    println!("locks: {locks:?}");
    assert!(
        locks.iter().any(|l| l.ends_with(": HYDRO.RIVERS (Share)")),
        "{locks:?}"
    );
    let security = children(&conn, &Node::Security);
    assert_eq!(labels(&security), ["Groups", "Roles", "Users"]);
    let roles = labels(&children(&conn, &security[1].node));
    assert!(roles.contains(&"HYDRO_READERS".to_owned()), "{roles:?}");
    let users = labels(&children(&conn, &security[2].node));
    assert!(users.contains(&"DB2INST1".to_owned()), "{users:?}");
    let mut out = Vec::new();
    walk(&conn, &security[1].node, 0, &mut out);
    println!("{}", out.join("\n"));
}

/// Every folder of HYDRO lists something, and everything below the tables,
/// views, MQTs, indexes and constraints expands.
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
    assert_eq!(folders.len(), DB2.catalog().folders().len());
    for f in &folders {
        let objects = labels(&children(&conn, &f.node));
        println!("{}: {objects:?}", DB2.label(&f.node));
        assert!(!objects.is_empty() && !f.empty, "{:?} is empty", f.node);
    }
    let tables = labels(&children(&conn, &folder(Folder::Tables)));
    assert_eq!(tables[0], "System Tables");
    assert!(tables.contains(&"EQUIPMENT".to_owned()), "typed tables");
    assert!(!tables.contains(&"EQUIPMENT_HIERARCHY".to_owned()));
    let system = labels(&children(&conn, &folder(Folder::SystemTables)));
    assert!(system.contains(&"SYSTABLES".to_owned()), "{system:?}");
    let functions = labels(&children(&conn, &folder(Folder::Functions)));
    assert!(
        functions.contains(&"CM_TO_M(DECIMAL)".to_owned()),
        "{functions:?}"
    );
    let mut out = Vec::new();
    for f in [
        Folder::Tables,
        Folder::Views,
        Folder::MaterializedViews,
        Folder::Nicknames,
        Folder::Indexes,
        Folder::Constraints,
    ] {
        walk(&conn, &folder(f), 0, &mut out);
    }
    let text = out.join("\n");
    assert!(
        text.contains("NAME (VARCHAR(60))"),
        "typed columns:\n{text}"
    );
    assert!(
        text.contains("STATIONS_PK [STATIONS]"),
        "keys with their table"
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
    let scripts = DB2.scripts();
    let mut scripted = 0;
    let system = [Folder::SystemTables, Folder::SystemViews];
    for &f in DB2.catalog().folders().iter().chain(&system) {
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
                    let statements = scripts
                        .script(&object, verb, &rows, &o)
                        .unwrap_or_else(|err| panic!("{object:?} {verb:?}: {err}"));
                    common::says_what_it_does(verb, &statements);
                    if !matches!(verb, Verb::Grant | Verb::Revoke) {
                        assert!(!statements.is_empty(), "{object:?} {verb:?}");
                    }
                    if matches!(verb, Verb::Create | Verb::CreateOrReplace) {
                        let created = &statements[0];
                        let word = match f {
                            Folder::Constraints => "ALTER TABLE",
                            _ => "CREATE",
                        };
                        assert!(created.starts_with(word), "{created}");
                        if o.qualify && f != Folder::Constraints {
                            assert!(created.contains("HYDRO."), "{created}");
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
    println!("{}", full.join(";\n"));
    assert!(full[0].starts_with("CREATE TABLE HYDRO.STATIONS"));
    assert!(
        full.iter()
            .any(|s| s.starts_with("CREATE INDEX HYDRO.STATIONS_NAME")),
        "its indexes"
    );
    assert!(full.iter().any(|s| s.contains("TRIGGER")), "its triggers");
    assert_eq!(
        script(&conn, &stations, Verb::Delete, &options(true)),
        ["DELETE FROM HYDRO.STATIONS\nWHERE STATION_ID = <STATION_ID>"]
    );
    let alerts = object(Folder::Tables, "ALERTS", "");
    let grants = script(&conn, &alerts, Verb::Grant, &options(true));
    println!("{grants:?}");
    assert!(grants.iter().any(|g| g.contains("TO HYDRO_WRITERS")));
    let view = object(Folder::Views, "ACTIVE_STATIONS", "");
    let created = script(&conn, &view, Verb::Create, &options(false));
    assert!(
        created[0].starts_with("CREATE VIEW ACTIVE_STATIONS AS"),
        "{created:?}"
    );
    let session = Scripted {
        folder: Some(Folder::Processes),
        schema: String::new(),
        name: "123".into(),
        table: String::new(),
    };
    assert_eq!(
        script(&conn, &session, Verb::Drop, &options(true)),
        ["CALL SYSPROC.ADMIN_CMD('FORCE APPLICATION (123)')"]
    );
}

/// CREATE scripts of HYDRO objects, unqualified, run in another schema
/// make the same objects; their DROP scripts drop them.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn recreates_scripted_objects() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let made = [
        (Folder::Sequences, "ALERT_NUMBER_SEQ"),
        (Folder::Tables, "RIVERS"),
        (Folder::Tables, "STATIONS"),
        (Folder::Views, "ACTIVE_STATIONS"),
        (Folder::Functions, "CM_TO_M(DECIMAL)"),
        (Folder::Procedures, "STATION_REPORT"),
    ];
    let left = |conn: &Connection| {
        rows(
            conn,
            "select tabname from syscat.tables where tabschema = ? union all \
             select seqname from syscat.sequences where seqschema = ? and seqtype = 'S' union all \
             select routinename from syscat.routines where routineschema = ?",
            &[COPY, COPY, COPY],
        )
    };
    for (f, name) in made.iter().rev() {
        let mut dropped = object(*f, name, "");
        dropped.schema = COPY.into();
        for sql in script(&conn, &dropped, Verb::Drop, &options(true)) {
            let _ = conn.execute(&sql, None);
        }
    }
    let _ = conn.execute(&format!("DROP SCHEMA {COPY} RESTRICT"), None);
    run(
        &conn,
        &[
            format!("CREATE SCHEMA {COPY}"),
            format!("SET SCHEMA {COPY}"),
            format!("SET PATH = SYSTEM PATH, {COPY}, HYDRO"),
        ],
    );
    let o = options(false);
    for (f, name) in made {
        let verb = match f {
            Folder::Tables => Verb::CreateFull,
            _ => Verb::Create,
        };
        let statements = script(&conn, &object(f, name, ""), verb, &o);
        // The triggers and grants are of HYDRO's tables.
        let created: Vec<String> = statements
            .into_iter()
            .filter(|s| !s.starts_with("GRANT") && !s.to_uppercase().contains("TRIGGER"))
            .collect();
        println!("{}", created.join(";\n"));
        run(&conn, &created);
    }
    let copied: Vec<String> = left(&conn)
        .into_iter()
        .map(|r| r[0].clone().unwrap())
        .collect();
    println!("{copied:?}");
    for (_, name) in made {
        let name = name.split('(').next().unwrap();
        assert!(copied.iter().any(|c| c == name), "{name} in {copied:?}");
    }
    for (f, name) in made.iter().rev() {
        let mut dropped = object(*f, name, "");
        dropped.schema = COPY.into();
        run(&conn, &script(&conn, &dropped, Verb::Drop, &options(true)));
    }
    assert!(left(&conn).is_empty(), "left: {:?}", left(&conn));
    run(&conn, &[format!("DROP SCHEMA {COPY} RESTRICT")]);
}

/// EXECUTE of HYDRO's functions and procedures runs once their values are
/// filled in.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn executes_routines() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let o = options(true);
    let filled = |sql: &str| {
        sql.replace("<CM>", "250")
            .replace("<P_CODE>", "'XX999'")
            .replace("<P_FROM>", "TIMESTAMP('2020-01-01-00.00.00')")
            .replace("<P_TO>", "TIMESTAMP('2030-01-01-00.00.00')")
    };
    let cm_to_m = object(Folder::Functions, "CM_TO_M(DECIMAL)", "");
    let execute = script(&conn, &cm_to_m, Verb::Execute, &o);
    assert_eq!(execute, ["VALUES HYDRO.CM_TO_M(<CM>)"]);
    assert_eq!(rows(&conn, &filled(&execute[0]), &[]).len(), 1);
    let stats = object(
        Folder::Functions,
        "STATION_STATS(VARCHAR, TIMESTAMP, TIMESTAMP)",
        "",
    );
    let select = &script(&conn, &stats, Verb::Execute, &o)[0];
    assert_eq!(
        select,
        "SELECT *\nFROM TABLE(HYDRO.STATION_STATS(<P_CODE>, <P_FROM>, <P_TO>))"
    );
    rows(&conn, &filled(select), &[]);
    let acknowledge = object(Folder::Procedures, "ACKNOWLEDGE_ALERTS", "");
    let call = script(&conn, &acknowledge, Verb::Execute, &o);
    assert_eq!(call, ["CALL HYDRO.ACKNOWLEDGE_ALERTS(<P_CODE>, ?)"]);
    let functions = children(&conn, &folder(Folder::SystemFunctions));
    let length = functions
        .iter()
        .find_map(|c| match &c.node {
            Node::Object { schema, name, .. } if name.starts_with("LENGTH(") => Some(Scripted {
                folder: Some(Folder::SystemFunctions),
                schema: schema.clone(),
                name: name.clone(),
                table: String::new(),
            }),
            _ => None,
        })
        .unwrap();
    let values = script(&conn, &length, Verb::Execute, &o);
    println!("{} {values:?}", length.name);
    assert!(
        values[0].starts_with("VALUES SYSIBM.LENGTH(<"),
        "{values:?}"
    );
}

/// A batch of SQL and compound statements runs statement by statement.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn runs_batches_statement_by_statement() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let batch = "values 1;\n-- a block\nbegin\n  declare n int;\n  set n = 1;\nend;\nvalues 2";
    let statements = DB2.statements(batch);
    assert_eq!(statements.len(), 3, "{statements:?}");
    for sql in &statements {
        let results = conn
            .execute(sql, None)
            .unwrap_or_else(|err| panic!("{sql}\n{err}"));
        if sql.starts_with("values") {
            assert!(matches!(results[0], StatementResult::Rows(_)));
        }
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn completion_lists() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let queries = DB2.completion();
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
    for expected in [
        "STATIONS table",
        "ACTIVE_STATIONS view",
        "GAUGES alias",
        "CM_TO_M function",
        "ALERT_NUMBER_SEQ sequence",
    ] {
        assert!(
            names.contains(&expected.to_owned()),
            "{expected} in {names:?}"
        );
    }
    let columns = rows(&conn, queries.columns, &[HYDRO, "STATIONS"]);
    assert_eq!(columns[2][0].as_deref(), Some("NAME"));
    let current = rows(&conn, queries.current_schema.unwrap(), &[]);
    assert_eq!(current[0][0].as_deref().map(str::trim), Some("DB2INST1"));
}

/// Data Compare reads a table's columns: its key, what is generated.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn data_compare_reads_columns() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let tables = rows(&conn, DB2.data_tables(), &[]);
    assert!(
        tables
            .iter()
            .any(|r| r[0].as_deref() == Some(HYDRO) && r[1].as_deref() == Some("STATIONS"))
    );
    let columns = wds_catalog::data_compare::table_columns(&rows(
        &conn,
        DB2.data_columns(),
        &[HYDRO, "STATIONS"],
    ));
    let column = |name: &str| columns.iter().find(|c| c.name == name).unwrap();
    assert_eq!(column("STATION_ID").key, Some(1));
    assert!(column("SYS_START").generated);
    let select = wds_catalog::data_compare::select(
        DB2,
        HYDRO,
        "STATIONS",
        &columns,
        &["STATION_ID".into(), "NAME".into()],
        &["STATION_ID".into()],
        "",
        Quote::Needed,
    )
    .unwrap();
    println!("{select}");
    assert!(!rows(&conn, &select, &[]).is_empty());
}

/// EXPLAIN PLAN's operators read as a tree, with an index suggested for
/// the table scanned whole.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn explains_statements() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let explain = DB2.explain(false).unwrap();
    for sql in explain.before {
        run(&conn, &[sql.to_string()]);
    }
    let sql = "select s.name, count(*) from hydro.stations s \
        join hydro.measurements m on m.station_id = s.station_id \
        where m.flow_m3s < 5 group by s.name order by 2 desc";
    let mut read = Vec::new();
    for statement in (explain.wrap)(sql) {
        let results = conn
            .execute(&statement, None)
            .unwrap_or_else(|err| panic!("{statement}\n{err}"));
        read.push(
            results
                .into_iter()
                .flat_map(|r| match r {
                    StatementResult::Rows(table) => table.rows,
                    _ => Vec::new(),
                })
                .collect::<Vec<Row>>(),
        );
    }
    let plans = (explain.parse)(sql, &read).unwrap();
    let root = plans[0].root.as_ref().unwrap();
    println!("{root:#?}\n{:?}", plans[0].missing);
    assert_eq!(root.name, "RETURN");
    assert!(plans[0].cost > 0.);
    let missing = &plans[0].missing[0];
    assert_eq!(missing.table, "MEASUREMENTS");
    assert!(missing.inequality.contains(&"FLOW_M3S".to_owned()));
    let left = rows(
        &conn,
        "select count(*) from systools.explain_statement where querytag = 'WDS'",
        &[],
    );
    assert_eq!(left[0][0].as_deref(), Some("0"), "cleared");
}

/// A table made by its form's CREATE reads back the same; ALTER renames,
/// retypes, adds and drops what the form changed.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn reads_makes_and_alters_tables() {
    use wds_catalog::table::{ColumnDef, ConstraintDef, ConstraintKind, TableDef};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = DB2.forms();
    let def = |name: &str| -> TableDef {
        forms.table_def(
            HYDRO,
            name,
            &read_all(&conn, &forms.table_reads(HYDRO, name)),
        )
    };
    for child in children(&conn, &folder(Folder::Tables)) {
        if let Node::Object { name, .. } = &child.node {
            assert!(!def(name).columns.is_empty(), "{name}");
        }
    }
    for sql in [
        "drop table hydro.wds_form_tab2",
        "drop table hydro.wds_form_tab",
    ] {
        let _ = conn.execute(sql, None);
    }
    run(
        &conn,
        &["create table hydro.wds_form_tab (
  id integer not null generated by default as identity constraint wds_form_tab_pk primary key,
  code varchar(5) not null constraint wds_form_tab_uq unique,
  level_cm decimal(7,1) with default 0,
  station_id integer references hydro.stations (station_id) on delete cascade,
  label varchar(40) generated always as ('#' || varchar(station_id)),
  constraint wds_form_tab_ck check (level_cm >= 0)
) in hydro_data"
            .into()],
    );
    let old = def("WDS_FORM_TAB");
    println!("{old:#?}");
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
        options: [
            ("index_tablespace", "USERSPACE1"),
            ("long_tablespace", "USERSPACE1"),
            ("append", "1"),
            ("pctfree", "10"),
            ("data_capture", "CHANGES"),
            ("compress", "ADAPTIVE"),
            ("value_compression", "1"),
            ("locksize", "TABLE"),
            ("volatile", "1"),
            ("restrict_on_drop", "1"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect(),
        ..old.clone()
    };
    let made = forms.create_table(&copy, Quote::Needed);
    println!("{}", made.join(";\n"));
    run(&conn, &made);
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
    assert_eq!(again.options, copy.options);
    // Alter turns off what it can; the table spaces stay.
    let mut plain = again.clone();
    plain.options.retain(|key, _| key.ends_with("tablespace"));
    let altered = forms.alter_table(&again, &plain, Quote::Needed);
    println!("{}", altered.join(";\n"));
    run(&conn, &altered);
    assert_eq!(def("WDS_FORM_TAB2").options, plain.options);

    let mut new = old.clone();
    let code = new.columns.iter_mut().find(|c| c.name == "CODE").unwrap();
    code.name = "STATION_CODE".into();
    code.length = "8".into();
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
        data_type: "VARCHAR".into(),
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
    let altered = forms.alter_table(&old, &new, Quote::Needed);
    println!("{}", altered.join(";\n"));
    run(&conn, &altered);
    let altered = def("WDS_FORM_TAB");
    let level = altered
        .columns
        .iter()
        .find(|c| c.name == "LEVEL_CM")
        .unwrap();
    assert!(!level.nullable && level.precision == "9" && level.comment == "Centimetres");
    let code = altered
        .columns
        .iter()
        .find(|c| c.name == "STATION_CODE")
        .unwrap();
    assert_eq!(code.length, "8");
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
        "drop table hydro.wds_form_tab2",
        "drop table hydro.wds_form_tab",
    ] {
        conn.execute(sql, None).unwrap();
    }
}

/// Views, triggers, routines, sequences, aliases and indexes made and
/// altered as their forms do it.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn makes_and_alters_other_objects() {
    use wds_catalog::Kind;
    use wds_catalog::forms::{SequenceDef, SynonymDef, TriggerDef};
    use wds_catalog::index::{IndexColumn, IndexDef};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let forms = DB2.forms();
    let q = Quote::Needed;
    for sql in [
        "drop view hydro.wds_form_view2",
        "drop view hydro.wds_form_view",
        "drop trigger hydro.wds_form_trg",
        "drop function hydro.wds_form_fn",
        "drop sequence hydro.wds_form_seq",
        "drop alias hydro.wds_form_alias for sequence",
        "drop alias hydro.wds_form_alias2 for sequence",
        "drop index hydro.wds_form_ix2",
        "drop index hydro.wds_form_ix",
    ] {
        let _ = conn.execute(sql, None);
    }

    run(
        &conn,
        &forms.create_view(
            HYDRO,
            "WDS_FORM_VIEW",
            "AS SELECT code, name FROM hydro.stations",
            "Codes",
            false,
            q,
        ),
    );
    let view = forms
        .view_def(
            HYDRO,
            "WDS_FORM_VIEW",
            &read_all(&conn, &forms.view_reads(HYDRO, "WDS_FORM_VIEW")),
            q,
        )
        .unwrap();
    assert_eq!(view.comment, "Codes");
    let mut renamed = view.clone();
    renamed.name = "WDS_FORM_VIEW2".into();
    renamed.source = view.source.replace("name FROM", "name, status FROM");
    let altered = forms.alter_view(&view, &renamed, q);
    println!("{}", altered.join(";\n"));
    run(&conn, &altered);
    let views = labels(&children(&conn, &folder(Folder::Views)));
    assert!(
        views.contains(&"WDS_FORM_VIEW2".to_owned())
            && !views.contains(&"WDS_FORM_VIEW".to_owned())
    );

    let body = forms.new_trigger_body(Kind::Trigger, HYDRO, "ALERTS", q);
    let trigger = TriggerDef {
        schema: HYDRO.into(),
        table: "ALERTS".into(),
        name: "WDS_FORM_TRG".into(),
        body: body.replace("-- SET N.<column> = …;", "SET N.LEVEL = LOWER(N.LEVEL);"),
    };
    run(&conn, &[forms.create_trigger(Kind::Trigger, &trigger, q)]);
    let read = forms
        .trigger_def(
            Kind::Trigger,
            HYDRO,
            "ALERTS",
            "WDS_FORM_TRG",
            &read_all(
                &conn,
                &forms.trigger_reads(Kind::Trigger, HYDRO, "ALERTS", "WDS_FORM_TRG"),
            ),
            q,
        )
        .unwrap();
    assert!(read.body.contains("LOWER(N.LEVEL)"), "{}", read.body);
    let mut changed = read.clone();
    changed.body = read.body.replace("LOWER", "UPPER");
    run(
        &conn,
        &forms.alter_trigger(Kind::Trigger, &read, &changed, q),
    );

    let source = forms.new_routine_source(Folder::Functions).unwrap();
    run(
        &conn,
        &forms.create_routine(Folder::Functions, HYDRO, "WDS_FORM_FN", source, q),
    );
    let functions = labels(&children(&conn, &folder(Folder::Functions)));
    assert!(
        functions.contains(&"WDS_FORM_FN(INTEGER)".to_owned()),
        "{functions:?}"
    );
    let routine = forms
        .routine_def(
            Folder::Functions,
            HYDRO,
            "WDS_FORM_FN(INTEGER)",
            &read_all(&conn, &forms.routine_reads(HYDRO, "WDS_FORM_FN(INTEGER)")),
            q,
        )
        .unwrap();
    let mut changed = routine.clone();
    changed.source = routine
        .source
        .replace("RETURN P_VALUE", "RETURN P_VALUE * 2");
    changed.comment = "Doubles".into();
    let altered = forms.alter_routine(&routine, &changed, q);
    println!("{}", altered.join(";\n"));
    run(&conn, &altered);
    assert_eq!(
        rows(&conn, "values hydro.wds_form_fn(21)", &[])[0][0].as_deref(),
        Some("42")
    );
    let sourced = forms
        .routine_def(
            Folder::Functions,
            HYDRO,
            "MAX(HYDRO.LEVEL_CM)",
            &read_all(&conn, &forms.routine_reads(HYDRO, "MAX(HYDRO.LEVEL_CM)")),
            q,
        )
        .unwrap();
    println!("{}", sourced.source);
    assert!(
        sourced.source.contains("SOURCE SYSIBM.MAX("),
        "{}",
        sourced.source
    );
    run(&conn, std::slice::from_ref(&sourced.source));

    let sequence = SequenceDef {
        schema: HYDRO.into(),
        name: "WDS_FORM_SEQ".into(),
        data_type: "BIGINT".into(),
        start: "10".into(),
        increment: "5".into(),
        cache: "0".into(),
        ..SequenceDef::default()
    };
    run(&conn, &forms.create_sequence(&sequence, q));
    let read = forms
        .sequence_def(
            HYDRO,
            "WDS_FORM_SEQ",
            &read_all(&conn, &forms.sequence_reads(HYDRO, "WDS_FORM_SEQ")),
        )
        .unwrap();
    assert_eq!(
        (
            read.start.as_str(),
            read.increment.as_str(),
            read.cache.as_str()
        ),
        ("10", "5", "0")
    );
    let mut changed = read.clone();
    changed.increment = "7".into();
    changed.cycle = true;
    changed.restart = "100".into();
    run(&conn, &forms.alter_sequence(&read, &changed, q).unwrap());
    assert_eq!(
        rows(&conn, "values next value for hydro.wds_form_seq", &[])[0][0].as_deref(),
        Some("100")
    );

    let alias = SynonymDef {
        schema: HYDRO.into(),
        name: "WDS_FORM_ALIAS".into(),
        target: vec![HYDRO.into(), "WDS_FORM_SEQ".into()],
        kind: "SEQUENCE".into(),
        ..SynonymDef::default()
    };
    run(&conn, &forms.create_synonym(&alias, q));
    let read = forms
        .synonym_def(
            HYDRO,
            "WDS_FORM_ALIAS",
            &read_all(&conn, &forms.synonym_reads(HYDRO, "WDS_FORM_ALIAS")),
        )
        .unwrap();
    assert_eq!(read.kind, "SEQUENCE");
    let mut renamed = read.clone();
    renamed.name = "WDS_FORM_ALIAS2".into();
    run(&conn, &forms.alter_synonym(&read, &renamed, q));
    let aliased = object(Folder::Synonyms, "WDS_FORM_ALIAS2", "");
    let dropped = script(&conn, &aliased, Verb::Drop, &options(true));
    assert_eq!(dropped, ["DROP ALIAS HYDRO.WDS_FORM_ALIAS2 FOR SEQUENCE"]);
    run(&conn, &dropped);

    let index = IndexDef {
        schema: HYDRO.into(),
        name: "WDS_FORM_IX".into(),
        table: "ALERTS".into(),
        columns: vec![IndexColumn {
            name: "RAISED_AT".into(),
            expression: false,
            descending: true,
        }],
        comment: "Newest first".into(),
        options: [
            ("disallow_reverse_scans", "1"),
            ("pctfree", "20"),
            ("level2_pctfree", "15"),
            ("minpctused", "10"),
            ("page_split", "HIGH"),
            ("compress", "YES"),
            ("collect_statistics", "1"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect(),
        ..IndexDef::default()
    };
    let made = forms.create_index(&index, q);
    println!("{}", made.join(";\n"));
    run(&conn, &made);
    let read = forms
        .index_def(
            HYDRO,
            "ALERTS",
            "WDS_FORM_IX",
            &read_all(&conn, &forms.index_reads(HYDRO, "ALERTS", "WDS_FORM_IX")),
        )
        .unwrap();
    assert!(read.columns[0].descending && read.comment == "Newest first");
    let mut options = index.options.clone();
    options.remove("collect_statistics");
    assert_eq!(read.options, options);
    let mut renamed = read.clone();
    renamed.name = "WDS_FORM_IX2".into();
    renamed.options.remove("compress");
    run(&conn, &forms.alter_index(&read, &renamed, "", q));
    let read = forms
        .index_def(
            HYDRO,
            "ALERTS",
            "WDS_FORM_IX2",
            &read_all(&conn, &forms.index_reads(HYDRO, "ALERTS", "WDS_FORM_IX2")),
        )
        .unwrap();
    assert!(!read.options.contains_key("compress"), "{:?}", read.options);

    for sql in [
        "drop index hydro.wds_form_ix2",
        "drop sequence hydro.wds_form_seq",
        "drop function hydro.wds_form_fn",
        "drop trigger hydro.wds_form_trg",
        "drop view hydro.wds_form_view2",
    ] {
        conn.execute(sql, None).unwrap();
    }
}

/// Users and roles get database authorities, roles and object privileges;
/// a dropped user has none left.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn creates_alters_and_drops_users_and_roles() {
    use wds_catalog::accounts::ObjectGrant;
    use wds_catalog::table::Privilege;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect();
    let accounts = DB2.accounts().unwrap();
    let q = Quote::Needed;
    let _ = conn.execute(&accounts.drop("WDS_FORM_USER", false), None);
    let _ = conn.execute(&accounts.drop("WDS_FORM_ROLE", true), None);
    let read = |name: &str, role: bool| {
        accounts.account_def(name, role, &read_all(&conn, &accounts.reads(name)))
    };

    let mut role = accounts.new_account(true);
    role.name = "WDS_FORM_ROLE".into();
    role.roles = vec!["HYDRO_READERS".into()];
    role.system.insert("CREATETAB".into(), false);
    let made = accounts.create(&role, q);
    println!("{}", made.join(";\n"));
    run(&conn, &made);
    let again = read("WDS_FORM_ROLE", true);
    assert_eq!(
        (again.roles.clone(), again.system.clone()),
        (role.roles.clone(), role.system.clone())
    );

    let mut user = accounts.new_account(false);
    user.name = "WDS_FORM_USER".into();
    user.roles = vec!["WDS_FORM_ROLE".into()];
    user.system.insert("DBADM".into(), false);
    run(&conn, &accounts.create(&user, q));
    let again = read("WDS_FORM_USER", false);
    assert_eq!(again.roles, ["WDS_FORM_ROLE"]);
    assert_eq!(
        again.system.keys().collect::<Vec<_>>(),
        ["CONNECT", "DBADM"],
        "DBADM without data access and access control"
    );
    let users = labels(&children(
        &conn,
        &Node::Roles {
            db: None,
            logins: true,
        },
    ));
    assert!(users.contains(&"WDS_FORM_USER".to_owned()), "{users:?}");

    let mut changed = again.clone();
    changed.system.remove("DBADM");
    changed.system.insert("LOAD".into(), false);
    changed.roles.clear();
    run(&conn, &accounts.alter(&again, &changed, q));
    let again = read("WDS_FORM_USER", false);
    assert!(again.roles.is_empty());
    assert_eq!(again.system.keys().collect::<Vec<_>>(), ["CONNECT", "LOAD"]);

    let kind = Folder::Tables;
    let rows = read_all(&conn, &accounts.object_reads("WDS_FORM_USER", HYDRO, kind));
    let old = accounts.object_grants(&rows);
    assert!(
        old.iter()
            .any(|g| g.object == "RIVERS" && g.privileges.is_empty())
    );
    let mut new: Vec<ObjectGrant> = old.clone();
    let rivers = new.iter_mut().find(|g| g.object == "RIVERS").unwrap();
    rivers.privileges.insert(Privilege::Select, true);
    rivers.privileges.insert(Privilege::Update, false);
    let granted = accounts.alter_objects("WDS_FORM_USER", HYDRO, kind, &old, &new, q);
    println!("{granted:?}");
    run(&conn, &granted);
    let rows = read_all(&conn, &accounts.object_reads("WDS_FORM_USER", HYDRO, kind));
    let read_back = accounts.object_grants(&rows);
    let rivers = read_back.iter().find(|g| g.object == "RIVERS").unwrap();
    assert_eq!(rivers.privileges.get(&Privilege::Select), Some(&true));
    assert_eq!(rivers.privileges.get(&Privilege::Update), Some(&false));
    let functions = Folder::Functions;
    let rows = read_all(
        &conn,
        &accounts.object_reads("WDS_FORM_USER", HYDRO, functions),
    );
    let current = accounts.object_grants(&rows);
    let executes = |on: bool| -> Vec<ObjectGrant> {
        let mut grants = current.clone();
        let cm_to_m = grants
            .iter_mut()
            .find(|g| g.object == "CM_TO_M(DECIMAL)")
            .unwrap();
        cm_to_m.privileges.remove(&Privilege::Execute);
        if on {
            cm_to_m.privileges.insert(Privilege::Execute, false);
        }
        grants
    };
    let (with, without) = (executes(true), executes(false));
    run(
        &conn,
        &accounts.alter_objects("WDS_FORM_USER", HYDRO, functions, &current, &with, q),
    );

    run(&conn, &[accounts.drop("WDS_FORM_USER", false)]);
    let gone = read("WDS_FORM_USER", false);
    assert!(gone.system.is_empty() && gone.roles.is_empty(), "{gone:?}");
    let left = rows_of_tabauth(&conn, "WDS_FORM_USER");
    assert_eq!(left, 0, "table privileges revoked");
    let revoked = accounts.alter_objects("WDS_FORM_USER", HYDRO, functions, &with, &without, q);
    assert!(revoked[0].ends_with(" RESTRICT"), "{revoked:?}");
    run(&conn, &revoked);
    run(&conn, &[accounts.drop("WDS_FORM_ROLE", true)]);
}

fn rows_of_tabauth(conn: &Connection, grantee: &str) -> usize {
    rows(
        conn,
        "select 1 from syscat.tabauth where grantee = ?",
        &[grantee],
    )
    .len()
}
