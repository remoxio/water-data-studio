//! Walks the MySQL and MariaDB object trees of the test VM, scripts and
//! re-creates the sample tables and runs the forms' statements. Needs the
//! VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test mysql -- --ignored --nocapture

mod common;

use std::env;

use wds_catalog::scripts::ScriptOptions;
use wds_catalog::{Child, Dialect, Expand, Folder, Node, Quote, Row};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

const DIALECTS: [Dialect; 2] = [Dialect::MySql, Dialect::MariaDb];

/// The tests change the sample databases, so they take turns.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn connect(dialect: Dialect, db: &str) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    let url = match dialect {
        Dialect::MariaDb => format!("jdbc:mariadb://{host}:3307/{db}?allowMultiQueries=true"),
        _ => format!("jdbc:mysql://{host}:3306/{db}?allowMultiQueries=true"),
    };
    wds_jdbc::connect(&ConnectOptions {
        url,
        user: Some("root".into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn children(dialect: Dialect, conn: &Connection, node: &Node) -> Vec<Child> {
    match dialect.expand(node) {
        Expand::Fixed(children) => children,
        Expand::Query(query) => {
            let params: Vec<&str> = query.params.iter().map(String::as_str).collect();
            let table = conn
                .query(query.sql, &params)
                .unwrap_or_else(|err| panic!("{dialect:?} {node:?}: {err}\n{}", query.sql));
            query.children.list(node, &table.rows)
        }
    }
}

fn labels(dialect: Dialect, children: &[Child]) -> Vec<String> {
    children.iter().map(|c| dialect.label(&c.node)).collect()
}

/// Expands `node` and everything below it, checking that nodes counted as
/// empty list nothing.
fn walk(dialect: Dialect, conn: &Connection, node: &Node, depth: usize, out: &mut Vec<String>) {
    for child in children(dialect, conn, node) {
        out.push(format!(
            "{}{}",
            "  ".repeat(depth),
            dialect.label(&child.node)
        ));
        if child.empty {
            assert!(
                child.node.is_leaf() || children(dialect, conn, &child.node).is_empty(),
                "{:?} is counted empty",
                child.node
            );
        } else {
            walk(dialect, conn, &child.node, depth + 1, out);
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

fn database(db: &str) -> Node {
    Node::Database { db: db.into() }
}

fn folder(db: &str, folder: Folder) -> Node {
    Node::Folder {
        db: db.into(),
        schema: db.into(),
        folder,
    }
}

fn options(grants: bool) -> ScriptOptions {
    ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants,
        format_select: false,
    }
}

/// `_utf8mb4'x'` as `'x'`.
fn without_introducers(sql: &str) -> String {
    let mut out = String::new();
    let mut rest = sql;
    while let Some(at) = rest.find('\'') {
        let head = &rest[..at];
        let word = head
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
            .map_or(0, |ix| ix + 1);
        if head[word..].starts_with('_') {
            out.push_str(&head[..word]);
        } else {
            out.push_str(head);
        }
        let end = rest[at + 1..]
            .find('\'')
            .map_or(rest.len(), |ix| at + ix + 2);
        out.push_str(&rest[at..end]);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The rows of a dialect's reads, run in order.
fn read_all(conn: &Connection, reads: &[(&'static str, Vec<String>)]) -> Vec<Vec<Row>> {
    reads
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(conn, sql, &params)
        })
        .collect()
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_server() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "mysql");
        let top = labels(dialect, &children(dialect, &conn, &Node::Server));
        println!("{dialect:?}: {top:?}");
        let databases = labels(dialect, &children(dialect, &conn, &Node::Databases));
        println!("databases: {databases:?}");
        assert!(databases.contains(&"waterdata".to_owned()));
        let processes = labels(dialect, &children(dialect, &conn, &Node::ProcessInfo));
        println!("processes: {processes:?}");
        assert!(processes.iter().any(|p| p.contains(" - root (")));
        let security = children(dialect, &conn, &Node::Security);
        assert_eq!(labels(dialect, &security), ["Roles", "Users"]);
        let mut out = Vec::new();
        walk(dialect, &conn, &security[0].node, 0, &mut out);
        let roles = out.join("\n");
        println!("Roles\n{roles}");
        let (readers, writers) = match dialect {
            Dialect::MariaDb => ("hydro_readers", "hydro_writers"),
            _ => ("hydro_readers@%", "hydro_writers@%"),
        };
        assert!(roles.contains(&format!(
            "{readers}\n  Role Members\n    {writers}\n  User Members\n    analyst@%"
        )));
        let users = labels(dialect, &children(dialect, &conn, &security[1].node));
        println!("Users: {users:?}");
        assert!(users.contains(&"analyst@%".to_owned()));
        assert!(!users.contains(&readers.to_owned()));
        if dialect == Dialect::MySql {
            let tablespaces = labels(dialect, &children(dialect, &conn, &Node::Tablespaces));
            assert_eq!(tablespaces, ["hydro_ts"]);
        }
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sample_database_fills_every_folder() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let folders = children(dialect, &conn, &database("waterdata"));
        println!("{dialect:?} waterdata: {:?}", labels(dialect, &folders));
        assert_eq!(folders.len(), dialect.catalog().folders().len());
        for folder in folders {
            let objects = children(dialect, &conn, &folder.node);
            println!("{}: {:?}", folder.node.label(), labels(dialect, &objects));
            assert!(!objects.is_empty(), "{:?} is empty", folder.node);
            assert!(!folder.empty);
        }
        assert!(!dialect.has_schemas());
    }
}

/// Every table of the sample with its columns, constraints, indexes,
/// triggers, dependencies and their key columns.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_sample_tables() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let mut out = Vec::new();
        for f in [Folder::Tables, Folder::Indexes, Folder::Constraints] {
            walk(dialect, &conn, &folder("waterdata", f), 0, &mut out);
        }
        let text = out.join("\n");
        println!("{dialect:?}\n{text}");
        assert!(text.contains("status (enum)"), "enum columns");
        assert!(
            text.contains("\n    stations\n"),
            "foreign keys in dependencies"
        );
        assert!(
            text.contains("\n      latest_levels\n"),
            "views in dependencies"
        );
        assert!(
            !text.contains("waterdata."),
            "the same database goes unnamed"
        );
        assert!(text.contains("measured_at (DESC)"), "descending keys");
        assert!(text.contains("PRIMARY [stations]"), "keys with their table");
    }
}

/// CREATE (Full) of every sample table, run into a database of its own and
/// read back the same.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_and_recreates_every_table() {
    use wds_catalog::mysql::{script, table};
    use wds_catalog::scripts::{Scripted, Verb};
    const COPY: &str = "wds_copy";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let scripts = dialect.scripts();
        run(
            &conn,
            &[
                format!("drop database if exists {COPY}"),
                format!("create database {COPY}"),
                "set foreign_key_checks = 0".into(),
            ],
        );
        let o = options(false);
        let read_def = |schema: &str, name: &str| {
            let object = Scripted {
                folder: Some(Folder::Tables),
                schema: schema.into(),
                name: name.into(),
                table: String::new(),
            };
            let reads = scripts.reads(&object, Verb::CreateFull, &o);
            let rows = read_all(&conn, &reads);
            let maria = dialect == Dialect::MariaDb;
            let def = table::table_def(
                maria,
                schema,
                name,
                [&rows[0], &rows[1], &rows[2], &rows[3], &rows[4]],
            );
            let indexes = table::indexes(schema, name, &rows[5]);
            (def, indexes)
        };
        let tables = children(dialect, &conn, &folder("waterdata", Folder::Tables));
        for child in &tables {
            let Node::Object { name, .. } = &child.node else {
                continue;
            };
            let object = Scripted {
                folder: Some(Folder::Tables),
                schema: "waterdata".into(),
                name: name.clone(),
                table: String::new(),
            };
            let reads = scripts.reads(&object, Verb::CreateFull, &o);
            let rows = read_all(&conn, &reads);
            let statements = scripts
                .script(&object, Verb::CreateFull, &rows, &o)
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            let copied: Vec<String> = statements
                .iter()
                .map(|sql| sql.replace("waterdata.", &format!("{COPY}.")))
                .collect();
            println!("{}", wds_catalog::script(&copied, ""));
            run(&conn, &copied);

            let (mut original, mut original_indexes) = read_def("waterdata", name);
            let (copy, copy_indexes) = read_def(COPY, name);
            original.schema = COPY.into();
            for c in &mut original.constraints {
                if c.ref_schema == "waterdata" {
                    c.ref_schema = COPY.into();
                }
            }
            original.grants.clear();
            for index in &mut original_indexes {
                index.def.schema = COPY.into();
            }
            let mut copy = copy;
            copy.grants.clear();
            // MySQL re-derives the character sets of literals in checks.
            for c in copy.constraints.iter_mut().chain(&mut original.constraints) {
                c.check = without_introducers(&c.check);
            }
            assert_eq!(copy.columns, original.columns, "{dialect:?} {name}");
            assert_eq!(copy.constraints, original.constraints, "{dialect:?} {name}");
            assert_eq!(copy.storage_parameters, original.storage_parameters);
            assert_eq!(copy.suffix, original.suffix);
            assert_eq!(copy.elements, original.elements);
            assert_eq!(copy.comment, original.comment);
            assert_eq!(copy_indexes, original_indexes, "{dialect:?} {name}");
            assert!(script::select(&copy, &o).contains(&format!("{COPY}.")));
        }
        let copied = rows(
            &conn,
            "select count(*) from information_schema.tables where table_schema = ?",
            &[COPY],
        );
        assert_eq!(
            copied[0][0].as_deref(),
            Some(tables.len().to_string().as_str())
        );
        run(&conn, &[format!("drop database {COPY}")]);
    }
}

/// Every script of every table, view, index and constraint of the sample,
/// through the dialect as the app runs it; views re-created as scripted.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_every_object() {
    use wds_catalog::scripts::{Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let scripts = dialect.scripts();
        let o = options(true);
        let mut scripted = 0;
        for f in [
            Folder::Tables,
            Folder::Views,
            Folder::Indexes,
            Folder::Constraints,
        ] {
            for child in children(dialect, &conn, &folder("waterdata", f)) {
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
                    let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
                    let statements = scripts
                        .script(&object, verb, &rows, &o)
                        .unwrap_or_else(|err| panic!("{object:?} {verb:?}: {err}"));
                    common::says_what_it_does(verb, &statements);
                    if !matches!(verb, Verb::Grant | Verb::Revoke) {
                        assert!(!statements.is_empty(), "{object:?} {verb:?}");
                    }
                    if f == Folder::Views && verb == Verb::CreateOrReplace {
                        // Re-creates the view as it was.
                        run(&conn, &statements[..1]);
                    }
                    if matches!(f, Folder::Views | Folder::Indexes) && verb == Verb::Alter {
                        println!("{}", statements[0]);
                        run(&conn, &statements[..1]);
                    }
                    scripted += 1;
                }
            }
        }
        println!("{dialect:?}: {scripted} scripts");
    }
}

/// What the forms run: CREATE, ALTER and DROP of a table, its index and a
/// view, constraints dropped by name and column grants, each read back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn forms_create_alter_and_drop() {
    use std::collections::BTreeMap;
    use wds_catalog::index::{IndexColumn, IndexDef};
    use wds_catalog::table::{
        ColumnDef, ColumnGrant, ConstraintDef, ConstraintKind, Grant, Privilege, TableDef,
    };
    const DB: &str = "wds_form_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let setup = connect(dialect, "waterdata");
        let forms = dialect.forms();
        let quote = Quote::Needed;
        run(
            &setup,
            &[
                format!("drop database if exists {DB}"),
                forms.create_schema(DB, quote),
            ],
        );
        let conn = connect(dialect, DB);
        let load = |name: &str| {
            let rows = read_all(&conn, &forms.table_reads(DB, name));
            forms.table_def(DB, name, &rows)
        };
        let column = |name: &str, data_type: &str| ColumnDef {
            name: name.into(),
            data_type: data_type.into(),
            ..Default::default()
        };
        let def = TableDef {
            schema: DB.into(),
            name: "gauges".into(),
            columns: vec![
                ColumnDef {
                    default: "AUTO_INCREMENT".into(),
                    ..column("id", "int")
                },
                ColumnDef {
                    length: "10".into(),
                    default: "'none'".into(),
                    comment: "Gauge code".into(),
                    ..column("code", "varchar")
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
                    name: "PRIMARY".into(),
                    kind: ConstraintKind::PrimaryKey,
                    columns: vec!["id".into()],
                    ..Default::default()
                },
                ConstraintDef {
                    name: "gauges_level_check".into(),
                    kind: ConstraintKind::Check,
                    check: "level >= 0".into(),
                    ..Default::default()
                },
                ConstraintDef {
                    name: "gauges_code".into(),
                    kind: ConstraintKind::Unique,
                    columns: vec!["code".into()],
                    ..Default::default()
                },
            ],
            comment: "Water gauges".into(),
            ..Default::default()
        };
        let created = forms.create_table(&def, quote);
        println!("{}", wds_catalog::script(&created, ""));
        run(&conn, &created);
        let loaded = load("gauges");
        assert_eq!(loaded.comment, "Water gauges");
        assert_eq!(loaded.columns[0].default, "AUTO_INCREMENT");
        assert_eq!(loaded.columns[1].default, "'none'");
        assert_eq!(loaded.columns[1].comment, "Gauge code");
        assert_eq!(loaded.constraints.len(), 3);
        assert!(forms.alter_table(&loaded, &loaded, quote).is_empty());

        let mut new = loaded.clone();
        new.name = "water_gauges".into();
        new.columns[1].name = "gauge_code".into();
        new.columns[1].length = "12".into();
        new.columns[1].comment = "The gauge's code".into();
        new.columns.insert(
            2,
            ColumnDef {
                nullable: true,
                length: "200".into(),
                ..column("note", "varchar")
            },
        );
        new.constraints.retain(|c| c.kind != ConstraintKind::Check);
        new.constraints.push(ConstraintDef {
            name: "water_gauges_station_fk".into(),
            kind: ConstraintKind::ForeignKey,
            columns: vec!["station_id".into()],
            ref_schema: "waterdata".into(),
            ref_table: "stations".into(),
            ref_columns: vec!["station_id".into()],
            on_delete: "SET NULL".into(),
            ..Default::default()
        });
        let unique = new
            .constraints
            .iter_mut()
            .find(|c| c.kind == ConstraintKind::Unique)
            .unwrap();
        unique.name = "water_gauges_code".into();
        unique.columns = vec!["gauge_code".into()];
        new.comment = "Gauges on rivers".into();
        let grantee = if dialect == Dialect::MariaDb {
            "hydro_readers"
        } else {
            "hydro_readers@%"
        };
        new.grants = vec![Grant {
            grantee: grantee.into(),
            privileges: [(Privilege::Select, false), (Privilege::Update, false)].into(),
        }];
        let altered = forms.alter_table(&loaded, &new, quote);
        println!("{}", wds_catalog::script(&altered, ""));
        run(&conn, &altered);
        let reloaded = load("water_gauges");
        assert_eq!(reloaded.comment, "Gauges on rivers");
        assert_eq!(reloaded.columns[1].name, "gauge_code");
        assert_eq!(reloaded.columns[1].length, "12");
        assert_eq!(reloaded.columns[1].default, "'none'");
        assert_eq!(reloaded.columns[1].comment, "The gauge's code");
        assert_eq!(reloaded.columns[2].name, "note");
        assert_eq!(reloaded.columns.len(), 5);
        let fk = reloaded
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::ForeignKey)
            .expect("foreign key");
        assert_eq!(fk.on_delete, "SET NULL");
        assert!(
            reloaded
                .constraints
                .iter()
                .any(|c| c.name == "water_gauges_code")
        );
        assert!(
            !reloaded
                .constraints
                .iter()
                .any(|c| c.kind == ConstraintKind::Check)
        );
        assert_eq!(reloaded.grants, new.grants);
        assert!(forms.alter_table(&reloaded, &reloaded, quote).is_empty());

        // An index: created, renamed, commented, dropped.
        let index = IndexDef {
            schema: DB.into(),
            name: "gauges_level".into(),
            table: "water_gauges".into(),
            method: "BTREE".into(),
            columns: vec![IndexColumn {
                name: "level".into(),
                expression: false,
                descending: true,
            }],
            ..Default::default()
        };
        run(&conn, &forms.create_index(&index, quote));
        let index_def = |name: &str| {
            let rows = read_all(&conn, &forms.index_reads(DB, "water_gauges", name));
            forms.index_def(DB, "water_gauges", name, &rows)
        };
        let loaded_index = index_def("gauges_level").expect("index");
        assert!(loaded_index.columns[0].descending);
        let mut renamed = loaded_index.clone();
        renamed.name = "water_gauges_level".into();
        let statements = forms.alter_index(&loaded_index, &renamed, "", quote);
        run(&conn, &statements);
        let mut commented = index_def("water_gauges_level").expect("renamed index");
        let before = commented.clone();
        commented.comment = "By level".into();
        run(&conn, &forms.alter_index(&before, &commented, "", quote));
        assert_eq!(
            index_def("water_gauges_level").expect("index").comment,
            "By level"
        );
        run(
            &conn,
            &[forms.drop_index(DB, "water_gauges", "water_gauges_level", quote)],
        );

        // Column grants.
        let granted = vec![ColumnGrant {
            column: "level".into(),
            privileges: BTreeMap::from([
                (Privilege::Insert, false),
                (Privilege::References, false),
            ]),
        }];
        let statements =
            forms.alter_column_grants(DB, "water_gauges", grantee, &[], &granted, quote);
        println!("{}", wds_catalog::script(&statements, ""));
        run(&conn, &statements);
        let read = rows(&conn, forms.column_grants(), &[DB, "water_gauges", grantee]);
        assert_eq!(forms.column_grant_list(&read), granted);
        let revoked = forms.alter_column_grants(DB, "water_gauges", grantee, &granted, &[], quote);
        run(&conn, &revoked);
        assert!(rows(&conn, forms.column_grants(), &[DB, "water_gauges", grantee]).is_empty());

        // A view: created, altered, renamed, dropped.
        let created = forms.create_view(
            DB,
            "high",
            "AS\nSELECT id, level FROM wds_form_test.water_gauges WHERE level > 100",
            "",
            false,
            quote,
        );
        run(&conn, &created);
        let view_def = |name: &str| {
            let rows = read_all(&conn, &forms.view_reads(DB, name));
            forms.view_def(DB, name, &rows, quote)
        };
        let view = view_def("high").expect("view");
        println!("{}", view.source);
        assert!(view.source.starts_with("ALTER VIEW wds_form_test.high AS"));
        let mut changed = view.clone();
        changed.source = view.source.replace("100", "200");
        changed.name = "very_high".into();
        let statements = forms.alter_view(&view, &changed, quote);
        println!("{}", wds_catalog::script(&statements, ""));
        run(&conn, &statements);
        let altered = view_def("very_high").expect("renamed view");
        assert!(altered.source.contains("200"));
        run(&conn, &[forms.drop_view(DB, "very_high", false, quote)]);

        // Constraints dropped by name, as the tree drops them. The primary
        // key stays: it holds the AUTO_INCREMENT column.
        for name in ["water_gauges_station_fk", "water_gauges_code"] {
            run(
                &conn,
                &[forms.drop_constraint(DB, "water_gauges", name, quote)],
            );
        }
        let left: Vec<String> = load("water_gauges")
            .constraints
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(left, ["PRIMARY"]);

        run(&conn, &[forms.drop_table(DB, "water_gauges", quote)]);
        let left = rows(
            &conn,
            "select table_name from information_schema.tables where table_schema = ?",
            &[DB],
        );
        assert!(left.is_empty(), "{left:?}");

        run(&setup, &[forms.drop_schema(DB, quote)]);
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn completion_lists() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let queries = dialect.completion();
        let keywords = rows(&conn, queries.keywords, &[]);
        assert!(
            keywords
                .iter()
                .any(|row| row[0].as_deref() == Some("SELECT"))
        );
        let schemas = rows(&conn, queries.schemas, &[]);
        assert!(
            schemas
                .iter()
                .any(|row| row[0].as_deref() == Some("waterdata"))
        );
        let objects = rows(&conn, queries.objects, &["waterdata"; 2]);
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
            "level_status function",
            "station_stats procedure",
        ] {
            assert!(names.contains(&expected.to_owned()), "{expected}");
        }
        let columns = rows(&conn, queries.columns, &["waterdata", "stations"]);
        assert_eq!(columns[2][1].as_deref(), Some("varchar(60)"));
    }
}

/// Script Object of the server's tablespaces and sessions.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_tablespaces_and_sessions() {
    use wds_catalog::scripts::{Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "mysql");
        let scripts = dialect.scripts();
        let o = options(false);
        let script = |folder, name: &str, verb| {
            let object = Scripted {
                folder: Some(folder),
                schema: String::new(),
                name: name.into(),
                table: String::new(),
            };
            let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
            scripts.script(&object, verb, &rows, &o).unwrap()
        };
        assert_eq!(script(Folder::Processes, "5", Verb::Drop), ["KILL 5"]);
        if dialect == Dialect::MySql {
            assert_eq!(
                script(Folder::Tablespaces, "hydro_ts", Verb::Create),
                ["CREATE TABLESPACE hydro_ts ADD DATAFILE 'hydro_ts.ibd' ENGINE=InnoDB"]
            );
            assert_eq!(
                script(Folder::Tablespaces, "hydro_ts", Verb::Drop),
                ["DROP TABLESPACE hydro_ts"]
            );
        }
    }
}

/// A role and a user: created, read back, altered and dropped as the
/// Security forms do it; the user logs in with its new password.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn accounts_create_alter_and_drop() {
    use wds_catalog::accounts::{AccountDef, ObjectGrant};
    use wds_catalog::table::Privilege::*;
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "mysql");
        let accounts = dialect.accounts().expect("accounts");
        let quote = Quote::Needed;
        let maria = dialect == Dialect::MariaDb;
        // MariaDB grants a role only with its admin option, which the
        // role's creator has: the test makes its own.
        let (role, base) = if maria {
            ("wds_role", "wds_base")
        } else {
            ("wds_role@%", "wds_base@%")
        };
        let user = "wds_user@%";
        for (account, is_role) in [(user, false), (role, true), (base, true)] {
            let exists = if is_role {
                "ROLE IF EXISTS"
            } else {
                "USER IF EXISTS"
            };
            let name = wds_catalog::mysql::ddl::account(account);
            run(&conn, &[format!("DROP {exists} {name}")]);
        }
        let load = |account: &str, is_role| {
            let rows = read_all(&conn, &accounts.reads(account));
            accounts.account_def(account, is_role, &rows)
        };
        run(
            &conn,
            &[format!(
                "CREATE ROLE {}",
                wds_catalog::mysql::ddl::account(base)
            )],
        );
        let lists = read_all(&conn, &accounts.lists());
        assert!(lists[0].iter().any(|r| r[0].as_deref() == Some(base)));
        assert!(
            lists[1]
                .iter()
                .any(|r| r[0].as_deref() == Some("waterdata"))
        );

        let def = AccountDef {
            name: "wds_role".into(),
            role: true,
            roles: vec![base.into()],
            access: [
                (String::new(), [(Process, false)].into()),
                (
                    "waterdata".into(),
                    [(Select, false), (ShowView, false)].into(),
                ),
            ]
            .into(),
            ..Default::default()
        };
        let created = accounts.create(&def, quote);
        println!("{}", wds_catalog::script(&created, ""));
        run(&conn, &created);
        let loaded = load(role, true);
        assert_eq!(loaded.account(), role);
        assert_eq!(loaded.roles, def.roles);
        assert_eq!(loaded.access, def.access);

        let mut changed = loaded.clone();
        changed.roles.clear();
        changed.access.remove("");
        changed
            .access
            .insert("waterdata".into(), [(Select, true)].into());
        let altered = accounts.alter(&loaded, &changed, quote);
        println!("{}", wds_catalog::script(&altered, ""));
        run(&conn, &altered);
        assert_eq!(load(role, true).access, changed.access);
        assert!(load(role, true).roles.is_empty());

        // Object privileges, table and procedure.
        let grants = |kind| {
            let rows = read_all(&conn, &accounts.object_reads(role, "waterdata", kind));
            accounts.object_grants(&rows)
        };
        let tables = grants(Folder::Tables);
        assert!(
            tables
                .iter()
                .any(|g| g.object == "stations" && g.privileges.is_empty())
        );
        let mut new_tables = tables.clone();
        let stations = new_tables
            .iter_mut()
            .find(|g| g.object == "stations")
            .unwrap();
        stations.privileges = [(Select, false), (Update, false)].into();
        let statements = accounts.alter_objects(
            role,
            "waterdata",
            Folder::Tables,
            &tables,
            &new_tables,
            quote,
        );
        assert_eq!(statements.len(), 1, "{statements:?}");
        run(&conn, &statements);
        assert_eq!(grants(Folder::Tables), new_tables);
        let procedure = vec![ObjectGrant {
            object: "station_stats".into(),
            privileges: [(Execute, false)].into(),
        }];
        let before = grants(Folder::Procedures);
        run(
            &conn,
            &accounts.alter_objects(
                role,
                "waterdata",
                Folder::Procedures,
                &before,
                &procedure,
                quote,
            ),
        );
        assert!(grants(Folder::Procedures).contains(&procedure[0]));

        // A user with the role and a password, which it logs in with.
        let def = AccountDef {
            name: "wds_user".into(),
            host: "%".into(),
            password: "First_2026".into(),
            roles: vec![role.into()],
            ..Default::default()
        };
        run(&conn, &accounts.create(&def, quote));
        let loaded = load(user, false);
        assert_eq!(loaded.roles, [role]);
        let renewed = AccountDef {
            password: "Second_2026".into(),
            ..loaded.clone()
        };
        run(&conn, &accounts.alter(&loaded, &renewed, quote));
        let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
        let port = if maria { 3307 } else { 3306 };
        let login = wds_jdbc::connect(&ConnectOptions {
            url: format!(
                "jdbc:{}://{host}:{port}/",
                if maria { "mariadb" } else { "mysql" }
            ),
            user: Some("wds_user".into()),
            password: Some("Second_2026".into()),
            drivers_dir: drivers::default_drivers_dir(),
            ..Default::default()
        });
        if let Err(err) = &login {
            panic!("the new password logs in: {err}");
        }
        drop(login);

        run(
            &conn,
            &[
                accounts.drop(user, false),
                accounts.drop(role, true),
                accounts.drop(base, true),
            ],
        );
        let users = rows(&conn, dialect.catalog().roles(false, true), &[]);
        assert!(!users.iter().any(|r| r[0].as_deref() == Some(user)));
    }
}

/// Triggers through the forms: created from the new body, read back,
/// changed, renamed and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn creates_alters_and_drops_triggers() {
    use wds_catalog::Kind;
    use wds_catalog::forms::TriggerDef;
    const DB: &str = "wds_trigger_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let setup = connect(dialect, "waterdata");
        let forms = dialect.forms();
        let quote = Quote::Needed;
        run(
            &setup,
            &[
                format!("drop database if exists {DB}"),
                forms.create_schema(DB, quote),
            ],
        );
        let conn = connect(dialect, DB);
        run(
            &conn,
            &["create table gauges (id int, level decimal(9, 2))".to_owned()],
        );
        let load = |name: &str| {
            let rows = read_all(
                &conn,
                &forms.trigger_reads(Kind::Trigger, DB, "gauges", name),
            );
            forms.trigger_def(Kind::Trigger, DB, "gauges", name, &rows, quote)
        };
        let def = TriggerDef {
            schema: DB.into(),
            table: "gauges".into(),
            name: "first".into(),
            body: forms
                .new_trigger_body(Kind::Trigger, DB, "gauges", quote)
                .replace("BEGIN\nEND", "SET NEW.level = NEW.level"),
        };
        run(&conn, &[forms.create_trigger(Kind::Trigger, &def, quote)]);
        let created = load("first").expect("created");
        println!("{dialect:?}: {}", created.body);
        assert!(
            created
                .body
                .starts_with("BEFORE INSERT ON gauges\nFOR EACH ROW\n")
        );

        let changed = TriggerDef {
            body: created.body.replace("INSERT", "UPDATE"),
            ..created.clone()
        };
        run(
            &conn,
            &forms.alter_trigger(Kind::Trigger, &created, &changed, quote),
        );
        let altered = load("first").expect("altered");
        assert!(
            altered.body.starts_with("BEFORE UPDATE"),
            "{}",
            altered.body
        );

        let renamed = TriggerDef {
            name: "second".into(),
            ..altered.clone()
        };
        run(
            &conn,
            &forms.alter_trigger(Kind::Trigger, &altered, &renamed, quote),
        );
        assert_eq!(load("first"), None);
        assert_eq!(load("second").expect("renamed").body, altered.body);
        assert!(
            labels(
                dialect,
                &children(dialect, &conn, &folder(DB, Folder::Triggers))
            )
            .contains(&"second [gauges]".to_owned())
        );

        run(
            &conn,
            &[forms.drop_trigger(Kind::Trigger, DB, "gauges", "second", quote)],
        );
        assert_eq!(load("second"), None);
        run(&setup, &[format!("drop database {DB}")]);
    }
}

/// Every column of the sample, as the table form loads it, has only the
/// length, precision and scale its type takes: the form drops the others.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sample_columns_take_their_modifiers() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let forms = dialect.forms();
        let tables = children(dialect, &conn, &folder("waterdata", Folder::Tables));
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
        println!("{dialect:?}: {checked} columns");
        assert!(checked > 20);
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn database_properties_fill_their_pages() {
    for dialect in DIALECTS {
        let properties = dialect.forms().database_pages("mysql", "waterdata");
        let conn = connect(dialect, &properties.run_in);
        let pages = read_all(&conn, &properties.reads);
        for (page, rows) in properties.pages.iter().zip(&pages) {
            for row in rows {
                assert_eq!(row.len(), page.content.columns(), "{}: {row:?}", page.title);
            }
        }
        let general = &pages[0][0];
        assert_eq!(general[0].as_deref(), Some("waterdata"));
        assert_eq!(general[1].as_deref(), Some("utf8mb4"), "{dialect:?}");
        assert!(
            pages[1]
                .iter()
                .any(|row| row[0].as_deref() == Some("measurements"))
        );
        assert!(
            pages[2]
                .iter()
                .any(|row| row[1].as_deref() == Some("SELECT"))
        );
        assert_eq!(pages[3][0][0].as_deref(), Some("measurements"));
        assert_eq!(pages[4].len(), 1);
    }
}

/// Script Object of every trigger of the sample: its CREATE makes a copy
/// under another name, which its DROP then drops.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_triggers() {
    use wds_catalog::scripts::{Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let scripts = dialect.scripts();
        let o = options(false);
        let mut scripted = 0;
        for child in children(dialect, &conn, &folder("waterdata", Folder::Triggers)) {
            let Node::Object {
                schema,
                name,
                table,
                ..
            } = &child.node
            else {
                continue;
            };
            let script = |name: &str, verb| {
                let object = Scripted {
                    folder: Some(Folder::Triggers),
                    schema: schema.clone(),
                    name: name.into(),
                    table: table.clone(),
                };
                let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
                scripts
                    .script(&object, verb, &rows, &o)
                    .unwrap_or_else(|err| panic!("{object:?} {verb:?}: {err}"))
            };
            let copy = format!("{name}_copy");
            let create = script(name, Verb::Create);
            assert_eq!(create.len(), 1, "{create:?}");
            let create = create[0].replacen(name.as_str(), &copy, 1);
            assert!(
                create.starts_with(&format!("CREATE TRIGGER {copy} ")),
                "{create}"
            );
            run(&conn, &[create]);
            if scripts
                .scripted(Some(Folder::Triggers))
                .contains(&Verb::CreateOrReplace)
            {
                let replace = script(&copy, Verb::CreateOrReplace);
                common::says_what_it_does(Verb::CreateOrReplace, &replace);
                run(&conn, &replace);
            }
            run(&conn, &script(&copy, Verb::Drop));
            scripted += 2;
        }
        assert!(scripted >= 8, "{dialect:?}: {scripted} scripts");
    }
}

/// A view expands like a table: its columns, and what it reads under
/// Dependencies.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn views_list_their_parts() {
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let view = Node::Object {
            db: "waterdata".into(),
            schema: "waterdata".into(),
            folder: Folder::Views,
            name: "active_stations".into(),
            table: String::new(),
        };
        let parts = children(dialect, &conn, &view);
        assert_eq!(labels(dialect, &parts), ["Columns", "Dependencies"]);
        let dependencies = labels(dialect, &children(dialect, &conn, &parts[1].node));
        println!("{dialect:?}: {dependencies:?}");
        assert_eq!(dependencies, ["Referenced By", "stations"]);
    }
}

/// MariaDB's sequences through the forms: the sample's read back with its
/// cache; one created, retyped, restarted, renamed, commented, granted and
/// dropped. MySQL has none.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sequences_through_the_forms() {
    use wds_catalog::forms::SequenceDef;
    use wds_catalog::table::{Grant, Privilege};
    const DB: &str = "wds_sequence_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    assert!(!Dialect::MySql.forms().has_sequences());
    let dialect = Dialect::MariaDb;
    let forms = dialect.forms();
    let quote = Quote::Needed;
    let conn = connect(dialect, "waterdata");
    let load = |db: &str, name: &str| {
        let rows = read_all(&conn, &forms.sequence_reads(db, name));
        forms.sequence_def(db, name, &rows)
    };
    // Reading a missing one fails: its cache is read from it.
    let exists = |name: &str| {
        let sql = "select 1 from information_schema.sequences where sequence_schema = ? and sequence_name = ?";
        !rows(&conn, sql, &[DB, name]).is_empty()
    };
    let sample = load("waterdata", "alert_number_seq").expect("sample sequence");
    println!("{sample:?}");
    assert_eq!(
        (sample.start.as_str(), sample.cache.as_str()),
        ("1000", "20")
    );

    run(
        &conn,
        &[
            format!("drop database if exists {DB}"),
            forms.create_schema(DB, quote),
        ],
    );
    let def = SequenceDef {
        schema: DB.into(),
        name: "gauge_seq".into(),
        data_type: "bigint".into(),
        start: "10".into(),
        increment: "10".into(),
        maximum: "100000".into(),
        cache: "5".into(),
        comment: "Gauge numbers".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_sequence(&def, quote));
    let created = load(DB, "gauge_seq").expect("created");
    println!("{created:?}");
    assert_eq!(created.cache, "5");
    assert_eq!(created.maximum, "100000");
    assert_eq!(created.comment, "Gauge numbers");

    let changed = SequenceDef {
        name: "gauge_no_seq".into(),
        data_type: "int".into(),
        increment: "1".into(),
        cache: "50".into(),
        restart: "500".into(),
        cycle: true,
        comment: "Renamed".into(),
        grants: vec![Grant {
            grantee: "hydro_readers".into(),
            privileges: [(Privilege::Select, false)].into(),
        }],
        ..created.clone()
    };
    let statements = forms.alter_sequence(&created, &changed, quote).unwrap();
    println!("{statements:?}");
    run(&conn, &statements);
    assert!(!exists("gauge_seq"));
    let altered = load(DB, "gauge_no_seq").expect("renamed");
    println!("{altered:?}");
    assert_eq!(altered.data_type, "int");
    assert_eq!(altered.cache, "50");
    assert!(altered.cycle);
    assert_eq!(altered.comment, "Renamed");
    assert!(altered.grants.iter().any(|g| g.grantee == "hydro_readers"));
    let next = rows(
        &conn,
        &format!("select cast(nextval({DB}.gauge_no_seq) as char)"),
        &[],
    );
    assert_eq!(next[0][0].as_deref(), Some("500"));
    assert!(
        forms
            .alter_sequence(&altered, &altered, quote)
            .unwrap()
            .is_empty()
    );

    run(&conn, &[forms.drop_sequence(DB, "gauge_no_seq", quote)]);
    assert!(!exists("gauge_no_seq"));
    run(&conn, &[forms.drop_schema(DB, quote)]);
}

/// Every Script Object of MariaDB's sample sequence: CREATE run as a copy
/// and dropped, ALTER run as it is.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_sequences() {
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dialect = Dialect::MariaDb;
    let conn = connect(dialect, "waterdata");
    let scripts = dialect.scripts();
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let object = Scripted {
        folder: Some(Folder::Sequences),
        schema: "waterdata".into(),
        name: "alert_number_seq".into(),
        table: String::new(),
    };
    run(
        &conn,
        &["drop sequence if exists waterdata.alert_number_seq_copy".into()],
    );
    for &verb in scripts.scripted(Some(Folder::Sequences)) {
        let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
        let statements = scripts
            .script(&object, verb, &rows, &o)
            .unwrap_or_else(|err| panic!("{verb:?}: {err}"));
        println!("{verb:?}: {statements:?}");
        common::says_what_it_does(verb, &statements);
        match verb {
            Verb::Create => {
                let copy: Vec<String> = statements
                    .iter()
                    .map(|s| s.replace("alert_number_seq", "alert_number_seq_copy"))
                    .collect();
                run(&conn, &copy);
                run(
                    &conn,
                    &["drop sequence waterdata.alert_number_seq_copy".into()],
                );
            }
            Verb::Alter => run(&conn, &statements),
            Verb::Drop => assert_eq!(statements, ["DROP SEQUENCE waterdata.alert_number_seq"]),
            _ => {}
        }
    }
    assert!(
        Dialect::MySql
            .scripts()
            .scripted(Some(Folder::Sequences))
            .is_empty()
    );
}

/// Each sample routine read back as the forms show it and made again in a
/// test database; a procedure and a function created, altered, renamed and
/// granted, then scripted and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn routines_through_the_forms() {
    use wds_catalog::forms::RoutineDef;
    use wds_catalog::scripts::{Scripted, Verb};
    use wds_catalog::table::{Grant, Privilege};
    const DB: &str = "wds_routine_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = Quote::Needed;
    for dialect in DIALECTS {
        let forms = dialect.forms();
        let conn = connect(dialect, "waterdata");
        let load = |db: &str, folder: Folder, name: &str| -> Result<RoutineDef, String> {
            let rows = read_all(&conn, &forms.routine_reads(db, name));
            forms.routine_def(folder, db, name, &rows, quote)
        };
        run(
            &conn,
            &[
                format!("drop database if exists {DB}"),
                forms.create_schema(DB, quote),
            ],
        );
        for folder in [Folder::Procedures, Folder::Functions] {
            for child in children(dialect, &conn, &self::folder("waterdata", folder)) {
                let name = dialect.label(&child.node);
                let sample = load("waterdata", folder, &name).expect("sample routine");
                let copy = sample.source.replacen("waterdata.", &format!("{DB}."), 1);
                run(&conn, std::slice::from_ref(&copy));
                let made = load(DB, folder, &name).expect("copy");
                assert_eq!(made.source, copy, "{dialect:?} {name}");
            }
        }

        let source = forms.new_routine_source(Folder::Procedures).unwrap();
        run(
            &conn,
            &forms.create_routine(Folder::Procedures, DB, "gauge_note", source, quote),
        );
        let source = forms.new_routine_source(Folder::Functions).unwrap();
        run(
            &conn,
            &forms.create_routine(Folder::Functions, DB, "gauge_twice", source, quote),
        );
        let created = load(DB, Folder::Procedures, "gauge_note").expect("created");
        println!("{dialect:?} {}", created.source);
        let gauge_feed = Grant {
            grantee: "gauge_feed@%".into(),
            privileges: [(Privilege::Execute, false)].into(),
        };
        let granted = RoutineDef {
            source: created
                .source
                .replace("SELECT p_value", "SELECT p_value + 1"),
            grants: vec![gauge_feed.clone()],
            ..created.clone()
        };
        let statements = forms.alter_routine(&created, &granted, quote);
        println!("{statements:?}");
        run(&conn, &statements);
        let altered = load(DB, Folder::Procedures, "gauge_note").expect("altered");
        assert!(altered.source.contains("p_value + 1"));
        assert_eq!(altered.grants, std::slice::from_ref(&gauge_feed));

        // A body that does not compile leaves the routine as it was.
        let broken = RoutineDef {
            source: altered.source.replace("p_value + 1", "p_value +"),
            ..altered.clone()
        };
        let statements = forms.alter_routine(&altered, &broken, quote);
        assert!(
            statements
                .iter()
                .any(|sql| conn.execute(sql, None).is_err())
        );
        assert_eq!(
            load(DB, Folder::Procedures, "gauge_note").expect("kept"),
            altered
        );

        let renamed = RoutineDef {
            name: "gauge_remark".into(),
            ..altered.clone()
        };
        run(&conn, &forms.alter_routine(&altered, &renamed, quote));
        assert!(load(DB, Folder::Procedures, "gauge_note").is_err());
        let moved = load(DB, Folder::Procedures, "gauge_remark").expect("renamed");
        assert!(moved.source.contains(&format!("{DB}.gauge_remark(")));
        assert_eq!(moved.grants, [gauge_feed]);
        assert!(forms.alter_routine(&moved, &moved, quote).is_empty());

        let scripts = dialect.scripts();
        let o = options(false);
        for (folder, name) in [
            (Folder::Procedures, "gauge_remark"),
            (Folder::Functions, "gauge_twice"),
        ] {
            let object = Scripted {
                folder: Some(folder),
                schema: DB.into(),
                name: name.into(),
                table: String::new(),
            };
            for &verb in scripts.scripted(Some(folder)) {
                let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
                let statements = scripts
                    .script(&object, verb, &rows, &o)
                    .unwrap_or_else(|err| panic!("{verb:?}: {err}"));
                println!("{dialect:?} {verb:?}: {statements:?}");
                common::says_what_it_does(verb, &statements);
                if matches!(verb, Verb::CreateOrReplace | Verb::Revoke | Verb::Grant) {
                    run(&conn, &statements);
                }
                if verb == Verb::Alter {
                    let kept = load(DB, folder, name).expect("made again");
                    assert_eq!(kept.grants.is_empty(), folder == Folder::Functions);
                }
            }
            run(&conn, &[forms.drop_routine(folder, DB, name, quote)]);
            assert!(load(DB, folder, name).is_err());
        }
        run(&conn, &[forms.drop_schema(DB, quote)]);
    }
}

/// A test database's character set, collation and MySQL's read only or
/// MariaDB's comment changed by Alter Database.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn alters_databases() {
    const DB: &str = "wds_alter_db";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = Quote::Needed;
    for dialect in DIALECTS {
        let forms = dialect.forms();
        let conn = connect(dialect, "mysql");
        run(
            &conn,
            &[
                format!("drop database if exists {DB}"),
                format!("create database {DB} character set latin1"),
            ],
        );
        let settings = forms.database_settings();
        let load = || {
            wds_catalog::forms::setting_values(
                settings,
                &read_all(&conn, &forms.database_setting_reads(DB)),
            )
        };
        let old = load();
        assert_eq!(old.get("charset").map(String::as_str), Some("latin1"));
        let mut new = old.clone();
        new.insert("charset".into(), "utf8mb4".into());
        new.insert("collation".into(), "utf8mb4_bin".into());
        let extra = if dialect == Dialect::MariaDb {
            "comment"
        } else {
            "read_only"
        };
        new.insert(
            extra.into(),
            if extra == "comment" {
                "Gauges".into()
            } else {
                "1".into()
            },
        );
        let statements = forms.alter_database(DB, &old, &new, quote);
        println!("{dialect:?} {statements:?}");
        run(&conn, &statements);
        assert_eq!(load(), new);
        if dialect == Dialect::MySql {
            run(&conn, &[format!("alter database {DB} read only = 0")]);
        }
        run(&conn, &[format!("drop database {DB}")]);
    }
}

/// The sample events read back and made again as copies; an event made,
/// renamed, rescheduled, disabled, scripted and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn events_through_the_forms() {
    use wds_catalog::forms::EventDef;
    use wds_catalog::scripts::Scripted;
    const DB: &str = "wds_event_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let quote = Quote::Needed;
    for dialect in DIALECTS {
        let forms = dialect.forms();
        let conn = connect(dialect, "waterdata");
        let load = |db: &str, name: &str| {
            forms.event_def(db, name, &read_all(&conn, &forms.event_reads(db, name)))
        };
        run(
            &conn,
            &[
                format!("drop database if exists {DB}"),
                forms.create_schema(DB, quote),
            ],
        );
        for name in ["purge_station_audit", "refresh_daily_summary_nightly"] {
            let sample = load("waterdata", name).expect("sample event");
            println!("{dialect:?} {sample:?}");
            let copy = EventDef {
                schema: DB.into(),
                status: "DISABLE".into(),
                ..sample.clone()
            };
            run(&conn, &forms.create_event(&copy, quote));
            assert_eq!(load(DB, name).expect("copy"), copy);
        }
        let def = EventDef {
            schema: DB.into(),
            name: "wds_tick".into(),
            schedule: "EVERY 1 HOUR STARTS '2030-01-01 00:00:00'".into(),
            status: "DISABLE".into(),
            comment: "Ticks".into(),
            body: "do sleep(0)".into(),
            ..EventDef::default()
        };
        run(&conn, &forms.create_event(&def, quote));
        assert_eq!(load(DB, "wds_tick").expect("made"), def);
        let changed = EventDef {
            name: "wds_tock".into(),
            schedule: "AT '2031-06-01 12:00:00'".into(),
            preserve: true,
            comment: "Tocks".into(),
            ..def.clone()
        };
        let statements = forms.alter_event(&def, &changed, quote);
        println!("{statements:?}");
        run(&conn, &statements);
        assert!(load(DB, "wds_tick").is_none());
        assert_eq!(load(DB, "wds_tock").expect("altered"), changed);
        let scripts = dialect.scripts();
        let object = Scripted {
            folder: Some(Folder::Events),
            schema: DB.into(),
            name: "wds_tock".into(),
            table: String::new(),
        };
        let o = options(false);
        for &verb in scripts.scripted(Some(Folder::Events)) {
            let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
            let statements = scripts.script(&object, verb, &rows, &o).unwrap();
            println!("{verb:?}: {statements:?}");
            common::says_what_it_does(verb, &statements);
            if verb == wds_catalog::scripts::Verb::Alter {
                run(&conn, &statements);
            }
        }
        run(
            &conn,
            &[
                forms.drop_event(DB, "wds_tock", quote),
                forms.drop_schema(DB, quote),
            ],
        );
    }
}

/// MariaDB's sample package read back and made again as a copy; a package
/// made with its body, its specification and body changed, renamed,
/// granted, scripted and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn mariadb_packages_through_the_forms() {
    use wds_catalog::forms::RoutineDef;
    use wds_catalog::scripts::{Scripted, Verb};
    use wds_catalog::table::{Grant, Privilege};
    const DB: &str = "wds_package_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dialect = Dialect::MariaDb;
    assert!(!Dialect::MySql.forms().has_body(Folder::Packages));
    let forms = dialect.forms();
    assert!(forms.has_body(Folder::Packages));
    let quote = Quote::Needed;
    let conn = connect(dialect, "waterdata");
    let load = |db: &str, name: &str| -> Result<RoutineDef, String> {
        let rows = read_all(&conn, &forms.routine_reads(db, name));
        forms.routine_def(Folder::Packages, db, name, &rows, quote)
    };
    run(
        &conn,
        &[
            format!("drop database if exists {DB}"),
            forms.create_schema(DB, quote),
        ],
    );

    let sample = load("waterdata", "alert_desk").expect("sample package");
    println!("{}\n{}", sample.source, sample.body);
    assert!(
        sample
            .source
            .starts_with("CREATE OR REPLACE PACKAGE waterdata.alert_desk")
    );
    assert!(
        sample
            .body
            .starts_with("CREATE OR REPLACE PACKAGE BODY waterdata.alert_desk")
    );
    assert_eq!(sample.grants.len(), 1);
    let copy = |source: &str| source.replacen("waterdata.", &format!("{DB}."), 1);
    run(&conn, &[copy(&sample.source), copy(&sample.body)]);
    let made = load(DB, "alert_desk").expect("copy");
    assert_eq!(
        (made.source.as_str(), made.body.as_str()),
        (copy(&sample.source).as_str(), copy(&sample.body).as_str())
    );

    let spec = forms.new_routine_source(Folder::Packages).unwrap();
    let body = forms.new_body(Folder::Packages);
    run(
        &conn,
        &forms.create_with_body(Folder::Packages, DB, "desk", spec, body, quote),
    );
    let made = load(DB, "desk").expect("made");
    let feed = Grant {
        grantee: "gauge_feed@%".into(),
        privileges: [(Privilege::Execute, false)].into(),
    };
    let changed = RoutineDef {
        source: made.source.replace(
            "PROCEDURE run();",
            "PROCEDURE run();\n    FUNCTION twice(p INT) RETURNS INT;",
        ),
        body: made.body.replace(
            "    BEGIN\n    END;",
            "    BEGIN\n    END;\n    FUNCTION twice(p INT) RETURNS INT\n    RETURN p * 2;",
        ),
        grants: vec![feed.clone()],
        ..made.clone()
    };
    let statements = forms.alter_routine(&made, &changed, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    let twice = rows(&conn, &format!("select {DB}.desk.twice(21)"), &[]);
    assert_eq!(twice[0][0].as_deref(), Some("42"));
    let altered = load(DB, "desk").expect("altered");
    assert_eq!(altered.grants, std::slice::from_ref(&feed));

    let renamed = RoutineDef {
        name: "counter".into(),
        ..altered.clone()
    };
    let statements = forms.alter_routine(&altered, &renamed, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert!(load(DB, "desk").is_err());
    let moved = load(DB, "counter").expect("renamed");
    assert!(moved.body.contains("RETURN p * 2"));
    assert_eq!(moved.grants, std::slice::from_ref(&feed));

    let scripts = dialect.scripts();
    let object = Scripted {
        folder: Some(Folder::Packages),
        schema: DB.into(),
        name: "counter".into(),
        table: String::new(),
    };
    let o = options(false);
    for &verb in scripts.scripted(Some(Folder::Packages)) {
        let rows = read_all(&conn, &scripts.reads(&object, verb, &o));
        let statements = scripts.script(&object, verb, &rows, &o).unwrap();
        println!("{verb:?}: {statements:?}");
        common::says_what_it_does(verb, &statements);
        if matches!(verb, Verb::CreateOrReplace | Verb::Revoke | Verb::Grant) {
            run(&conn, &statements);
        }
        if verb == Verb::Create {
            assert_eq!(statements.len(), 2);
        }
    }
    run(
        &conn,
        &[
            forms.drop_routine(Folder::Packages, DB, "counter", quote),
            forms.drop_schema(DB, quote),
        ],
    );
}

/// Schema Script Generator: every object of the sample database, scripted
/// without its database's name in its order, runs in an empty one.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn schema_script_runs_in_an_empty_database() {
    use wds_catalog::schema_script::{self, Settings};
    use wds_catalog::scripts::Scripted;
    const TARGET: &str = "wds_script_test";
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let mut objects = Vec::new();
        for f in schema_script::folders(dialect) {
            for child in children(dialect, &conn, &folder("waterdata", f)) {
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
        let o = ScriptOptions {
            qualify: false,
            ..options(true)
        };
        let settings = Settings::default();
        let plan = schema_script::plan(dialect, &objects, &settings, &o, "waterdata", None);
        let read = read_all(&conn, &plan.reads);
        let statements = plan.statements(dialect, &o, &read);
        println!("{dialect:?}\n{}", wds_catalog::script(&statements, ""));

        run(
            &conn,
            &[
                format!("DROP DATABASE IF EXISTS {TARGET}"),
                format!("CREATE DATABASE {TARGET}"),
            ],
        );
        let target = connect(dialect, TARGET);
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
        let made = |db: &str| {
            rows(
                &conn,
                "select concat(table_type, ' ', table_name) from information_schema.tables \
                 where table_schema = ? \
                 union all select concat(routine_type, ' ', routine_name) \
                 from information_schema.routines where routine_schema = ? \
                 union all select concat('TRIGGER ', trigger_name) \
                 from information_schema.triggers where trigger_schema = ? \
                 union all select concat('EVENT ', event_name) \
                 from information_schema.events where event_schema = ? \
                 order by 1",
                &[db, db, db, db],
            )
            .into_iter()
            .map(|row| row[0].clone().unwrap_or_default())
            .collect::<Vec<_>>()
        };
        let (source, made_there) = (made("waterdata"), made(TARGET));
        drop(target);
        run(&conn, &[format!("DROP DATABASE IF EXISTS {TARGET}")]);
        assert!(
            failed.is_empty(),
            "{dialect:?}: {} failed:\n{}",
            failed.len(),
            failed.join("\n")
        );
        assert_eq!(source, made_there, "{dialect:?}");
    }
}

/// A server script of a role, a user in it and a database they have
/// privileges on drops them and makes them again, with the membership, the
/// privileges and the character set; the server's own are not listed.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn server_script_drops_and_makes_again() {
    use wds_catalog::scripts::Scripted;
    use wds_catalog::server_script::{self, Settings};
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "mysql");
        let role = match dialect {
            Dialect::MariaDb => "wds_server_role",
            _ => "'wds_server_role'@'%'",
        };
        let cleanup = vec![
            "DROP DATABASE IF EXISTS wds_server_db".to_owned(),
            "DROP USER IF EXISTS 'wds_server_user'@'%'".to_owned(),
            format!("DROP ROLE IF EXISTS {role}"),
        ];
        run(&conn, &cleanup);
        run(
            &conn,
            &[
                format!("CREATE ROLE {role}"),
                "CREATE USER 'wds_server_user'@'%' IDENTIFIED BY 'x'".to_owned(),
                format!("GRANT {role} TO 'wds_server_user'@'%'"),
                "CREATE DATABASE wds_server_db CHARACTER SET latin1".to_owned(),
                format!("GRANT SELECT ON wds_server_db.* TO {role}"),
                "GRANT INSERT ON wds_server_db.* TO 'wds_server_user'@'%'".to_owned(),
            ],
        );
        let mut objects = Vec::new();
        for kind in server_script::kinds(dialect) {
            for row in rows(&conn, kind.list, &[]) {
                let name = row[1].clone().unwrap_or_default();
                assert!(
                    ![
                        "mysql",
                        "sys",
                        "root@localhost",
                        "mysql.sys@localhost",
                        "mariadb.sys@localhost"
                    ]
                    .contains(&name.as_str()),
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
        assert_eq!(objects.len(), 3, "{dialect:?}: {objects:?}");
        let o = options(true);
        let settings = Settings {
            create: true,
            drop: true,
            grants: true,
        };
        let plan = server_script::plan(dialect, &objects, &settings, &o);
        let read = read_all(&conn, &plan.reads);
        let statements = plan.statements(dialect, &objects, &settings, &o, &read);
        println!("{dialect:?}:\n{}", wds_catalog::script(&statements, ";"));
        run(&conn, &statements);
        let made = rows(
            &conn,
            "select s.default_character_set_name, d.insert_priv from information_schema.schemata s
             join mysql.db d on d.db = s.schema_name and d.user = 'wds_server_user'
             where s.schema_name = 'wds_server_db'",
            &[],
        );
        assert_eq!(
            made,
            vec![vec![Some("latin1".into()), Some("Y".into())]],
            "{dialect:?}"
        );
        let member = match dialect {
            Dialect::MariaDb => {
                "select role from mysql.roles_mapping where user = 'wds_server_user' and host = '%'"
            }
            _ => "select from_user from mysql.role_edges where to_user = 'wds_server_user'",
        };
        assert_eq!(
            rows(&conn, member, &[]),
            vec![vec![Some("wds_server_role".into())]]
        );
        run(&conn, &cleanup);
    }
}

/// A spatial value reads as WKT, longitude first.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn spatial_values_read_as_wkt() {
    let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for dialect in DIALECTS {
        let conn = connect(dialect, "waterdata");
        let location = rows(
            &conn,
            "select location from stations where code = 'DU001'",
            &[],
        );
        let text = location[0][0].clone().unwrap_or_default();
        assert!(text.starts_with("POINT(19."), "{dialect:?}: {text}");
    }
}
