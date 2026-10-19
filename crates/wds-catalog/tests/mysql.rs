//! Walks the MySQL and MariaDB object trees of the test VM, scripts and
//! re-creates the sample tables and runs the forms' statements. Needs the
//! VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test mysql -- --ignored --nocapture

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
        } else if !child.node.is_leaf() {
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
        assert!(!children(dialect, &conn, &Node::ProcessInfo).is_empty());
        for roles in children(dialect, &conn, &Node::Security) {
            let listed = labels(dialect, &children(dialect, &conn, &roles.node));
            println!("Security/{}: {listed:?}", roles.node.label());
            assert!(!listed.is_empty());
            assert!(
                !listed
                    .iter()
                    .any(|l| l.starts_with("mysql.") || l == "mariadb.sys@localhost")
            );
        }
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
                    if !matches!(verb, Verb::Grant | Verb::Revoke) {
                        assert!(!statements.is_empty(), "{object:?} {verb:?}");
                    }
                    if f == Folder::Views && verb == Verb::CreateOrReplace {
                        // Re-creates the view as it was.
                        run(&conn, &statements[..1]);
                    }
                    if f == Folder::Views && verb == Verb::Alter {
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
