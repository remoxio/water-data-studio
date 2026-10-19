//! Walks the SQL Server object tree of the test VM, running every catalog
//! query. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test mssql -- --ignored --nocapture

use std::env;

use wds_catalog::{Child, Dialect, Expand, Folder, Kind, Node};

const DIALECT: Dialect = Dialect::SqlServer;
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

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
    children.iter().map(|c| c.node.label()).collect()
}

/// Expands `node` and everything below it, checking that nodes counted as
/// empty list nothing.
fn walk(conn: &Connection, node: &Node, depth: usize, out: &mut Vec<String>) {
    for child in children(conn, node) {
        out.push(format!("{}{}", "  ".repeat(depth), child.node.label()));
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
    let conn = connect("master");
    assert_eq!(
        labels(&children(&conn, &Node::Server)),
        ["Databases", "Management", "Security"]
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
    let conn = connect("waterdata");
    let db = Node::Database {
        db: "waterdata".into(),
    };
    let db_children = labels(&children(&conn, &db));
    println!("waterdata: {db_children:?}");
    assert!(db_children.contains(&"hydro".to_owned()));
    assert!(!db_children.contains(&"db_owner".to_owned()));
    assert_eq!(&db_children[db_children.len() - 2..], ["Groups", "Users"]);

    let schema = Node::Schema {
        db: "waterdata".into(),
        schema: "hydro".into(),
    };
    for folder in children(&conn, &schema) {
        let objects = children(&conn, &folder.node);
        println!("{}: {:?}", folder.node.label(), labels(&objects));
        assert!(!objects.is_empty(), "{:?} is empty", folder.node);
        assert!(!folder.empty);
    }
}

/// Every table of the sample with its columns, constraints, indexes,
/// triggers, dependencies and their key columns.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_sample_tables() {
    let conn = connect("waterdata");
    let tables = Node::Folder {
        db: "waterdata".into(),
        schema: "hydro".into(),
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
        schema: "hydro".into(),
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
from sys.tables where schema_name(schema_id) = N'{schema}';
exec (@sql);
if schema_id(N'{schema}') is not null exec (N'drop schema {schema}');"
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
    let conn = connect("waterdata");
    drop_schema(&conn, COPY);
    run(&conn, &[format!("create schema {COPY}")]);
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
        let Node::Object { name, .. } = &child.node else {
            continue;
        };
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
        // The sample's database DDL trigger rules out memory-optimized tables.
        if !def.storage_parameters.contains("MEMORY_OPTIMIZED") {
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
        Folder::Constraints,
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
}
