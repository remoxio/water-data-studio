//! Walks the SQL Server object tree of the test VM, running every catalog
//! query. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test mssql -- --ignored --nocapture

mod common;

use std::env;

use wds_catalog::{Child, Dialect, Expand, Folder, Kind, Node};

const DIALECT: Dialect = Dialect::SqlServer;
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

/// The tests change the sample database, so they take turns.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn connect(db: &str) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: format!(
            "jdbc:sqlserver://{host}:1433;databaseName={db};encrypt=true;trustServerCertificate=true"
        ),
        user: Some("sa".into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn children(conn: &Connection, node: &Node) -> Vec<Child> {
    match DIALECT.expand(node) {
        Expand::Fixed(children) => children,
        Expand::Query(query) => {
            let params: Vec<&str> = query.params.iter().map(String::as_str).collect();
            let table = conn
                .query(query.sql, &params)
                .unwrap_or_else(|err| panic!("{node:?}: {err}"));
            query.children.list(node, &table.rows)
        }
    }
}

fn labels(children: &[Child]) -> Vec<String> {
    children.iter().map(|c| DIALECT.label(&c.node)).collect()
}

/// Expands `node` and everything below it, checking that nodes counted as
/// empty list nothing.
fn walk(conn: &Connection, node: &Node, depth: usize, out: &mut Vec<String>) {
    for child in children(conn, node) {
        out.push(format!(
            "{}{}",
            "  ".repeat(depth),
            DIALECT.label(&child.node)
        ));
        if child.empty {
            assert!(
                child.node.is_leaf() || children(conn, &child.node).is_empty(),
                "{:?} is counted empty",
                child.node
            );
        } else if !child.node.is_leaf() {
            walk(conn, &child.node, depth + 1, out);
        }
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_server() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("master");
    assert_eq!(
        labels(&children(&conn, &Node::Server)),
        ["Databases", "Snapshots", "Management", "Security"]
    );
    let databases = labels(&children(&conn, &Node::Databases));
    println!("databases: {databases:?}");
    assert!(databases.contains(&"waterdata".to_owned()));
    assert!(!children(&conn, &Node::ProcessInfo).is_empty());
    for roles in children(&conn, &Node::Security) {
        let listed = labels(&children(&conn, &roles.node));
        println!("Security/{}: {listed:?}", roles.node.label());
        assert!(!listed.is_empty());
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sample_database_fills_every_folder() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let db = Node::Database {
        db: "waterdata".into(),
    };
    let folders = children(&conn, &db);
    assert_eq!(
        labels(&folders),
        [
            "Tables",
            "Views",
            "Synonyms",
            "Sequences",
            "Constraints",
            "Indexes",
            "Triggers",
            "Stored Procedures",
            "User Defined Functions",
            "User Defined Data Types",
            "Assemblies",
            "XML Schema Collections",
            "Defaults",
            "Rules",
            "Users",
            "Roles",
            "Schemas",
            "Asymmetric Keys",
            "Certificates",
            "Symmetric Keys",
            "Database Audit Specifications",
        ]
    );
    let mut listed = std::collections::HashMap::new();
    for folder in &folders {
        let objects = children(&conn, &folder.node);
        let names = labels(&objects);
        println!("{}: {names:?}", DIALECT.label(&folder.node));
        assert!(!folder.empty, "{:?} expands", folder.node);
        listed.insert(DIALECT.label(&folder.node), (objects, names));
    }
    // The sample has no assemblies.
    for label in [
        "Tables",
        "Views",
        "Synonyms",
        "Sequences",
        "Constraints",
        "Indexes",
        "Triggers",
        "Stored Procedures",
        "User Defined Functions",
        "User Defined Data Types",
        "Defaults",
        "Rules",
        "Users",
        "Roles",
        "Schemas",
        "XML Schema Collections",
        "Asymmetric Keys",
        "Certificates",
        "Symmetric Keys",
        "Database Audit Specifications",
    ] {
        assert!(!listed[label].0.is_empty(), "{label} is empty");
    }
    let first = |label: &str| listed[label].1[0].clone();
    assert_eq!(first("Tables"), "System Tables");
    assert_eq!(first("Views"), "System Views");
    assert_eq!(first("Indexes"), "System Indexes");
    assert_eq!(first("Triggers"), "Database Triggers");
    assert_eq!(first("Stored Procedures"), "System Stored Procedures");
    assert_eq!(first("User Defined Functions"), "System Functions");
    assert!(listed["Tables"].1.contains(&"hydro.stations".to_owned()));
    assert!(
        listed["Tables"]
            .1
            .contains(&"history.stations_history".to_owned())
    );
    assert!(
        listed["Triggers"]
            .1
            .contains(&"measurement_alert [hydro.measurements]".to_owned())
    );
    assert!(listed["Schemas"].1.contains(&"hydro".to_owned()));
    assert!(listed["Schemas"].0.iter().all(|c| c.empty));
    assert!(listed["Roles"].1.contains(&"db_owner".to_owned()));

    let system = |label: &str| {
        let folder = &listed[label].0[0];
        let objects = labels(&children(&conn, &folder.node));
        println!("{}: {} objects", DIALECT.label(&folder.node), objects.len());
        objects
    };
    assert!(system("Tables").contains(&"sys.sysschobjs".to_owned()));
    assert!(system("Views").contains(&"INFORMATION_SCHEMA.TABLES".to_owned()));
    assert!(system("Indexes").iter().any(|l| l.starts_with("cl [sys.")));
    assert_eq!(system("Triggers"), ["waterdata_schema_changes"]);
    assert!(!system("Stored Procedures").is_empty());
    assert!(!system("User Defined Functions").is_empty());
}

/// Every table of the sample with its columns, constraints, indexes,
/// triggers, dependencies and their key columns.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_sample_tables() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let tables = Node::Folder {
        db: "waterdata".into(),
        schema: "dbo".into(),
        folder: Folder::Tables,
    };
    let mut out = Vec::new();
    walk(&conn, &tables, 0, &mut out);
    println!("{}", out.join("\n"));
    let text = out.join("\n");
    assert!(text.contains("code (station_code)"), "alias types");
    assert!(
        !out.iter()
            .any(|line| line.contains("graph_id_") && line.contains("(bigint)")),
        "hidden columns"
    );
    assert!(
        text.contains("hydro.stations"),
        "foreign keys in dependencies"
    );

    let indexes = Node::Folder {
        db: "waterdata".into(),
        schema: "dbo".into(),
        folder: Folder::Indexes,
    };
    let alerts_open = children(&conn, &indexes)
        .into_iter()
        .find(|c| c.node.label() == "alerts_open [hydro.alerts]")
        .expect("alerts_open is listed");
    let columns = children(&conn, &alerts_open.node);
    assert_eq!(labels(&columns), ["Columns"]);
    assert_eq!(
        labels(&children(&conn, &columns[0].node)),
        ["station_id (ASC)"]
    );

    let referenced_by = Node::ReferencedBy {
        db: "waterdata".into(),
        schema: "hydro".into(),
        table: "measurements".into(),
    };
    let dependents = children(&conn, &referenced_by);
    println!("measurements is used by {:?}", labels(&dependents));
    assert!(dependents.iter().any(|c| matches!(
        c.node,
        Node::Item {
            kind: Kind::Synonym,
            ..
        }
    )));
    assert!(dependents.iter().any(|c| matches!(
        c.node,
        Node::Item {
            kind: Kind::View,
            ..
        }
    )));
}

fn rows(conn: &Connection, sql: &str, params: &[&str]) -> Vec<wds_catalog::Row> {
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

/// Empties and drops the schema; temporal tables lose their versioning first.
fn drop_schema(conn: &Connection, schema: &str) {
    let sql = format!(
        "declare @sql nvarchar(max) = N'';
select @sql += N'alter table ' + quotename(schema_name(schema_id)) + N'.' + quotename(name)
  + N' set (system_versioning = off);' from sys.tables
where schema_name(schema_id) = N'{schema}' and temporal_type = 2;
exec (@sql);
set @sql = N'';
select @sql += N'alter table ' + quotename(schema_name(t.schema_id)) + N'.' + quotename(t.name)
  + N' drop constraint ' + quotename(f.name) + N';'
from sys.foreign_keys f join sys.tables t on t.object_id = f.parent_object_id
where schema_name(t.schema_id) = N'{schema}';
exec (@sql);
set @sql = N'';
select @sql += N'drop table ' + quotename(schema_name(schema_id)) + N'.' + quotename(name) + N';'
from sys.tables where schema_name(schema_id) = N'{schema}'
  and name not like N'MSSQL[_]DroppedLedger%';
exec (@sql);
if schema_id(N'{schema}') is not null
  and not exists (select 1 from sys.objects where schema_id = schema_id(N'{schema}'))
  exec (N'drop schema {schema}');"
    );
    run(conn, &[sql]);
}

/// CREATE (Full) of every sample table, run into a schema of its own.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_and_recreates_every_table() {
    use wds_catalog::Quote;
    use wds_catalog::mssql::{script, table};
    use wds_catalog::scripts::ScriptOptions;
    const COPY: &str = "wds_copy";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    drop_schema(&conn, COPY);
    // A dropped ledger table of an earlier run keeps the schema.
    run(
        &conn,
        &[format!(
            "if schema_id(N'{COPY}') is null exec (N'create schema {COPY}')"
        )],
    );
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let tables = Node::Folder {
        db: "waterdata".into(),
        schema: "hydro".into(),
        folder: Folder::Tables,
    };
    for child in children(&conn, &tables) {
        let Node::Object { schema, name, .. } = &child.node else {
            continue;
        };
        if schema != "hydro" {
            continue;
        }
        let read = |sql| rows(&conn, sql, &["hydro", name]);
        let mut def = table::table_def(
            "hydro",
            name,
            &read(table::TABLE),
            &read(table::COLUMNS),
            &read(table::CONSTRAINTS),
            &read(table::GRANTS),
        );
        let index_rows = rows(&conn, table::INDEXES, &["hydro", name, ""]);
        let key_rows = rows(&conn, table::INDEX_KEYS, &["hydro", name, ""]);
        let mut extras = script::Extras {
            indexes: table::indexes(COPY, name, &index_rows, &key_rows),
            triggers: vec![],
        };
        def.schema = COPY.into();
        def.storage_parameters = def.storage_parameters.replace(
            "HISTORY_TABLE = history.",
            &format!("HISTORY_TABLE = {COPY}."),
        );
        for index in &mut extras.indexes {
            index.def.schema = COPY.into();
        }
        let statements = script::create(&def, &o, Some(&extras), &[]);
        println!("{}", wds_catalog::script(&statements, "GO"));
        // The sample's database DDL trigger rules out memory-optimized tables;
        // a dropped ledger table stays, and nothing removes it.
        if !def.storage_parameters.contains("MEMORY_OPTIMIZED")
            && !def.storage_parameters.contains("LEDGER")
        {
            run(&conn, &statements);
        }
        for verb in [script::select(&def, &o), script::insert(&def, &o)] {
            assert!(verb.contains(&format!("{COPY}.")), "{verb}");
        }
    }
    let copied = rows(
        &conn,
        "select count(*) from sys.tables where schema_name(schema_id) = ?",
        &[COPY],
    );
    println!("copied {:?}", copied[0][0]);
    drop_schema(&conn, COPY);
}

/// Every script of every view, index and constraint of the sample, through
/// the dialect as the app runs it.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_every_object() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: true,
        format_select: false,
    };
    let mut scripted = 0;
    for folder in [
        Folder::Tables,
        Folder::Views,
        Folder::Indexes,
        Folder::SystemIndexes,
        Folder::Constraints,
        Folder::DatabaseTriggers,
        Folder::Procedures,
        Folder::Functions,
    ] {
        let node = Node::Folder {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder,
        };
        for child in children(&conn, &node) {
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
                folder: Some(folder),
                schema: schema.clone(),
                name: name.clone(),
                table: table.clone(),
            };
            for &verb in scripts.scripted(Some(folder)) {
                let rows: Vec<Vec<wds_catalog::Row>> = scripts
                    .reads(&object, verb, &o)
                    .iter()
                    .map(|(sql, params)| {
                        let params: Vec<&str> = params.iter().map(String::as_str).collect();
                        rows(&conn, sql, &params)
                    })
                    .collect();
                let statements = scripts
                    .script(&object, verb, &rows, &o)
                    .unwrap_or_else(|err| panic!("{object:?} {verb:?}: {err}"));
                common::says_what_it_does(verb, &statements);
                if verb != wds_catalog::scripts::Verb::Grant
                    && verb != wds_catalog::scripts::Verb::Revoke
                {
                    assert!(!statements.is_empty(), "{object:?} {verb:?}");
                }
                scripted += 1;
            }
        }
    }
    println!("{scripted} scripts");
    let view = Scripted {
        folder: Some(Folder::Views),
        schema: "hydro".into(),
        name: "open_alerts".into(),
        table: String::new(),
    };
    let alter = wds_catalog::scripts::Verb::Alter;
    let rows: Vec<Vec<wds_catalog::Row>> = scripts
        .reads(&view, alter, &o)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let statements = scripts.script(&view, alter, &rows, &o).unwrap();
    println!("{}", statements[0]);
    assert!(statements[0].to_lowercase().contains("alter view"));
    // Running the ALTER VIEW leaves the view as it was.
    run(&conn, &statements[..1]);

    let procedure = Scripted {
        folder: Some(Folder::Procedures),
        schema: "hydro".into(),
        name: "acknowledge_alerts".into(),
        table: String::new(),
    };
    let script = |verb| {
        let read: Vec<Vec<wds_catalog::Row>> = scripts
            .reads(&procedure, verb, &o)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                self::rows(&conn, sql, &params)
            })
            .collect();
        scripts.script(&procedure, verb, &read, &o).unwrap()
    };
    let created = script(wds_catalog::scripts::Verb::Create);
    assert!(
        created[0].contains("CREATE PROCEDURE hydro.acknowledge_alerts"),
        "{}",
        created[0]
    );
    let altered = script(alter);
    assert!(
        altered[0].contains("ALTER PROCEDURE hydro.acknowledge_alerts"),
        "{}",
        altered[0]
    );
    // As the view's, the ALTER changes nothing.
    run(&conn, &altered);
    let dropped = script(wds_catalog::scripts::Verb::Drop);
    assert_eq!(dropped, ["DROP PROCEDURE hydro.acknowledge_alerts"]);
}

/// What the forms run: CREATE, ALTER and DROP of a table, its index and a
/// view, and column grants, each read back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn forms_create_alter_and_drop() {
    use std::collections::BTreeMap;
    use wds_catalog::Quote;
    use wds_catalog::index::{IndexColumn, IndexDef};
    use wds_catalog::table::{
        ColumnDef, ColumnGrant, ConstraintDef, ConstraintKind, Grant, Privilege, TableDef,
    };
    const SCHEMA: &str = "wds_form_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    let load = |name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .table_reads(SCHEMA, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.table_def(SCHEMA, name, &rows)
    };
    drop_schema(&conn, SCHEMA);
    run(&conn, &[forms.create_schema(SCHEMA, quote)]);

    let column = |name: &str, data_type: &str| ColumnDef {
        name: name.into(),
        data_type: data_type.into(),
        ..Default::default()
    };
    let def = TableDef {
        schema: SCHEMA.into(),
        name: "gauges".into(),
        columns: vec![
            ColumnDef {
                default: "IDENTITY(1, 1)".into(),
                ..column("id", "int")
            },
            ColumnDef {
                length: "10".into(),
                default: "N'none'".into(),
                default_name: "gauges_code_default".into(),
                comment: "Gauge code".into(),
                ..column("code", "nvarchar")
            },
            ColumnDef {
                precision: "7".into(),
                scale: "1".into(),
                nullable: true,
                ..column("level", "decimal")
            },
            ColumnDef {
                nullable: true,
                ..column("station_id", "int")
            },
        ],
        constraints: vec![
            ConstraintDef {
                name: "gauges_pk".into(),
                kind: ConstraintKind::PrimaryKey,
                columns: vec!["id".into()],
                index_type: "CLUSTERED".into(),
                ..Default::default()
            },
            ConstraintDef {
                name: "gauges_level_check".into(),
                kind: ConstraintKind::Check,
                check: "level >= 0".into(),
                ..Default::default()
            },
        ],
        comment: "Water gauges".into(),
        ..Default::default()
    };
    let created = forms.create_table(&def, quote);
    println!("{}", wds_catalog::script(&created, "GO"));
    run(&conn, &created);
    let loaded = load("gauges");
    assert_eq!(loaded.comment, "Water gauges");
    // An IDENTITY typed as the default reads back as the column's identity.
    assert_eq!(loaded.columns[0].default, "");
    assert_eq!(
        loaded.columns[0].identity,
        Some(wds_catalog::table::Identity {
            seed: "1".into(),
            increment: "1".into(),
            not_for_replication: false,
        })
    );
    assert_eq!(loaded.columns[1].default, "N'none'");
    assert_eq!(loaded.columns[1].comment, "Gauge code");
    assert_eq!(loaded.constraints.len(), 2);
    assert!(forms.alter_table(&loaded, &loaded, quote).is_empty());

    let mut new = loaded.clone();
    new.name = "water_gauges".into();
    new.columns[1].name = "gauge_code".into();
    new.columns[1].length = "12".into();
    new.columns[1].comment = "The gauge's code".into();
    new.columns.push(ColumnDef {
        nullable: true,
        ..column("note", "nvarchar")
    });
    new.columns.last_mut().unwrap().length = "200".into();
    new.constraints.retain(|c| c.kind != ConstraintKind::Check);
    new.constraints.push(ConstraintDef {
        name: "water_gauges_station_fk".into(),
        kind: ConstraintKind::ForeignKey,
        columns: vec!["station_id".into()],
        ref_schema: "hydro".into(),
        ref_table: "stations".into(),
        ref_columns: vec!["station_id".into()],
        on_delete: "SET NULL".into(),
        ..Default::default()
    });
    new.comment = "Gauges on rivers".into();
    new.grants = vec![Grant {
        grantee: "analyst".into(),
        privileges: [(Privilege::Select, false), (Privilege::Update, true)].into(),
    }];
    let altered = forms.alter_table(&loaded, &new, quote);
    println!("{}", wds_catalog::script(&altered, "GO"));
    run(&conn, &altered);
    let reloaded = load("water_gauges");
    assert_eq!(reloaded.comment, "Gauges on rivers");
    assert_eq!(reloaded.columns[1].name, "gauge_code");
    assert_eq!(reloaded.columns[1].length, "12");
    assert_eq!(reloaded.columns[1].default, "N'none'");
    assert_eq!(reloaded.columns[1].comment, "The gauge's code");
    assert_eq!(reloaded.columns.len(), 5);
    let fk = reloaded
        .constraints
        .iter()
        .find(|c| c.kind == ConstraintKind::ForeignKey)
        .expect("foreign key");
    assert_eq!(fk.on_delete, "SET NULL");
    assert!(
        !reloaded
            .constraints
            .iter()
            .any(|c| c.kind == ConstraintKind::Check)
    );
    assert_eq!(reloaded.grants, new.grants);
    assert!(forms.alter_table(&reloaded, &reloaded, quote).is_empty());

    // An index: created, renamed, moved and commented, dropped.
    let index = IndexDef {
        schema: SCHEMA.into(),
        name: "gauges_code".into(),
        table: "water_gauges".into(),
        method: "NONCLUSTERED".into(),
        columns: vec![IndexColumn {
            name: "gauge_code".into(),
            expression: false,
            descending: true,
        }],
        include: vec!["level".into()],
        predicate: "level > 0".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_index(&index, quote));
    let index_rows = |name: &str| -> Vec<Vec<wds_catalog::Row>> {
        forms
            .index_reads(SCHEMA, "water_gauges", name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect()
    };
    let loaded_index = forms
        .index_def(
            SCHEMA,
            "water_gauges",
            "gauges_code",
            &index_rows("gauges_code"),
        )
        .expect("index");
    assert_eq!(loaded_index.include, ["level"]);
    assert!(loaded_index.columns[0].descending);
    assert_eq!(loaded_index.predicate, "[level]>(0)");
    let mut renamed = loaded_index.clone();
    renamed.name = "water_gauges_code".into();
    renamed.comment = "By code".into();
    let statements = forms.alter_index(&loaded_index, &renamed, "PRIMARY", quote);
    println!("{}", wds_catalog::script(&statements, "GO"));
    run(&conn, &statements);
    let after = forms
        .index_def(
            SCHEMA,
            "water_gauges",
            "water_gauges_code",
            &index_rows("water_gauges_code"),
        )
        .expect("renamed index");
    assert_eq!(after.comment, "By code");
    run(
        &conn,
        &[forms.drop_index(SCHEMA, "water_gauges", "water_gauges_code", quote)],
    );

    // Column grants, to a role without table grants, which would cover them.
    let granted = vec![ColumnGrant {
        column: "level".into(),
        privileges: BTreeMap::from([(Privilege::Select, false), (Privilege::Update, true)]),
    }];
    let statements = forms.alter_column_grants(
        SCHEMA,
        "water_gauges",
        "hydro_readers",
        &[],
        &granted,
        quote,
    );
    println!("{}", wds_catalog::script(&statements, "GO"));
    run(&conn, &statements);
    let read = rows(
        &conn,
        forms.column_grants(),
        &[SCHEMA, "water_gauges", "hydro_readers"],
    );
    assert_eq!(forms.column_grant_list(&read), granted);
    let revoked = forms.alter_column_grants(
        SCHEMA,
        "water_gauges",
        "hydro_readers",
        &granted,
        &[],
        quote,
    );
    run(&conn, &revoked);
    assert!(
        rows(
            &conn,
            forms.column_grants(),
            &[SCHEMA, "water_gauges", "hydro_readers"]
        )
        .is_empty()
    );

    // A view: created, altered, renamed, commented, dropped.
    let created = forms.create_view(
        SCHEMA,
        "high",
        "AS\nSELECT id, level FROM wds_form_test.water_gauges WHERE level > 100",
        "Above 100",
        false,
        quote,
    );
    run(&conn, &created);
    let view_rows = |name: &str| -> Vec<Vec<wds_catalog::Row>> {
        forms
            .view_reads(SCHEMA, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect()
    };
    let view = forms
        .view_def(SCHEMA, "high", &view_rows("high"), quote)
        .expect("view");
    assert_eq!(view.comment, "Above 100");
    let mut changed = view.clone();
    changed.source = view.source.replace("100", "200");
    changed.name = "very_high".into();
    changed.comment = "Above 200".into();
    let statements = forms.alter_view(&view, &changed, quote);
    println!("{}", wds_catalog::script(&statements, "GO"));
    run(&conn, &statements);
    let altered = forms
        .view_def(SCHEMA, "very_high", &view_rows("very_high"), quote)
        .expect("renamed view");
    assert!(altered.source.contains("200"));
    // The text keeps the old name; the form shows the new one.
    assert!(
        altered
            .source
            .starts_with(&format!("ALTER VIEW {SCHEMA}.very_high")),
        "{}",
        altered.source
    );
    assert_eq!(altered.comment, "Above 200");
    run(&conn, &[forms.drop_view(SCHEMA, "very_high", false, quote)]);

    run(&conn, &[forms.drop_table(SCHEMA, "water_gauges", quote)]);
    let left = rows(
        &conn,
        "select name from sys.tables where schema_id = schema_id(?)",
        &[SCHEMA],
    );
    assert!(left.is_empty(), "{left:?}");

    drop_schema(&conn, SCHEMA);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn completion_lists() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let queries = DIALECT.completion();
    let keywords = rows(&conn, queries.keywords, &[]);
    assert!(
        keywords
            .iter()
            .any(|row| row[0].as_deref() == Some("SELECT"))
    );
    let schemas = rows(&conn, queries.schemas, &[]);
    assert!(schemas.iter().any(|row| row[0].as_deref() == Some("hydro")));
    let objects = rows(&conn, queries.objects, &["hydro"; 2]);
    let names: Vec<String> = objects
        .iter()
        .map(|row| {
            format!(
                "{} {}",
                row[0].clone().unwrap_or_default(),
                row[1].clone().unwrap_or_default()
            )
        })
        .collect();
    println!("{names:?}");
    for expected in [
        "stations table",
        "latest_levels view",
        "readings synonym",
        "station_code type",
    ] {
        assert!(names.contains(&expected.to_owned()), "{expected}");
    }
    let columns = rows(&conn, queries.columns, &["hydro", "stations"]);
    assert_eq!(columns[2][1].as_deref(), Some("nvarchar(100)"));
    let system = rows(&conn, queries.objects, &["sys"; 2]);
    assert!(system.iter().any(|row| row[0].as_deref() == Some("tables")));
}

/// With Quote Identifier Always every name is bracketed, types too.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_with_brackets() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Always,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let object = Scripted {
        folder: Some(Folder::Tables),
        schema: "history".into(),
        name: "stations_history".into(),
        table: String::new(),
    };
    let read: Vec<Vec<wds_catalog::Row>> = scripts
        .reads(&object, Verb::CreateFull, &o)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let statements = scripts
        .script(&object, Verb::CreateFull, &read, &o)
        .expect("scripts");
    let text = wds_catalog::script(&statements, "GO");
    println!("{text}");
    for expected in [
        "CREATE TABLE [history].[stations_history] (",
        "[code]                [hydro].[station_code] NOT NULL,",
        "[equipment]           xml(DOCUMENT [hydro].[station_equipment]) NULL,",
        "TEXTIMAGE_ON [PRIMARY]",
        "ON [history].[stations_history]([valid_to], [valid_from])\n    WITH (DATA_COMPRESSION = PAGE)",
    ] {
        assert!(text.contains(expected), "{expected}");
    }

    // The script recreates the table as it is, compression and xml schema
    // collection included.
    const COPY: &str = "wds_brackets";
    drop_schema(&conn, COPY);
    run(&conn, &[format!("CREATE SCHEMA [{COPY}]")]);
    let copied: Vec<String> = statements
        .iter()
        .map(|sql| {
            sql.replace(
                "[history].[stations_history]",
                &format!("[{COPY}].[stations_history]"),
            )
        })
        .collect();
    run(&conn, &copied);
    let facts = |schema: &str| {
        rows(
            &conn,
            "select p.data_compression_desc, schema_name(x.schema_id) + '.' + x.name
from sys.partitions p
join sys.columns c on c.object_id = p.object_id and c.name = 'equipment'
join sys.xml_schema_collections x on x.xml_collection_id = c.xml_collection_id
where p.object_id = object_id(quotename(?) + '.stations_history') and p.index_id = 1",
            &[schema],
        )
    };
    assert_eq!(facts(COPY), facts("history"));
    assert!(!facts(COPY).is_empty());
    drop_schema(&conn, COPY);
}

/// Triggers through the forms: created from the new body, read back,
/// changed, renamed and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn creates_alters_and_drops_triggers() {
    use wds_catalog::forms::TriggerDef;
    use wds_catalog::{Kind, Quote};
    const SCHEMA: &str = "wds_trigger_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Always;
    drop_schema(&conn, SCHEMA);
    run(
        &conn,
        &[
            format!("CREATE SCHEMA {SCHEMA}"),
            format!("CREATE TABLE {SCHEMA}.gauges (id int, level decimal(9, 2))"),
        ],
    );
    let load = |name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .trigger_reads(Kind::Trigger, SCHEMA, "gauges", name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.trigger_def(Kind::Trigger, SCHEMA, "gauges", name, &rows, quote)
    };
    let def = TriggerDef {
        schema: SCHEMA.into(),
        table: "gauges".into(),
        name: "first".into(),
        body: forms.new_trigger_body(Kind::Trigger, SCHEMA, "gauges", quote),
    };
    run(&conn, &[forms.create_trigger(Kind::Trigger, &def, quote)]);
    let created = load("first").expect("created");
    // Alter edits the whole ALTER TRIGGER.
    assert_eq!(
        created.body,
        format!("ALTER TRIGGER [{SCHEMA}].[first] {}", def.body)
    );

    let changed = TriggerDef {
        body: created.body.replace("INSERT, UPDATE, DELETE", "INSERT"),
        ..created.clone()
    };
    run(
        &conn,
        &forms.alter_trigger(Kind::Trigger, &created, &changed, quote),
    );
    let altered = load("first").expect("altered");
    assert_eq!(altered.body, changed.body);

    let renamed = TriggerDef {
        name: "second".into(),
        ..altered.clone()
    };
    run(
        &conn,
        &forms.alter_trigger(Kind::Trigger, &altered, &renamed, quote),
    );
    assert_eq!(load("first"), None);
    assert_eq!(
        load("second").expect("renamed").body,
        altered.body.replace("[first]", "[second]")
    );

    let triggers = Node::Folder {
        db: "waterdata".into(),
        schema: "dbo".into(),
        folder: Folder::Triggers,
    };
    assert!(labels(&children(&conn, &triggers)).contains(&format!("second [{SCHEMA}.gauges]")));

    run(
        &conn,
        &[forms.drop_trigger(Kind::Trigger, SCHEMA, "gauges", "second", quote)],
    );
    assert_eq!(load("second"), None);
    drop_schema(&conn, SCHEMA);
}

/// CREATE (Full) writes a trigger's opening the script's way and keeps the
/// rest as its author wrote it.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_triggers_with_their_opening_rewritten() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let object = Scripted {
        folder: Some(Folder::Tables),
        schema: "hydro".into(),
        name: "maintenance_windows".into(),
        table: String::new(),
    };
    for (quote, opening) in [
        (
            Quote::Always,
            "CREATE TRIGGER [hydro].[maintenance_no_overlap] ON [hydro].[maintenance_windows]\nafter insert, update\nas\nbegin",
        ),
        (
            Quote::Needed,
            "CREATE TRIGGER hydro.maintenance_no_overlap ON hydro.maintenance_windows\nafter insert, update",
        ),
    ] {
        let o = ScriptOptions {
            quote,
            qualify: true,
            indent: 4,
            drop_first: false,
            conditional_drop: false,
            grants: false,
            format_select: false,
        };
        let read: Vec<Vec<wds_catalog::Row>> = scripts
            .reads(&object, Verb::CreateFull, &o)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        let statements = scripts
            .script(&object, Verb::CreateFull, &read, &o)
            .expect("scripts");
        let trigger = statements
            .iter()
            .find(|sql| sql.contains("maintenance_no_overlap"))
            .expect("the trigger is scripted");
        println!("{trigger}");
        assert!(trigger.starts_with(opening), "{trigger}");
        assert!(
            trigger.ends_with("must not overlap.', 1;\nend;"),
            "{trigger}"
        );
    }
}

/// Alter View opens with ALTER VIEW and the view's name the script's way;
/// the rest is the view as written.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn alter_view_source_opens_with_alter_view() {
    use wds_catalog::Quote;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let rows: Vec<Vec<wds_catalog::Row>> = forms
        .view_reads("hydro", "active_stations")
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let view = forms
        .view_def("hydro", "active_stations", &rows, Quote::Always)
        .expect("view");
    assert_eq!(
        view.source,
        "ALTER VIEW [hydro].[active_stations]\n\
         as\n\
         select station_id, code, name, river_id, status, warning_level_cm, alarm_level_cm\n\
         from hydro.stations\n\
         where status = 'active'\n\
         with check option;"
    );
    // Running it leaves the view as it was.
    run(&conn, std::slice::from_ref(&view.source));
}

/// A database trigger scripts as CREATE, its opening the script's way and
/// the rest as written, and as DROP … ON DATABASE.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_database_triggers() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Always,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let object = Scripted {
        folder: Some(Folder::DatabaseTriggers),
        schema: String::new(),
        name: "waterdata_schema_changes".into(),
        table: String::new(),
    };
    let script = |verb: Verb| {
        let read: Vec<Vec<wds_catalog::Row>> = scripts
            .reads(&object, verb, &o)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        scripts.script(&object, verb, &read, &o).expect("scripts")
    };
    let create = script(Verb::Create);
    println!("{}", create[0]);
    assert!(
        create[0].starts_with(
            "CREATE TRIGGER [waterdata_schema_changes] on database\nfor ddl_database_level_events\nas"
        ),
        "{}",
        create[0]
    );
    assert_eq!(
        script(Verb::Drop),
        ["DROP TRIGGER [waterdata_schema_changes] ON DATABASE"]
    );
}

/// Check Syntax compiles without making anything, reports errors, and
/// leaves the connection running statements again.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn checks_syntax_without_making_anything() {
    use wds_catalog::forms::SyntaxCheck;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let Some(SyntaxCheck::Around(before, after)) = DIALECT.forms().syntax_check() else {
        panic!("SQL Server checks between two statements");
    };
    let check = |sql: &str| {
        conn.begin().unwrap();
        conn.execute(before, None).unwrap();
        let checked = conn.execute(sql, None);
        conn.execute(after, None).unwrap();
        conn.rollback().unwrap();
        checked
    };
    let trigger = "CREATE TRIGGER hydro.wds_check ON hydro.stations AFTER INSERT AS BEGIN SET NOCOUNT ON; END";
    check(trigger).expect("a good trigger checks");
    let exists = "select 1 from sys.triggers where name = 'wds_check'";
    assert!(rows(&conn, exists, &[]).is_empty(), "nothing is made");
    let err = check(&trigger.replace("BEGIN", "BEGN")).expect_err("a bad one fails");
    println!("{err}");
    assert_eq!(
        rows(&conn, "select 1", &[]).len(),
        1,
        "statements run again"
    );
}

/// Every column of the sample, as the table form loads it, has only the
/// length, precision and scale its type takes: the form drops the others.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sample_columns_take_their_modifiers() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let tables = children(
        &conn,
        &Node::Folder {
            db: "waterdata".into(),
            schema: "dbo".into(),
            folder: Folder::Tables,
        },
    );
    let mut checked = 0;
    for table in tables {
        let Node::Object { schema, name, .. } = &table.node else {
            continue;
        };
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .table_reads(schema, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        for column in forms.table_def(schema, name, &rows).columns {
            let takes = forms.type_modifiers(&column.data_type);
            let what = format!("{schema}.{name}.{} {}", column.name, column.data_type);
            assert!(
                column.length.is_empty() || takes.length,
                "{what} ({})",
                column.length
            );
            assert!(
                column.precision.is_empty() || takes.precision,
                "{what} p {}",
                column.precision
            );
            assert!(
                column.scale.is_empty() || takes.scale,
                "{what} s {}",
                column.scale
            );
            checked += 1;
        }
    }
    println!("{checked} columns");
    assert!(checked > 20);
}

/// Collation, IDENTITY with its options and ROWGUIDCOL: created, read back,
/// altered and scripted again unchanged.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn columns_keep_collation_identity_and_rowguidcol() {
    use wds_catalog::Quote;
    use wds_catalog::table::{ColumnDef, Identity, TableDef};
    const SCHEMA: &str = "wds_column_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    drop_schema(&conn, SCHEMA);
    run(&conn, &[format!("CREATE SCHEMA {SCHEMA}")]);
    let load = |name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .table_reads(SCHEMA, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.table_def(SCHEMA, name, &rows)
    };
    let column = |name: &str, data_type: &str| ColumnDef {
        name: name.into(),
        data_type: data_type.into(),
        nullable: true,
        ..Default::default()
    };
    let def = TableDef {
        schema: SCHEMA.into(),
        name: "tagged".into(),
        columns: vec![
            ColumnDef {
                nullable: false,
                identity: Some(Identity {
                    seed: "100".into(),
                    increment: "5".into(),
                    not_for_replication: true,
                }),
                ..column("id", "int")
            },
            ColumnDef {
                nullable: false,
                row_guid: true,
                default: "newid()".into(),
                ..column("guid", "uniqueidentifier")
            },
            ColumnDef {
                length: "20".into(),
                collation: "Latin1_General_CS_AS".into(),
                ..column("code", "varchar")
            },
            ColumnDef {
                rule: "hydro.level_cm_rule".into(),
                extended_properties: vec![("Unit".into(), "cm".into())],
                ..column("level", "int")
            },
            ColumnDef {
                length: "50".into(),
                bound_default: "hydro.no_note".into(),
                ..column("remark", "nvarchar")
            },
        ],
        ..Default::default()
    };
    let created = forms.create_table(&def, quote);
    println!("{}", wds_catalog::script(&created, "GO"));
    run(&conn, &created);
    let loaded = load("tagged");
    let by_name = |def: &TableDef, name: &str| {
        def.columns
            .iter()
            .find(|c| c.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name}"))
    };
    assert_eq!(by_name(&loaded, "id").identity, def.columns[0].identity);
    assert!(by_name(&loaded, "guid").row_guid);
    assert_eq!(by_name(&loaded, "code").collation, "Latin1_General_CS_AS");
    assert_eq!(by_name(&loaded, "level").rule, "hydro.level_cm_rule");
    assert_eq!(by_name(&loaded, "remark").bound_default, "hydro.no_note");
    assert_eq!(
        by_name(&loaded, "level").extended_properties,
        [("Unit".to_owned(), "cm".to_owned())]
    );
    assert!(forms.alter_table(&loaded, &loaded, quote).is_empty());

    // A rename, a new length and turned-off options; the collation stays.
    let mut changed = loaded.clone();
    for c in &mut changed.columns {
        match c.name.as_str() {
            "id" => c.identity.as_mut().unwrap().not_for_replication = false,
            "guid" => c.row_guid = false,
            "remark" => c.bound_default.clear(),
            "level" => {
                c.rule.clear();
                c.extended_properties = vec![
                    ("Source".into(), "gauge".into()),
                    ("Unit".into(), "mm".into()),
                ];
            }
            _ => c.length = "30".into(),
        }
    }
    let altered = forms.alter_table(&loaded, &changed, quote);
    println!("{}", wds_catalog::script(&altered, "GO"));
    run(&conn, &altered);
    let reloaded = load("tagged");
    assert!(
        !by_name(&reloaded, "id")
            .identity
            .unwrap()
            .not_for_replication
    );
    assert!(!by_name(&reloaded, "guid").row_guid);
    let code = by_name(&reloaded, "code");
    assert_eq!(
        (code.length.as_str(), code.collation.as_str()),
        ("30", "Latin1_General_CS_AS")
    );
    assert_eq!(by_name(&reloaded, "remark").bound_default, "");
    let level = by_name(&reloaded, "level");
    assert_eq!(level.rule, "");
    assert_eq!(
        level.extended_properties,
        by_name(&changed, "level").extended_properties
    );

    // The CREATE script makes the same table again.
    let o = wds_catalog::scripts::ScriptOptions {
        quote,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    // The copy lets the server name its default: the table's has that name.
    let mut copy = TableDef {
        name: "tagged_copy".into(),
        constraints: Vec::new(),
        ..reloaded.clone()
    };
    for c in &mut copy.columns {
        c.default_name.clear();
        if c.name == "level" {
            c.rule = "hydro.level_cm_rule".into();
        }
    }
    let full = wds_catalog::mssql::script::Extras::default();
    let script = wds_catalog::mssql::script::create(&copy, &o, Some(&full), &[]);
    println!("{}", wds_catalog::script(&script, "GO"));
    run(&conn, &script);
    let copied = load("tagged_copy");
    for (a, b) in reloaded.columns.iter().zip(&copied.columns) {
        assert_eq!(
            (
                &a.identity,
                a.row_guid,
                &a.collation,
                &a.extended_properties
            ),
            (
                &b.identity,
                b.row_guid,
                &b.collation,
                &b.extended_properties
            ),
            "{}",
            a.name
        );
    }
    assert_eq!(by_name(&copied, "level").rule, "hydro.level_cm_rule");
    drop_schema(&conn, SCHEMA);
}

/// A view's extended properties: added with the view, read back, changed
/// and dropped with Alter.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn views_keep_extended_properties() {
    use wds_catalog::Quote;
    const SCHEMA: &str = "wds_view_property_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    // A run that failed may have left the view.
    let _ = conn.execute(&format!("DROP VIEW IF EXISTS {SCHEMA}.levels"), None);
    drop_schema(&conn, SCHEMA);
    run(&conn, &[format!("CREATE SCHEMA {SCHEMA}")]);
    let property = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    let first = vec![property("Owner", "hydrology"), property("Unit", "cm")];
    let mut created =
        forms.create_view(SCHEMA, "levels", "AS\nSELECT 1 AS level", "", false, quote);
    created.extend(forms.extended_property_changes("VIEW", SCHEMA, "levels", &[], &first));
    run(&conn, &created);
    let load = || {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .view_reads(SCHEMA, "levels")
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms
            .view_def(SCHEMA, "levels", &rows, quote)
            .expect("view")
    };
    assert_eq!(load().extended_properties, first);
    let second = vec![property("Unit", "mm"), property("Source", "gauge")];
    run(
        &conn,
        &forms.extended_property_changes("VIEW", SCHEMA, "levels", &first, &second),
    );
    let mut after = load().extended_properties;
    after.sort();
    assert_eq!(after, [property("Source", "gauge"), property("Unit", "mm")]);
    run(&conn, &[forms.drop_view(SCHEMA, "levels", false, quote)]);
    drop_schema(&conn, SCHEMA);
}

/// The sample's `maintenance_windows.note` is bound to `hydro.no_note`:
/// read as the column's bound default, not its default, and scripted.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn bound_defaults_are_read_and_scripted() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let table: Vec<Vec<wds_catalog::Row>> = forms
        .table_reads("hydro", "maintenance_windows")
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let def = forms.table_def("hydro", "maintenance_windows", &table);
    let note = def.columns.iter().find(|c| c.name == "note").expect("note");
    assert_eq!(
        (note.bound_default.as_str(), note.default.as_str()),
        ("hydro.no_note", "")
    );
    // A rule bound to the column's type is not the column's own.
    assert!(def.columns.iter().all(|c| c.rule.is_empty()));

    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Always,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let object = Scripted {
        folder: Some(Folder::Tables),
        schema: "hydro".into(),
        name: "maintenance_windows".into(),
        table: String::new(),
    };
    let read: Vec<Vec<wds_catalog::Row>> = scripts
        .reads(&object, Verb::CreateFull, &o)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let statements = scripts
        .script(&object, Verb::CreateFull, &read, &o)
        .unwrap();
    assert!(
        statements.contains(
            &"EXEC sp_bindefault N'[hydro].[no_note]', N'[hydro].[maintenance_windows].[note]'"
                .to_owned()
        ),
        "{statements:#?}"
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn database_properties_fill_their_pages() {
    let properties = DIALECT.forms().database_pages("master", "waterdata");
    let conn = connect(&properties.run_in);
    let reads = &properties.reads;
    assert_eq!(properties.pages.len(), reads.len());
    for (page, (sql, _)) in properties.pages.iter().zip(reads) {
        let rows = rows(&conn, sql, &[]);
        assert!(
            !rows.is_empty() || page.title == "Extended Properties",
            "{}",
            page.title
        );
        for row in &rows {
            assert_eq!(row.len(), page.content.columns(), "{}: {row:?}", page.title);
        }
    }

    let general = rows(&conn, reads[0].0, &[]);
    assert_eq!(general[0][0].as_deref(), Some("waterdata"));
    let files = rows(&conn, reads[1].0, &[]);
    let primary = files
        .iter()
        .find(|row| row[0].as_deref() == Some("waterdata"));
    assert_eq!(
        primary.map(|row| (row[4].as_deref(), row[7].as_deref())),
        Some((Some("PRIMARY"), Some("ROWS")))
    );
    let filegroups = rows(&conn, reads[3].0, &[]);
    assert!(
        filegroups
            .iter()
            .any(|row| row[1].as_deref() == Some("Memory-optimized"))
    );
    let page = |title: &str| properties.pages.iter().position(|page| page.title == title);
    let privileges = rows(&conn, reads[page("Privileges").unwrap()].0, &[]);
    assert!(
        privileges
            .iter()
            .any(|row| row[1].as_deref() == Some("CONNECT"))
    );
    let largest = rows(&conn, reads[page("Largest Tables").unwrap()].0, &[]);
    assert_eq!(largest[0][1].as_deref(), Some("measurements"));
}

/// Script Object of every table trigger of the sample: CREATE (after a DROP
/// IF EXISTS), ALTER and DROP run, in a transaction rolled back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_triggers() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: true,
        conditional_drop: true,
        grants: false,
        format_select: false,
    };
    let node = Node::Folder {
        db: "waterdata".into(),
        schema: "hydro".into(),
        folder: Folder::Triggers,
    };
    let mut scripted = 0;
    conn.begin().unwrap();
    for child in children(&conn, &node) {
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
            folder: Some(Folder::Triggers),
            schema: schema.clone(),
            name: name.clone(),
            table: table.clone(),
        };
        for verb in [Verb::Create, Verb::Alter, Verb::Drop] {
            let rows: Vec<Vec<wds_catalog::Row>> = scripts
                .reads(&object, verb, &o)
                .iter()
                .map(|(sql, params)| {
                    let params: Vec<&str> = params.iter().map(String::as_str).collect();
                    rows(&conn, sql, &params)
                })
                .collect();
            let statements = scripts
                .script(&object, verb, &rows, &o)
                .unwrap_or_else(|err| panic!("{object:?} {verb:?}: {err}"));
            if verb == Verb::Alter {
                assert!(statements[0].contains("ALTER TRIGGER"), "{}", statements[0]);
            }
            run(&conn, &statements);
            scripted += 1;
        }
    }
    conn.rollback().unwrap();
    assert!(scripted >= 15, "{scripted} scripts");
}

/// Procedures and functions through the forms: created from the new source
/// with extended properties, read back, altered, renamed, granted and
/// dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn procedures_and_functions_through_the_forms() {
    use std::collections::BTreeMap;
    use wds_catalog::Quote;
    use wds_catalog::forms::RoutineDef;
    use wds_catalog::table::{Grant, Privilege};
    const SCHEMA: &str = "wds_routine_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    // A run that failed may have left them.
    for (kind, name) in [
        ("PROCEDURE", "touch"),
        ("PROCEDURE", "touched"),
        ("FUNCTION", "twice"),
        ("FUNCTION", "numbers"),
    ] {
        let _ = conn.execute(&format!("DROP {kind} IF EXISTS {SCHEMA}.{name}"), None);
    }
    drop_schema(&conn, SCHEMA);
    run(&conn, &[format!("CREATE SCHEMA {SCHEMA}")]);
    let load = |folder: Folder, name: &str| -> Result<RoutineDef, String> {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .routine_reads(SCHEMA, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.routine_def(folder, SCHEMA, name, &rows, quote)
    };
    let property = |name: &str, value: &str| (name.to_owned(), value.to_owned());

    let source = forms.new_routine_source(Folder::Procedures).unwrap();
    let mut created = forms.create_routine(Folder::Procedures, SCHEMA, "touch", source, quote);
    let first = vec![
        property("MS_Description", "Touches"),
        property("Unit", "cm"),
    ];
    created.extend(forms.extended_property_changes("PROCEDURE", SCHEMA, "touch", &[], &first));
    run(&conn, &created);
    let touch = load(Folder::Procedures, "touch").expect("created");
    println!("{}", touch.source);
    assert!(
        touch
            .source
            .starts_with(&format!("ALTER PROCEDURE {SCHEMA}.touch")),
        "{}",
        touch.source
    );
    assert_eq!(touch.privileges[0], Privilege::Execute);
    assert_eq!(touch.extended_properties, first);

    let second = vec![
        property("MS_Description", "Touched"),
        property("Source", "gauge"),
    ];
    let grants = vec![Grant {
        grantee: "analyst".into(),
        privileges: BTreeMap::from([(Privilege::Execute, false)]),
    }];
    let changed = RoutineDef {
        name: "touched".into(),
        source: touch
            .source
            .replace("SET NOCOUNT ON;", "SELECT @value AS value;"),
        grants: grants.clone(),
        extended_properties: second.clone(),
        ..touch.clone()
    };
    let mut altered = forms.alter_routine(&touch, &changed, quote);
    altered.extend(forms.extended_property_changes(
        "PROCEDURE",
        SCHEMA,
        "touched",
        &touch.extended_properties,
        &second,
    ));
    run(&conn, &altered);
    assert!(load(Folder::Procedures, "touch").is_err());
    let touched = load(Folder::Procedures, "touched").expect("renamed");
    assert!(
        touched
            .source
            .starts_with(&format!("ALTER PROCEDURE {SCHEMA}.touched"))
    );
    assert!(
        touched.source.contains("SELECT @value AS value;"),
        "{}",
        touched.source
    );
    assert_eq!(touched.grants, grants);
    let mut properties = touched.extended_properties.clone();
    properties.sort();
    assert_eq!(
        properties,
        [
            property("MS_Description", "Touched"),
            property("Source", "gauge")
        ]
    );
    assert!(forms.alter_routine(&touched, &touched, quote).is_empty());

    let source = forms.new_routine_source(Folder::Functions).unwrap();
    run(
        &conn,
        &forms.create_routine(Folder::Functions, SCHEMA, "twice", source, quote),
    );
    let twice = load(Folder::Functions, "twice").expect("scalar");
    assert!(
        twice
            .source
            .starts_with(&format!("ALTER FUNCTION {SCHEMA}.twice (@value int)"))
    );
    assert_eq!(twice.privileges[0], Privilege::Execute);
    let table = "(@n int)\nRETURNS TABLE\nAS\nRETURN SELECT @n AS n";
    run(
        &conn,
        &forms.create_routine(Folder::Functions, SCHEMA, "numbers", table, quote),
    );
    let numbers = load(Folder::Functions, "numbers").expect("table-valued");
    assert_eq!(numbers.privileges[0], Privilege::Select);
    let granted = RoutineDef {
        grants: vec![Grant {
            grantee: "analyst".into(),
            privileges: BTreeMap::from([(Privilege::Select, true)]),
        }],
        ..numbers.clone()
    };
    run(&conn, &forms.alter_routine(&numbers, &granted, quote));
    assert_eq!(
        load(Folder::Functions, "numbers").unwrap().grants,
        granted.grants
    );

    run(
        &conn,
        &[
            forms.drop_routine(Folder::Procedures, SCHEMA, "touched", quote),
            forms.drop_routine(Folder::Functions, SCHEMA, "twice", quote),
            forms.drop_routine(Folder::Functions, SCHEMA, "numbers", quote),
        ],
    );
    assert!(load(Folder::Functions, "twice").is_err());
    drop_schema(&conn, SCHEMA);
}

/// A view expands like a table: its columns, what it reads under
/// Dependencies, its indexes and triggers.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn views_list_their_parts() {
    let conn = connect("waterdata");
    let view = Node::Object {
        db: "waterdata".into(),
        schema: "hydro".into(),
        folder: Folder::Views,
        name: "open_alerts".into(),
        table: String::new(),
    };
    let parts = children(&conn, &view);
    assert_eq!(
        labels(&parts),
        ["Columns", "Dependencies", "Indexes", "Triggers"]
    );
    let dependencies = labels(&children(&conn, &parts[1].node));
    println!("{dependencies:?}");
    assert_eq!(dependencies[0], "Referenced By");
    for table in ["hydro.alerts", "hydro.stations"] {
        assert!(dependencies.contains(&table.to_owned()), "{dependencies:?}");
    }
}

/// Sequences through the forms: the sample's read back; one created with no
/// cache and a description, restarted, given a cache, renamed, granted, and
/// dropped. Its type and start cannot change.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sequences_through_the_forms() {
    use std::collections::BTreeMap;
    use wds_catalog::Quote;
    use wds_catalog::forms::SequenceDef;
    use wds_catalog::table::{Grant, Privilege};
    const SCHEMA: &str = "wds_sequence_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    let load = |schema: &str, name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .sequence_reads(schema, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.sequence_def(schema, name, &rows)
    };
    let sample = load("hydro", "alert_number_seq").expect("sample sequence");
    println!("{sample:?}");
    assert_eq!(
        (sample.data_type.as_str(), sample.start.as_str()),
        ("int", "1000")
    );

    run(
        &conn,
        &[
            format!("drop sequence if exists {SCHEMA}.gauge_seq"),
            format!("drop sequence if exists {SCHEMA}.gauge_no_seq"),
        ],
    );
    drop_schema(&conn, SCHEMA);
    run(&conn, &[forms.create_schema(SCHEMA, quote)]);
    let def = SequenceDef {
        schema: SCHEMA.into(),
        name: "gauge_seq".into(),
        data_type: "bigint".into(),
        start: "10".into(),
        increment: "10".into(),
        minimum: "10".into(),
        maximum: "100000".into(),
        cache: "0".into(),
        extended_properties: vec![("MS_Description".into(), "Gauge numbers".into())],
        ..Default::default()
    };
    run(&conn, &forms.create_sequence(&def, quote));
    let created = load(SCHEMA, "gauge_seq").expect("created");
    println!("{created:?}");
    assert_eq!(created.cache, "0");
    assert_eq!(created.maximum, "100000");
    assert_eq!(created.extended_properties, def.extended_properties);

    let changed = SequenceDef {
        name: "gauge_no_seq".into(),
        increment: "1".into(),
        maximum: String::new(),
        cache: "50".into(),
        restart: "500".into(),
        cycle: true,
        extended_properties: Vec::new(),
        grants: vec![Grant {
            grantee: "analyst".into(),
            privileges: BTreeMap::from([(Privilege::Update, false)]),
        }],
        ..created.clone()
    };
    let statements = forms.alter_sequence(&created, &changed, quote).unwrap();
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(SCHEMA, "gauge_seq"), None);
    let altered = load(SCHEMA, "gauge_no_seq").expect("renamed");
    println!("{altered:?}");
    assert_eq!(altered.cache, "50");
    assert_eq!(altered.maximum, "9223372036854775807");
    assert!(altered.cycle);
    assert!(altered.extended_properties.is_empty());
    assert!(altered.grants.iter().any(|g| g.grantee == "analyst"));
    let next = rows(
        &conn,
        &format!("select cast(next value for {SCHEMA}.gauge_no_seq as nvarchar(20))"),
        &[],
    );
    assert_eq!(next[0][0].as_deref(), Some("500"));
    assert!(
        forms
            .alter_sequence(&altered, &altered, quote)
            .unwrap()
            .is_empty()
    );
    let retyped = SequenceDef {
        data_type: "int".into(),
        ..altered.clone()
    };
    assert!(forms.alter_sequence(&altered, &retyped, quote).is_err());

    run(&conn, &[forms.drop_sequence(SCHEMA, "gauge_no_seq", quote)]);
    assert_eq!(load(SCHEMA, "gauge_no_seq"), None);
    drop_schema(&conn, SCHEMA);
}

/// Every Script Object of the sample's sequence: CREATE run as a copy and
/// dropped, ALTER run as it is. A system view reads back for its
/// properties.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_sequences_and_system_views() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let script = |folder: Folder, schema: &str, name: &str, verb: Verb| {
        let object = Scripted {
            folder: Some(folder),
            schema: schema.into(),
            name: name.into(),
            table: String::new(),
        };
        let rows: Vec<Vec<wds_catalog::Row>> = scripts
            .reads(&object, verb, &o)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        scripts
            .script(&object, verb, &rows, &o)
            .unwrap_or_else(|err| panic!("{schema}.{name} {verb:?}: {err}"))
    };
    run(
        &conn,
        &["drop sequence if exists hydro.alert_number_seq_copy".into()],
    );
    for &verb in scripts.scripted(Some(Folder::Sequences)) {
        let statements = script(Folder::Sequences, "hydro", "alert_number_seq", verb);
        println!("{verb:?}: {statements:?}");
        common::says_what_it_does(verb, &statements);
        match verb {
            Verb::Create => {
                let copy: Vec<String> = statements
                    .iter()
                    .map(|s| s.replace("alert_number_seq", "alert_number_seq_copy"))
                    .collect();
                run(&conn, &copy);
                run(&conn, &["drop sequence hydro.alert_number_seq_copy".into()]);
            }
            Verb::Alter => run(&conn, &statements),
            Verb::Drop => assert_eq!(statements, ["DROP SEQUENCE hydro.alert_number_seq"]),
            _ => {}
        }
    }
    let forms = DIALECT.forms();
    let reads: Vec<Vec<wds_catalog::Row>> = forms
        .view_reads("sys", "tables")
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    assert!(
        forms
            .view_def("sys", "tables", &reads, Quote::Needed)
            .is_some(),
        "a system view's properties"
    );
}

/// The server's own objects, as in ADS: listed, scripted, made again from
/// their scripts, and what their menus run.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn server_objects_list_script_and_run() {
    use wds_catalog::Quote;
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("master");
    let server = |folder| Node::Folder {
        db: String::new(),
        schema: String::new(),
        folder,
    };
    assert_eq!(
        labels(&children(&conn, &Node::Server)),
        ["Databases", "Snapshots", "Management", "Security"]
    );
    assert_eq!(
        labels(&children(&conn, &Node::Management)),
        [
            "Backup Devices",
            "Server Triggers",
            "SQL Server Agent Logs",
            "SQL Server Logs",
            "Current Activity",
            "SQL Server Agent"
        ]
    );
    assert_eq!(
        labels(&children(&conn, &Node::Security)),
        [
            "Linked Servers",
            "Logins",
            "Remote Servers",
            "Server Audits",
            "Server Roles"
        ]
    );
    assert_eq!(
        labels(&children(&conn, &server(Folder::Agent))),
        ["Alerts", "Jobs", "Operators"]
    );
    let logs = children(&conn, &server(Folder::ServerLogs));
    assert!(
        labels(&logs)[0].starts_with("Archive #0 - "),
        "{:?}",
        labels(&logs)
    );
    let entries = children(&conn, &logs[0].node);
    assert!(entries.len() > 10, "the log has its lines");
    assert!(labels(&entries).iter().all(|l| !l.contains('\n')));
    let audits = labels(&children(&conn, &server(Folder::ServerAudits)));
    assert_eq!(audits, ["Server Audit Specifications", "waterdata_audit"]);

    // Some to script that the sample has none of.
    let _ = conn.execute(
        "exec master.dbo.sp_dropdevice @logicalname = N'wds_device'",
        None,
    );
    let _ = conn.execute("exec msdb.dbo.sp_delete_alert @name = N'wds_alert'", None);
    let _ = conn.execute(
        "exec msdb.dbo.sp_delete_operator @name = N'wds_operator'",
        None,
    );
    run(
        &conn,
        &[
            "exec master.dbo.sp_addumpdevice @devtype = N'disk', @logicalname = N'wds_device', @physicalname = N'/var/opt/mssql/data/wds_device.bak'".into(),
            "exec msdb.dbo.sp_add_operator @name = N'wds_operator', @enabled = 1, @email_address = N'ops@example.com'".into(),
            "exec msdb.dbo.sp_add_alert @name = N'wds_alert', @severity = 17, @enabled = 0".into(),
        ],
    );

    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let script = |folder, name: &str, verb| {
        let object = Scripted {
            folder: Some(folder),
            schema: String::new(),
            name: name.into(),
            table: String::new(),
        };
        let read: Vec<Vec<wds_catalog::Row>> = scripts
            .reads(&object, verb, &o)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        scripts
            .script(&object, verb, &read, &o)
            .unwrap_or_else(|err| panic!("{folder:?} {name}: {err}"))
    };
    // Each made again from its script, which then reads the same.
    for (folder, name) in [
        (Folder::ServerTriggers, "waterdata_login_changes"),
        (Folder::LinkedServers, "WATERDATA_LOOPBACK"),
        (Folder::Jobs, "waterdata - refresh daily summary"),
        (Folder::BackupDevices, "wds_device"),
        (Folder::AgentOperators, "wds_operator"),
        (Folder::AgentAlerts, "wds_alert"),
    ] {
        let created = script(folder, name, Verb::Create);
        println!("{}", created.join("\n"));
        run(&conn, &script(folder, name, Verb::Drop));
        run(&conn, &created);
        assert_eq!(
            script(folder, name, Verb::Create),
            created,
            "{folder:?} {name}"
        );
    }
    // An audit goes with its specification.
    let spec = script(
        Folder::ServerAuditSpecifications,
        "waterdata_failed_logins",
        Verb::Create,
    );
    let audit = script(Folder::ServerAudits, "waterdata_audit", Verb::Create);
    println!("{}\n{}", audit.join("\n"), spec.join("\n"));
    run(
        &conn,
        &script(
            Folder::ServerAuditSpecifications,
            "waterdata_failed_logins",
            Verb::Drop,
        ),
    );
    run(
        &conn,
        &script(Folder::ServerAudits, "waterdata_audit", Verb::Drop),
    );
    run(&conn, &audit);
    run(&conn, &spec);
    assert_eq!(
        script(Folder::ServerAudits, "waterdata_audit", Verb::Create),
        audit
    );
    assert_eq!(
        script(
            Folder::ServerAuditSpecifications,
            "waterdata_failed_logins",
            Verb::Create
        ),
        spec
    );
    let local = script(
        Folder::RemoteServers,
        &rows(&conn, "select @@servername", &[])[0][0]
            .clone()
            .unwrap(),
        Verb::Create,
    );
    assert!(local[0].contains("@local = 'local'"), "{local:?}");

    // What the menus run.
    let command = |folder, name: &str, label: &str| {
        let object = Scripted {
            folder: Some(folder),
            schema: String::new(),
            name: name.into(),
            table: String::new(),
        };
        let command = scripts
            .commands(folder)
            .iter()
            .find(|c| c.label == label)
            .unwrap_or_else(|| panic!("{folder:?} has {label}"));
        scripts.command(&object, command, Quote::Needed)
    };
    run(
        &conn,
        &[command(
            Folder::ServerTriggers,
            "waterdata_login_changes",
            "Disable",
        )],
    );
    let disabled = rows(
        &conn,
        "select is_disabled from sys.server_triggers where name = 'waterdata_login_changes'",
        &[],
    );
    assert_eq!(disabled[0][0].as_deref(), Some("1"));
    run(
        &conn,
        &[command(
            Folder::ServerTriggers,
            "waterdata_login_changes",
            "Enable",
        )],
    );
    run(
        &conn,
        &[command(
            Folder::Jobs,
            "waterdata - refresh daily summary",
            "Disable",
        )],
    );
    let job = rows(
        &conn,
        "select enabled from msdb.dbo.sysjobs where name = 'waterdata - refresh daily summary'",
        &[],
    );
    assert_eq!(job[0][0].as_deref(), Some("0"));
    run(
        &conn,
        &[command(
            Folder::Jobs,
            "waterdata - refresh daily summary",
            "Enable",
        )],
    );
    let history = command(
        Folder::Jobs,
        "waterdata - refresh daily summary",
        "View Job History",
    );
    rows(&conn, &history, &[]);
    for (folder, name) in [
        (Folder::BackupDevices, "wds_device"),
        (Folder::AgentAlerts, "wds_alert"),
        (Folder::AgentOperators, "wds_operator"),
    ] {
        run(&conn, &[command(folder, name, "Drop")]);
    }
}

/// A login and a server role made, altered and dropped from master, and a
/// user and a role of waterdata with permissions on its objects.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn accounts_create_alter_and_drop() {
    use wds_catalog::accounts::{AccountDef, ObjectGrant};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = wds_catalog::Quote::Needed;
    let server = DIALECT.accounts().expect("server accounts");
    let database = DIALECT.database_accounts().expect("database accounts");
    assert_eq!(server.home_database(), Some("master"));
    let master = connect("master");
    let waterdata = connect("waterdata");
    let read =
        |conn: &Connection, reads: &[(&'static str, Vec<String>)]| -> Vec<Vec<wds_catalog::Row>> {
            reads
                .iter()
                .map(|(sql, params)| {
                    let params: Vec<&str> = params.iter().map(String::as_str).collect();
                    rows(conn, sql, &params)
                })
                .collect()
        };
    run(
        &waterdata,
        &[
            "drop user if exists wds_gauge_user".into(),
            "drop role if exists wds_gauge_drole".into(),
        ],
    );
    run(
        &master,
        &[
            "if suser_id('wds_gauge_login') is not null drop login wds_gauge_login".into(),
            "if exists (select 1 from sys.server_principals where name = 'wds_gauge_srole') drop server role wds_gauge_srole".into(),
        ],
    );

    let lists = read(&master, &server.lists());
    assert!(
        lists[0]
            .iter()
            .any(|r| r[0].as_deref() == Some("dbcreator"))
    );
    assert!(
        lists[2]
            .iter()
            .any(|r| r[0].as_deref() == Some("VIEW SERVER STATE"))
    );
    let mut role = server.new_account(true);
    role.name = "wds_gauge_srole".into();
    run(&master, &server.create(&role, quote));

    let mut login = server.new_account(false);
    login.name = "wds_gauge_login".into();
    login.password = "Gauge_2026_x".into();
    login
        .settings
        .insert("default_database".into(), "waterdata".into());
    login.roles = vec!["dbcreator".into(), "wds_gauge_srole".into()];
    login.system.insert("VIEW SERVER STATE".into(), false);
    let statements = server.create(&login, quote);
    println!("{statements:?}");
    run(&master, &statements);
    let load = |account: &str, role| {
        server.account_def(account, role, &read(&master, &server.reads(account)))
    };
    let made = load("wds_gauge_login", false);
    println!("{made:?}");
    assert_eq!(made.roles, ["dbcreator", "wds_gauge_srole"]);
    assert_eq!(made.settings["default_database"], "waterdata");
    assert_eq!(
        made.settings.get("check_policy").map(String::as_str),
        Some("1")
    );
    assert_eq!(made.system.get("VIEW SERVER STATE"), Some(&false));

    let changed = AccountDef {
        roles: vec!["wds_gauge_srole".into()],
        settings: [
            ("default_database".into(), "master".into()),
            ("default_language".into(), "us_english".into()),
            ("disabled".into(), "1".into()),
        ]
        .into(),
        system: made
            .system
            .keys()
            .map(|p| (p.clone(), p == "VIEW SERVER STATE"))
            .collect(),
        ..made.clone()
    };
    let statements = server.alter(&made, &changed, quote);
    println!("{statements:?}");
    run(&master, &statements);
    let altered = load("wds_gauge_login", false);
    assert_eq!(altered.roles, changed.roles);
    assert_eq!(altered.settings, changed.settings);
    assert_eq!(altered.system, changed.system);
    assert!(server.alter(&altered, &altered, quote).is_empty());

    // The database's own.
    let lists = read(&waterdata, &database.lists());
    assert!(lists[1].iter().any(|r| r[0].as_deref() == Some("hydro")));
    assert!(
        lists[3]
            .iter()
            .any(|r| r[0].as_deref() == Some("wds_gauge_login"))
    );
    let mut drole = database.new_account(true);
    drole.name = "wds_gauge_drole".into();
    drole.roles = vec!["db_datareader".into()];
    run(&waterdata, &database.create(&drole, quote));
    let mut user = database.new_account(false);
    user.name = "wds_gauge_user".into();
    user.settings
        .insert("login".into(), "wds_gauge_login".into());
    user.settings
        .insert("default_schema".into(), "hydro".into());
    user.roles = vec!["wds_gauge_drole".into()];
    user.system.insert("CREATE VIEW".into(), true);
    let statements = database.create(&user, quote);
    println!("{statements:?}");
    run(&waterdata, &statements);
    let dload = |account: &str, role| {
        database.account_def(account, role, &read(&waterdata, &database.reads(account)))
    };
    let made = dload("wds_gauge_user", false);
    println!("{made:?}");
    assert_eq!(made.settings["login"], "wds_gauge_login");
    assert_eq!(made.settings["default_schema"], "hydro");
    assert_eq!(made.roles, ["wds_gauge_drole"]);
    assert_eq!(made.system.get("CREATE VIEW"), Some(&true));
    assert_eq!(made.system.get("CONNECT"), Some(&false));
    assert_eq!(dload("wds_gauge_drole", true).roles, ["db_datareader"]);

    let changed = AccountDef {
        settings: [
            ("login".into(), "wds_gauge_login".into()),
            ("default_schema".into(), "dbo".into()),
        ]
        .into(),
        roles: Vec::new(),
        ..made.clone()
    };
    run(&waterdata, &database.alter(&made, &changed, quote));
    let altered = dload("wds_gauge_user", false);
    assert_eq!(altered.settings, changed.settings);
    assert!(altered.roles.is_empty());

    for kind in database.object_kinds() {
        let objects = |account: &str| {
            database.object_grants(&read(
                &waterdata,
                &database.object_reads(account, "hydro", *kind),
            ))
        };
        let before = objects("wds_gauge_user");
        let Some(first) = before.first() else {
            println!("no {kind:?} in hydro");
            continue;
        };
        let privilege = database.object_privileges(*kind)[0];
        let granted = vec![ObjectGrant {
            object: first.object.clone(),
            privileges: [(privilege, false)].into(),
        }];
        let statements =
            database.alter_objects("wds_gauge_user", "hydro", *kind, &before, &granted, quote);
        println!("{statements:?}");
        run(&waterdata, &statements);
        let after = objects("wds_gauge_user");
        let now = after
            .iter()
            .find(|g| g.object == first.object)
            .expect("listed");
        assert_eq!(now.privileges, granted[0].privileges, "{kind:?}");
        run(
            &waterdata,
            &database.alter_objects("wds_gauge_user", "hydro", *kind, &after, &[], quote),
        );
    }
    run(
        &waterdata,
        &[
            database.drop("wds_gauge_user", false),
            database.drop("wds_gauge_drole", true),
        ],
    );
    run(
        &master,
        &[
            server.drop("wds_gauge_login", false),
            server.drop("wds_gauge_srole", true),
        ],
    );
    assert!(
        rows(
            &master,
            "select 1 from sys.server_principals where name like 'wds_gauge%'",
            &[]
        )
        .is_empty()
    );
}

/// The sample types read back as the forms show them and made again as
/// copies; an alias created, widened, renamed, granted and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn datatypes_through_the_forms() {
    use wds_catalog::forms::{TypeDef, TypeKind};
    use wds_catalog::table::{Grant, Privilege};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = wds_catalog::Quote::Needed;
    let forms = DIALECT.forms();
    let conn = connect("waterdata");
    let load = |name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .datatype_reads("hydro", name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.datatype_def("hydro", name, &rows)
    };
    for name in [
        "wds_code_copy",
        "wds_readings_copy",
        "wds_gauge_code",
        "wds_code",
    ] {
        run(&conn, &[format!("drop type if exists hydro.{name}")]);
    }
    for (sample, copy) in [
        ("station_code", "wds_code_copy"),
        ("reading_list", "wds_readings_copy"),
    ] {
        let def = load(sample).expect("sample type");
        println!("{def:?}");
        let copied = TypeDef {
            name: copy.into(),
            grants: Vec::new(),
            ..def.clone()
        };
        run(&conn, &forms.create_datatype(&copied, quote));
        let made = load(copy).expect("copy");
        assert_eq!(made.kind, def.kind);
        assert_eq!(made.subtype, def.subtype);
        assert_eq!(made.parts, def.parts.to_vec());
        assert_eq!(made.constraints.len(), def.constraints.len());
        run(&conn, &[forms.drop_datatype("hydro", copy, quote)]);
    }
    assert_eq!(load("reading_list").unwrap().kind, TypeKind::Table);

    let alias = TypeDef {
        schema: "hydro".into(),
        name: "wds_gauge_code".into(),
        kind: TypeKind::Alias,
        subtype: "varchar(10)".into(),
        nullable: true,
        ..TypeDef::default()
    };
    run(&conn, &forms.create_datatype(&alias, quote));
    let made = load("wds_gauge_code").expect("made");
    assert_eq!(
        (made.subtype.as_str(), made.nullable),
        ("varchar(10)", true)
    );
    let changed = TypeDef {
        name: "wds_code".into(),
        subtype: "nvarchar(20)".into(),
        nullable: false,
        grants: vec![Grant {
            grantee: "hydro_readers".into(),
            privileges: [(Privilege::References, false)].into(),
        }],
        ..made.clone()
    };
    let statements = forms.alter_datatype(&made, &changed, quote).unwrap();
    println!("{statements:?}");
    run(&conn, &statements);
    let altered = load("wds_code").expect("altered");
    assert_eq!(
        (altered.subtype.as_str(), altered.nullable),
        ("nvarchar(20)", false)
    );
    assert_eq!(altered.grants, changed.grants);
    let renamed = TypeDef {
        name: "wds_gauge_code".into(),
        ..altered.clone()
    };
    let statements = forms.alter_datatype(&altered, &renamed, quote).unwrap();
    assert_eq!(statements.len(), 1, "{statements:?}");
    run(&conn, &statements);
    assert!(load("wds_gauge_code").is_some());

    let scripts = DIALECT.scripts();
    let object = wds_catalog::scripts::Scripted {
        folder: Some(Folder::Datatypes),
        schema: "hydro".into(),
        name: "wds_gauge_code".into(),
        table: String::new(),
    };
    let o = wds_catalog::scripts::ScriptOptions {
        quote,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    for &verb in scripts.scripted(Some(Folder::Datatypes)) {
        let rows: Vec<Vec<wds_catalog::Row>> = scripts
            .reads(&object, verb, &o)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        let statements = scripts.script(&object, verb, &rows, &o).unwrap();
        println!("{verb:?}: {statements:?}");
        common::says_what_it_does(verb, &statements);
        assert!(!statements.is_empty() || verb == wds_catalog::scripts::Verb::Grant);
    }
    run(
        &conn,
        &[forms.drop_datatype("hydro", "wds_gauge_code", quote)],
    );
    assert!(load("wds_gauge_code").is_none());
}

/// A synonym made, granted, pointed elsewhere, scripted and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn synonyms_through_the_forms() {
    use wds_catalog::forms::SynonymDef;
    use wds_catalog::table::{Grant, Privilege};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = wds_catalog::Quote::Needed;
    let forms = DIALECT.forms();
    let conn = connect("waterdata");
    let read = |reads: &[(&'static str, Vec<String>)]| -> Vec<Vec<wds_catalog::Row>> {
        reads
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect()
    };
    let load =
        |name: &str| forms.synonym_def("hydro", name, &read(&forms.synonym_reads("hydro", name)));
    run(&conn, &["drop synonym if exists hydro.wds_gauges".into()]);
    let sample = load("readings").expect("sample synonym");
    assert_eq!(sample.target, ["", "", "hydro", "measurements"]);
    let def = SynonymDef {
        schema: "hydro".into(),
        name: "wds_gauges".into(),
        target: vec![
            String::new(),
            "waterdata".into(),
            "hydro".into(),
            "stations".into(),
        ],
        grants: vec![Grant {
            grantee: "hydro_readers".into(),
            privileges: [(Privilege::Select, false)].into(),
        }],
        ..SynonymDef::default()
    };
    let statements = forms.create_synonym(&def, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load("wds_gauges").expect("made"), def);
    let moved = SynonymDef {
        target: vec![
            String::new(),
            String::new(),
            "hydro".into(),
            "rivers".into(),
        ],
        ..def.clone()
    };
    run(&conn, &forms.alter_synonym(&def, &moved, quote));
    assert_eq!(load("wds_gauges").expect("moved"), moved);
    let scripts = DIALECT.scripts();
    let object = wds_catalog::scripts::Scripted {
        folder: Some(Folder::Synonyms),
        schema: "hydro".into(),
        name: "wds_gauges".into(),
        table: String::new(),
    };
    let o = wds_catalog::scripts::ScriptOptions {
        quote,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    for &verb in scripts.scripted(Some(Folder::Synonyms)) {
        let rows = read(&scripts.reads(&object, verb, &o));
        let statements = scripts.script(&object, verb, &rows, &o).unwrap();
        println!("{verb:?}: {statements:?}");
        common::says_what_it_does(verb, &statements);
        assert!(!statements.is_empty());
    }
    run(&conn, &[forms.drop_synonym("hydro", "wds_gauges", quote)]);
    assert!(load("wds_gauges").is_none());
}

/// A rule and a default bound to a type and a column, changed through the
/// forms and still bound where they were; the samples read back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn defaults_and_rules_through_the_forms() {
    use wds_catalog::forms::BoundDef;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = wds_catalog::Quote::Needed;
    let forms = DIALECT.forms();
    let conn = connect("waterdata");
    let load = |folder: Folder, name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .bound_reads(folder, "hydro", name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.bound_def(folder, "hydro", name, &rows)
    };
    let sample = load(Folder::Rules, "level_cm_rule").expect("sample rule");
    assert_eq!(sample.source, "@level between -500 and 2000");
    assert_eq!(sample.types, [("hydro".to_owned(), "level_cm".to_owned())]);
    // Its columns are of that type.
    assert!(
        sample.columns.iter().all(|(_, t, _)| t != "alerts"),
        "{:?}",
        sample.columns
    );
    assert_eq!(
        load(Folder::Defaults, "no_note")
            .expect("sample default")
            .source,
        "N'(no note)'"
    );

    run(
        &conn,
        &[
            "drop table if exists hydro.wds_bound_test".into(),
            "if type_id('hydro.wds_bound_code') is not null drop type hydro.wds_bound_code".into(),
            "if object_id('hydro.wds_positive') is not null drop rule hydro.wds_positive".into(),
            "if object_id('hydro.wds_zero') is not null drop default hydro.wds_zero".into(),
        ],
    );
    let rule = BoundDef {
        schema: "hydro".into(),
        name: "wds_positive".into(),
        source: "@value > 0".into(),
        ..BoundDef::default()
    };
    let default = BoundDef {
        schema: "hydro".into(),
        name: "wds_zero".into(),
        source: "0".into(),
        ..BoundDef::default()
    };
    run(&conn, &forms.create_bound(Folder::Rules, &rule, quote));
    run(
        &conn,
        &forms.create_bound(Folder::Defaults, &default, quote),
    );
    run(
        &conn,
        &[
            "create type hydro.wds_bound_code from int".into(),
            "create table hydro.wds_bound_test (a int, b hydro.wds_bound_code)".into(),
            "exec sp_bindrule N'hydro.wds_positive', N'hydro.wds_bound_code'".into(),
            "exec sp_bindrule N'hydro.wds_positive', N'hydro.wds_bound_test.a'".into(),
            "exec sp_bindefault N'hydro.wds_zero', N'hydro.wds_bound_test.a'".into(),
        ],
    );
    let bound = load(Folder::Rules, "wds_positive").expect("bound");
    assert_eq!(
        bound.types,
        [("hydro".to_owned(), "wds_bound_code".to_owned())]
    );
    assert_eq!(
        bound.columns,
        [(
            "hydro".to_owned(),
            "wds_bound_test".to_owned(),
            "a".to_owned()
        )]
    );
    let changed = BoundDef {
        name: "wds_not_negative".into(),
        source: "@value >= 0".into(),
        ..bound.clone()
    };
    let statements = forms.alter_bound(Folder::Rules, &bound, &changed, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert!(load(Folder::Rules, "wds_positive").is_none());
    let after = load(Folder::Rules, "wds_not_negative").expect("made again");
    assert_eq!(
        (after.source.as_str(), &after.types, &after.columns),
        ("@value >= 0", &bound.types, &bound.columns)
    );
    // Column b is bound through its type.
    assert!(
        conn.execute(
            "insert into hydro.wds_bound_test (a, b) values (0, -1)",
            None
        )
        .is_err()
    );
    let with_default = load(Folder::Defaults, "wds_zero").expect("default");
    let changed = BoundDef {
        source: "1".into(),
        ..with_default.clone()
    };
    run(
        &conn,
        &forms.alter_bound(Folder::Defaults, &with_default, &changed, quote),
    );
    run(
        &conn,
        &["insert into hydro.wds_bound_test (b) values (5)".into()],
    );
    let a = rows(
        &conn,
        "select cast(a as varchar(10)) from hydro.wds_bound_test",
        &[],
    );
    assert_eq!(a[0][0].as_deref(), Some("1"));
    run(
        &conn,
        &[
            "drop table hydro.wds_bound_test".into(),
            "exec sp_unbindrule N'hydro.wds_bound_code'".into(),
            "drop type hydro.wds_bound_code".into(),
            forms.drop_bound(Folder::Rules, "hydro", "wds_not_negative", quote),
            forms.drop_bound(Folder::Defaults, "hydro", "wds_zero", quote),
        ],
    );
}

/// A test database's recovery model and switches changed by Alter
/// Database.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn alters_databases() {
    const DB: &str = "wds_alter_db";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = wds_catalog::Quote::Needed;
    let forms = DIALECT.forms();
    let conn = connect("master");
    run(
        &conn,
        &[
            format!("drop database if exists {DB}"),
            format!("create database {DB}"),
        ],
    );
    let settings = forms.database_settings();
    let load = || {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .database_setting_reads(DB)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        wds_catalog::forms::setting_values(settings, &rows)
    };
    let old = load();
    println!("{old:?}");
    let mut new = old.clone();
    new.insert("recovery".into(), "SIMPLE".into());
    new.insert("compatibility".into(), "150".into());
    new.insert("auto_close".into(), "1".into());
    new.remove("auto_update_statistics");
    let statements = forms.alter_database(DB, &old, &new, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(), new);
    run(&conn, &[format!("drop database {DB}")]);
}

/// A linked server, an Agent operator, alert and job made and altered
/// through the form of fields, then dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn server_objects_of_fields() {
    use std::collections::BTreeMap;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let forms = DIALECT.forms();
    let conn = connect("master");
    let quote = wds_catalog::Quote::Needed;
    let load = |folder: Folder, name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .field_reads(folder, "", Some(name))
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        wds_catalog::forms::setting_values(forms.fields(folder), &rows)
    };
    let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    // The Agent's procedures need its extended procedures, which a server
    // without the Agent running has off: on for the test, then as found.
    let xps = rows(
        &conn,
        "select cast(value_in_use as varchar(1)) from sys.configurations where name = 'Agent XPs'",
        &[],
    );
    let xps_were = xps[0][0].clone().unwrap_or_default();
    let configure = |on: &str| {
        vec![
            "EXEC sp_configure 'show advanced options', 1".to_owned(),
            "RECONFIGURE".to_owned(),
            format!("EXEC sp_configure 'Agent XPs', {on}"),
            "RECONFIGURE".to_owned(),
            "EXEC sp_configure 'show advanced options', 0".to_owned(),
            "RECONFIGURE".to_owned(),
        ]
    };
    run(&conn, &configure("1"));
    for sql in [
        "EXEC master.dbo.sp_dropserver @server = N'WDS_LINK', @droplogins = 'droplogins'",
        "EXEC msdb.dbo.sp_delete_alert @name = N'wds_alert'",
        "EXEC msdb.dbo.sp_delete_alert @name = N'wds_alarm'",
        "EXEC msdb.dbo.sp_delete_operator @name = N'wds_operator'",
        "EXEC msdb.dbo.sp_delete_job @job_name = N'wds_job'",
        "EXEC msdb.dbo.sp_delete_job @job_name = N'wds_job2'",
    ] {
        let _ = conn.execute(sql, None);
    }

    let link = map(&[
        ("provider", "MSOLEDBSQL"),
        ("data_source", "localhost"),
        ("rpc out", "1"),
        ("query timeout", "30"),
    ]);
    let statements = forms.create_with_fields(Folder::LinkedServers, "", "WDS_LINK", &link, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    let made = load(Folder::LinkedServers, "WDS_LINK");
    println!("{made:?}");
    assert_eq!(made.get("rpc out").map(String::as_str), Some("1"));
    assert_eq!(made.get("query timeout").map(String::as_str), Some("30"));
    let mut changed = made.clone();
    changed.remove("rpc out");
    changed.insert("data access".into(), "1".into());
    run(
        &conn,
        &forms.alter_with_fields(
            Folder::LinkedServers,
            "",
            "WDS_LINK",
            "WDS_LINK",
            &made,
            &changed,
            quote,
        ),
    );
    assert_eq!(load(Folder::LinkedServers, "WDS_LINK"), changed);

    let operator = map(&[("enabled", "1"), ("email_address", "dba@example.com")]);
    run(
        &conn,
        &forms.create_with_fields(Folder::AgentOperators, "", "wds_operator", &operator, quote),
    );
    assert_eq!(load(Folder::AgentOperators, "wds_operator"), operator);
    let changed = map(&[("pager_address", "555-0100")]);
    run(
        &conn,
        &forms.alter_with_fields(
            Folder::AgentOperators,
            "",
            "wds_operator",
            "wds_operator",
            &operator,
            &changed,
            quote,
        ),
    );
    assert_eq!(load(Folder::AgentOperators, "wds_operator"), changed);

    let job = map(&[
        ("enabled", "1"),
        ("description", "Ticks"),
        ("database_name", "waterdata"),
        ("command", "SELECT 1"),
    ]);
    let statements = forms.create_with_fields(Folder::Jobs, "", "wds_job", &job, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    let made = load(Folder::Jobs, "wds_job");
    println!("{made:?}");
    assert_eq!(made.get("command").map(String::as_str), Some("SELECT 1"));
    let mut changed = made.clone();
    changed.insert("command".into(), "SELECT 2".into());
    changed.remove("enabled");
    let statements = forms.alter_with_fields(
        Folder::Jobs,
        "",
        "wds_job",
        "wds_job2",
        &made,
        &changed,
        quote,
    );
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(Folder::Jobs, "wds_job2"), changed);

    let alert = map(&[
        ("enabled", "1"),
        ("severity", "17"),
        ("job_name", "wds_job2"),
    ]);
    run(
        &conn,
        &forms.create_with_fields(Folder::AgentAlerts, "", "wds_alert", &alert, quote),
    );
    assert_eq!(load(Folder::AgentAlerts, "wds_alert"), alert);
    let changed = map(&[
        ("severity", "18"),
        ("delay_between_responses", "60"),
        ("job_name", "wds_job2"),
    ]);
    let statements = forms.alter_with_fields(
        Folder::AgentAlerts,
        "",
        "wds_alert",
        "wds_alarm",
        &alert,
        &changed,
        quote,
    );
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(Folder::AgentAlerts, "wds_alarm"), changed);

    run(
        &conn,
        &[
            "EXEC msdb.dbo.sp_delete_alert @name = N'wds_alarm'".into(),
            "EXEC msdb.dbo.sp_delete_operator @name = N'wds_operator'".into(),
            "EXEC msdb.dbo.sp_delete_job @job_name = N'wds_job2'".into(),
            "EXEC master.dbo.sp_dropserver @server = N'WDS_LINK', @droplogins = 'droplogins'"
                .into(),
        ],
    );
    run(&conn, &configure(&xps_were));
}

/// A backup device, a server audit with a server and a database audit
/// specification made and altered through the form of fields, then dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn audits_and_backup_devices_of_fields() {
    use std::collections::BTreeMap;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let forms = DIALECT.forms();
    let quote = wds_catalog::Quote::Needed;
    let master = connect("master");
    let waterdata = connect("waterdata");
    let load = |conn: &Connection, folder: Folder, name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .field_reads(folder, "", Some(name))
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(conn, sql, &params)
            })
            .collect();
        wds_catalog::forms::setting_values(forms.fields(folder), &rows)
    };
    let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    for (conn, sql) in [
        (
            &waterdata,
            "ALTER DATABASE AUDIT SPECIFICATION wds_spec WITH (STATE = OFF)",
        ),
        (&waterdata, "DROP DATABASE AUDIT SPECIFICATION wds_spec"),
        (
            &master,
            "ALTER SERVER AUDIT SPECIFICATION wds_server_spec WITH (STATE = OFF)",
        ),
        (&master, "DROP SERVER AUDIT SPECIFICATION wds_server_spec"),
        (&master, "ALTER SERVER AUDIT wds_audit2 WITH (STATE = OFF)"),
        (&master, "DROP SERVER AUDIT wds_audit2"),
        (&master, "DROP SERVER AUDIT wds_audit"),
        (
            &master,
            "EXEC master.dbo.sp_dropdevice @logicalname = N'wds_device'",
        ),
    ] {
        let _ = conn.execute(sql, None);
    }

    let device = map(&[
        ("device_type", "DISK"),
        ("physical_name", "/var/opt/mssql/data/wds_device.bak"),
    ]);
    run(
        &master,
        &forms.create_with_fields(Folder::BackupDevices, "", "wds_device", &device, quote),
    );
    assert_eq!(load(&master, Folder::BackupDevices, "wds_device"), device);
    run(
        &master,
        &["EXEC master.dbo.sp_dropdevice @logicalname = N'wds_device'".into()],
    );

    let audit = map(&[
        ("destination", "FILE"),
        ("file_path", "/var/opt/mssql/data/"),
        ("max_size", "10 MB"),
        ("queue_delay", "1000"),
        ("on_failure", "CONTINUE"),
    ]);
    let statements = forms.create_with_fields(Folder::ServerAudits, "", "wds_audit", &audit, quote);
    println!("{statements:?}");
    for sql in &statements {
        run(&master, std::slice::from_ref(sql));
    }
    assert_eq!(load(&master, Folder::ServerAudits, "wds_audit"), audit);
    let mut changed = audit.clone();
    changed.insert("max_rollover_files".into(), "5".into());
    changed.insert("enabled".into(), "1".into());
    let statements = forms.alter_with_fields(
        Folder::ServerAudits,
        "",
        "wds_audit",
        "wds_audit2",
        &audit,
        &changed,
        quote,
    );
    println!("{statements:?}");
    for sql in &statements {
        run(&master, std::slice::from_ref(sql));
    }
    assert_eq!(load(&master, Folder::ServerAudits, "wds_audit2"), changed);

    let spec = map(&[
        ("audit", "wds_audit2"),
        ("actions", "FAILED_LOGIN_GROUP"),
        ("enabled", "1"),
    ]);
    run(
        &master,
        &forms.create_with_fields(
            Folder::ServerAuditSpecifications,
            "",
            "wds_server_spec",
            &spec,
            quote,
        ),
    );
    assert_eq!(
        load(
            &master,
            Folder::ServerAuditSpecifications,
            "wds_server_spec"
        ),
        spec
    );
    let more = map(&[
        ("audit", "wds_audit2"),
        ("actions", "LOGOUT_GROUP; SUCCESSFUL_LOGIN_GROUP"),
        ("enabled", "1"),
    ]);
    let statements = forms.alter_with_fields(
        Folder::ServerAuditSpecifications,
        "",
        "wds_server_spec",
        "wds_server_spec",
        &spec,
        &more,
        quote,
    );
    println!("{statements:?}");
    for sql in &statements {
        run(&master, std::slice::from_ref(sql));
    }
    assert_eq!(
        load(
            &master,
            Folder::ServerAuditSpecifications,
            "wds_server_spec"
        ),
        more
    );

    let db_spec = map(&[
        ("audit", "wds_audit2"),
        ("actions", "DELETE ON OBJECT::[hydro].[alerts] BY [public]"),
    ]);
    run(
        &waterdata,
        &forms.create_with_fields(Folder::AuditSpecifications, "", "wds_spec", &db_spec, quote),
    );
    assert_eq!(
        load(&waterdata, Folder::AuditSpecifications, "wds_spec"),
        db_spec
    );
    let sample = load(
        &waterdata,
        Folder::AuditSpecifications,
        "waterdata_station_changes",
    );
    println!("{sample:?}");
    assert!(sample["actions"].contains("ON OBJECT::[hydro].[stations] BY"));
    run(
        &waterdata,
        &[forms.drop_with_fields(Folder::AuditSpecifications, "", "wds_spec", quote)],
    );

    run(
        &master,
        &[
            "ALTER SERVER AUDIT SPECIFICATION wds_server_spec WITH (STATE = OFF)".into(),
            "DROP SERVER AUDIT SPECIFICATION wds_server_spec".into(),
            "ALTER SERVER AUDIT wds_audit2 WITH (STATE = OFF)".into(),
            "DROP SERVER AUDIT wds_audit2".into(),
        ],
    );
}

/// Schema Script Generator: every object of the sample's schema, scripted
/// in its order, runs in an empty database. The GRANTs are left out: their
/// users are the sample's.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn schema_script_runs_in_an_empty_database() {
    use wds_catalog::Quote;
    use wds_catalog::schema_script::{self, Settings};
    use wds_catalog::scripts::{ScriptOptions, Scripted};
    const TARGET: &str = "wds_script_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("waterdata");
    let mut objects = Vec::new();
    for folder in schema_script::folders(DIALECT) {
        let node = Node::Folder {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder,
        };
        for child in children(&conn, &node) {
            if let Node::Object {
                schema,
                name,
                table,
                ..
            } = child.node
                && schema == "hydro"
            {
                objects.push(Scripted {
                    folder: Some(folder),
                    schema,
                    name,
                    table,
                });
            }
        }
    }
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let settings = Settings::default();
    let plan = schema_script::plan(DIALECT, &objects, &settings, &o, "waterdata", Some("hydro"));
    let read: Vec<Vec<wds_catalog::Row>> = plan
        .reads
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let statements = plan.statements(DIALECT, &o, &read);
    println!("{}", wds_catalog::script(&statements, "GO"));

    let master = connect("master");
    run(
        &master,
        &[
            format!(
                "IF DB_ID('{TARGET}') IS NOT NULL BEGIN \
             ALTER DATABASE {TARGET} SET SINGLE_USER WITH ROLLBACK IMMEDIATE; \
             DROP DATABASE {TARGET}; END"
            ),
            format!("CREATE DATABASE {TARGET}"),
        ],
    );
    // What the script needs but does not make, as the sample has it: the
    // schemas, filegroups, partition scheme and XML schema collection.
    let one = |sql: &str| rows(&conn, sql, &[])[0][0].clone().unwrap_or_default();
    let dir = one("select cast(serverproperty('InstanceDefaultDataPath') as nvarchar(400))");
    let bounds: Vec<String> = rows(
        &conn,
        "select convert(nvarchar(40), v.value, 126) from sys.partition_range_values v \
         join sys.partition_functions f on f.function_id = v.function_id \
         where f.name = 'hydro_by_month' order by v.boundary_id",
        &[],
    )
    .into_iter()
    .map(|row| format!("'{}'", row[0].clone().unwrap_or_default()))
    .collect();
    let equipment =
        one("select cast(xml_schema_namespace(N'hydro', N'station_equipment') as nvarchar(max))");
    let target = connect(TARGET);
    run(
        &target,
        &[
            format!("ALTER DATABASE {TARGET} ADD FILEGROUP waterdata_archive"),
            format!(
                "ALTER DATABASE {TARGET} ADD FILE (name = N'{TARGET}_archive', \
                 filename = N'{dir}{TARGET}_archive.ndf', size = 8MB) TO FILEGROUP waterdata_archive"
            ),
            format!("ALTER DATABASE {TARGET} ADD FILEGROUP waterdata_inmem CONTAINS MEMORY_OPTIMIZED_DATA"),
            format!(
                "ALTER DATABASE {TARGET} ADD FILE (name = N'{TARGET}_inmem', \
                 filename = N'{dir}{TARGET}_inmem') TO FILEGROUP waterdata_inmem"
            ),
            "CREATE SCHEMA hydro".into(),
            "CREATE SCHEMA history".into(),
            format!(
                "CREATE PARTITION FUNCTION hydro_by_month (datetime2(0)) \
                 AS RANGE RIGHT FOR VALUES ({})",
                bounds.join(", ")
            ),
            "CREATE PARTITION SCHEME hydro_by_month_scheme AS PARTITION hydro_by_month ALL TO ([PRIMARY])"
                .into(),
            format!(
                "CREATE XML SCHEMA COLLECTION hydro.station_equipment AS N'{}'",
                equipment.replace('\'', "''")
            ),
        ],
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
    // Security policies and Service Broker queues are no folder's: they are
    // not scripted.
    let made = |conn: &Connection| {
        rows(
            conn,
            "select o.type, o.name from sys.objects o \
             where schema_name(o.schema_id) = 'hydro' and o.is_ms_shipped = 0 \
             and o.type not in ('SP', 'SQ') \
             union all select 'TYPE', t.name from sys.types t \
             where t.is_user_defined = 1 and schema_name(t.schema_id) = 'hydro'",
            &[],
        )
        .into_iter()
        .map(|row| {
            format!(
                "{} {}",
                row[0].clone().unwrap_or_default().trim(),
                row[1].clone().unwrap_or_default()
            )
        })
        .collect::<std::collections::BTreeSet<_>>()
    };
    let (source, made_there) = (made(&conn), made(&target));
    drop(target);
    run(
        &master,
        &[format!(
            "ALTER DATABASE {TARGET} SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE {TARGET}"
        )],
    );
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
    assert_eq!(source, made_there);
}

/// A server script of a server role, a login in it, the database it owns,
/// a backup device and an operator drops them and makes them again, with
/// the membership and the owner; the server's own are not listed.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn server_script_drops_and_makes_again() {
    use wds_catalog::scripts::{ScriptOptions, Scripted};
    use wds_catalog::server_script::{self, Settings};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let conn = connect("master");
    let cleanup = [
        "IF DB_ID('wds_server_db') IS NOT NULL BEGIN \
         ALTER DATABASE wds_server_db SET SINGLE_USER WITH ROLLBACK IMMEDIATE; \
         DROP DATABASE wds_server_db END"
            .to_owned(),
        "IF SUSER_ID('wds_server_login') IS NOT NULL DROP LOGIN wds_server_login".to_owned(),
        "IF SUSER_ID('wds_server_role') IS NOT NULL DROP SERVER ROLE wds_server_role".to_owned(),
        "IF EXISTS (SELECT 1 FROM sys.backup_devices WHERE name = 'wds_server_device') \
         EXEC sp_dropdevice 'wds_server_device'"
            .to_owned(),
        "IF EXISTS (SELECT 1 FROM msdb.dbo.sysoperators WHERE name = 'wds_server_operator') \
         EXEC msdb.dbo.sp_delete_operator @name = 'wds_server_operator'"
            .to_owned(),
    ];
    run(&conn, &cleanup);
    run(
        &conn,
        &[
            "CREATE SERVER ROLE wds_server_role".to_owned(),
            "CREATE LOGIN wds_server_login WITH PASSWORD = 'Wds_Test_2026', CHECK_POLICY = OFF"
                .to_owned(),
            "ALTER SERVER ROLE wds_server_role ADD MEMBER wds_server_login".to_owned(),
            "CREATE DATABASE wds_server_db".to_owned(),
            "ALTER AUTHORIZATION ON DATABASE::wds_server_db TO wds_server_login".to_owned(),
            "ALTER DATABASE wds_server_db SET RECOVERY SIMPLE".to_owned(),
            "EXEC sp_addumpdevice 'disk', 'wds_server_device', '/var/opt/mssql/data/wds_server_device.bak'"
                .to_owned(),
            "EXEC msdb.dbo.sp_add_operator @name = 'wds_server_operator', \
             @email_address = 'operator@example.com'"
                .to_owned(),
        ],
    );
    let mut objects = Vec::new();
    for kind in server_script::kinds(DIALECT) {
        for row in rows(&conn, kind.list, &[]) {
            let name = row[1].clone().unwrap_or_default();
            assert!(
                ![
                    "sa", "public", "sysadmin", "master", "msdb", "tempdb", "model"
                ]
                .contains(&name.as_str())
                    && !name.starts_with("NT ")
                    && !name.starts_with("BUILTIN"),
                "{name} comes with the server"
            );
            if name.starts_with("wds_server_") {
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
    let o = ScriptOptions {
        quote: wds_catalog::Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: true,
        format_select: false,
    };
    let settings = Settings {
        create: true,
        drop: true,
        grants: true,
    };
    let plan = server_script::plan(DIALECT, &objects, &settings, &o);
    let read: Vec<Vec<wds_catalog::Row>> = plan
        .reads
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let statements = plan.statements(DIALECT, &objects, &settings, &o, &read);
    println!("{}", wds_catalog::script(&statements, "GO"));
    // The script's own login password, and no one left in the database.
    run(&conn, &cleanup[..1]);
    let statements: Vec<String> = statements
        .iter()
        .filter(|sql| !sql.starts_with("DROP DATABASE"))
        .map(|sql| sql.replace("<password>", "Wds_Test_2026"))
        .collect();
    run(&conn, &statements);
    let made = rows(
        &conn,
        "select suser_sname(d.owner_sid), d.recovery_model_desc,
           (select r.name from sys.server_role_members m
            join sys.server_principals r on r.principal_id = m.role_principal_id
            join sys.server_principals l on l.principal_id = m.member_principal_id
            where l.name = 'wds_server_login'),
           (select count(*) from sys.backup_devices where name = 'wds_server_device'),
           (select count(*) from msdb.dbo.sysoperators where name = 'wds_server_operator')
         from sys.databases d where d.name = 'wds_server_db'",
        &[],
    );
    assert_eq!(
        made,
        vec![vec![
            Some("wds_server_login".into()),
            Some("SIMPLE".into()),
            Some("wds_server_role".into()),
            Some("1".into()),
            Some("1".into()),
        ]]
    );
    run(&conn, &cleanup);
}

/// A statement of a batch that fails leaves the rest to run, as SQL Server
/// runs them: its error is one of the results, between the others.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn a_failing_statement_leaves_the_batch_running() {
    use wds_jdbc::StatementResult;
    let conn = connect("master");
    let results = conn
        .execute(
            "select 1 as a; select 1/0 as b; select 2 as c; select 1/0 as d",
            None,
        )
        .expect("the batch runs");
    let kinds: Vec<&str> = results
        .iter()
        .map(|result| match result {
            StatementResult::Rows(_) => "rows",
            StatementResult::UpdateCount(_) => "count",
            StatementResult::Message(_) => "message",
            StatementResult::Error(_) => "error",
        })
        .collect();
    assert_eq!(kinds, ["rows", "error", "rows", "error"], "{results:?}");
    // On its own, a failing statement fails the batch.
    assert!(conn.execute("select 1/0", None).is_err());
}

/// A geography reads as WKT, as its driver writes it.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn spatial_values_read_as_wkt() {
    let conn = connect("waterdata");
    let location = rows(
        &conn,
        "select location from hydro.stations where code = 'DU001'",
        &[],
    );
    let text = location[0][0].clone().unwrap_or_default();
    assert!(text.starts_with("POINT(19."), "{text}");
}
