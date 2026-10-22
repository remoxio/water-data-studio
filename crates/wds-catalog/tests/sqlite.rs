//! Walks the SQLite object tree of the waterdata sample, scripts every
//! object and makes them again in a database of their own. Works on a copy
//! of testenv/sqlite/waterdata.db, which testenv/sqlite/load-sample.sh
//! builds:
//!
//!     cargo test -p wds-catalog --test sqlite -- --ignored --nocapture

mod common;

use std::path::PathBuf;

use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
use wds_catalog::{Child, Dialect, Expand, Folder, Node, Quote, Row};
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, StatementResult, drivers, jvm};

const SQLITE: Dialect = Dialect::Sqlite;
const MAIN: &str = "main";

/// A copy of the sample, named for the test, so tests change none.
fn sample(test: &str) -> PathBuf {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testenv/sqlite/waterdata.db"
    );
    let copy = std::env::temp_dir().join(format!("wds-sqlite-{}-{test}.db", std::process::id()));
    std::fs::copy(source, &copy).expect("the sample is built; see testenv/README.md");
    copy
}

fn connect(file: &std::path::Path) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    wds_jdbc::connect(&ConnectOptions {
        url: format!("jdbc:sqlite:{}", file.display()),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

fn children(conn: &Connection, node: &Node) -> Vec<Child> {
    match SQLITE.expand(node) {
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
    children.iter().map(|c| SQLITE.label(&c.node)).collect()
}

fn walk(conn: &Connection, node: &Node, depth: usize, out: &mut Vec<String>) {
    for child in children(conn, node) {
        out.push(format!(
            "{}{}",
            "  ".repeat(depth),
            SQLITE.label(&child.node)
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

fn text_of(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

fn folder(f: Folder) -> Node {
    Node::Folder {
        db: MAIN.into(),
        schema: MAIN.into(),
        folder: f,
    }
}

fn options() -> ScriptOptions {
    ScriptOptions {
        quote: Quote::Needed,
        qualify: false,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    }
}

fn script(conn: &Connection, object: &Scripted, verb: Verb) -> Result<Vec<String>, String> {
    let scripts = SQLITE.scripts();
    let o = options();
    let read: Vec<Vec<Row>> = scripts
        .reads(object, verb, &o)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(conn, sql, &params)
        })
        .collect();
    scripts.script(object, verb, &read, &o)
}

/// The objects of a folder, as Script Object names them.
fn objects(conn: &Connection, f: Folder) -> Vec<Scripted> {
    children(conn, &folder(f))
        .into_iter()
        .filter_map(|child| match child.node {
            Node::Object {
                schema,
                folder,
                name,
                table,
                ..
            } => Some(Scripted {
                folder: Some(folder),
                schema,
                name,
                table,
            }),
            _ => None,
        })
        .collect()
}

#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn walks_the_tree() {
    let file = sample("walk");
    let conn = connect(&file);
    let server = children(&conn, &Node::Server);
    assert_eq!(labels(&server), ["main"]);
    let folders = children(&conn, &server[0].node);
    assert_eq!(labels(&folders), ["Tables", "Views", "Indexes", "Triggers"]);

    let tables = labels(&children(&conn, &folder(Folder::Tables)));
    assert_eq!(tables[0], "System Tables");
    assert!(tables.contains(&"stations".to_owned()), "{tables:?}");
    assert!(
        tables.contains(&"station_search".to_owned()),
        "a virtual table is the user's"
    );
    assert!(
        !tables.iter().any(|t| t.starts_with("station_search_")),
        "{tables:?}"
    );
    let system = labels(&children(&conn, &folder(Folder::SystemTables)));
    for name in [
        "sqlite_schema",
        "sqlite_sequence",
        "station_search_data",
        "station_area_node",
    ] {
        assert!(system.contains(&name.to_owned()), "{name}: {system:?}");
    }

    let indexes = labels(&children(&conn, &folder(Folder::Indexes)));
    assert!(
        indexes.contains(&"measurements_time [measurements]".to_owned()),
        "{indexes:?}"
    );
    assert!(
        indexes.iter().any(|i| i.starts_with("sqlite_autoindex_")),
        "{indexes:?}"
    );
    let triggers = labels(&children(&conn, &folder(Folder::Triggers)));
    assert!(
        triggers.contains(&"open_alerts_acknowledge [open_alerts]".to_owned()),
        "{triggers:?}"
    );

    let mut out = Vec::new();
    walk(&conn, &Node::Server, 0, &mut out);
    let text = out.join("\n");
    println!("{text}");
    assert!(text.contains("      code (TEXT)"), "a column with its type");
    assert!(
        text.contains("      measurement_alert"),
        "a table's trigger"
    );

    // What Properties lists, taking the database and the table.
    let catalog = SQLITE.catalog();
    let listed = |sql: &str, name: &str| -> Vec<String> {
        rows(&conn, sql, &[MAIN, name])
            .iter()
            .map(|row| format!("{} {}", text_of(row, 0), text_of(row, 1)))
            .collect()
    };
    let referenced = listed(catalog.referenced_by(), "stations");
    for used in [
        "table alerts",
        "view open_alerts",
        "trigger keep_retired_stations",
    ] {
        assert!(referenced.contains(&used.to_owned()), "{referenced:?}");
    }
    assert_eq!(
        listed(catalog.depends_on(), "open_alerts"),
        ["table alerts", "table stations"]
    );
    drop(conn);
    let _ = std::fs::remove_file(file);
}

#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn scripts_every_object_and_makes_them_again() {
    let file = sample("script");
    let conn = connect(&file);
    let mut made = Vec::new();
    let mut failed = Vec::new();
    for f in [
        Folder::Tables,
        Folder::SystemTables,
        Folder::Views,
        Folder::Indexes,
        Folder::Triggers,
    ] {
        for object in objects(&conn, f) {
            for &verb in SQLITE.scripts().scripted(Some(f)) {
                match script(&conn, &object, verb) {
                    Ok(statements) => {
                        common::says_what_it_does(verb, &statements);
                        if verb == Verb::Create && f != Folder::SystemTables {
                            made.push((f, statements));
                        }
                    }
                    // SQLite's own indexes have no statement.
                    Err(err) if verb == Verb::Create && object.name.starts_with("sqlite_") => {
                        assert!(err.contains("no CREATE of its own"), "{err}")
                    }
                    Err(err) => failed.push(format!("{:?} {} {verb:?}: {err}", f, object.name)),
                }
            }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");

    let stations = Scripted {
        folder: Some(Folder::Tables),
        schema: MAIN.into(),
        name: "stations".into(),
        table: String::new(),
    };
    let update = script(&conn, &stations, Verb::Update).unwrap();
    assert!(update[0].starts_with("UPDATE stations\nSET "), "{update:?}");
    assert!(
        update[0].ends_with("WHERE station_id = <station_id>"),
        "{update:?}"
    );
    let full = script(&conn, &stations, Verb::CreateFull).unwrap();
    assert!(full[0].starts_with("CREATE TABLE stations"), "{full:?}");
    assert!(
        full.iter().any(|s| s.starts_with("CREATE TRIGGER")),
        "{full:?}"
    );

    // Made again in an empty database: tables, then what uses them.
    let copy = std::env::temp_dir().join(format!("wds-sqlite-{}-made.db", std::process::id()));
    let _ = std::fs::remove_file(&copy);
    let again = connect(&copy);
    made.sort_by_key(|(f, _)| match f {
        Folder::Tables => 0,
        Folder::Views => 1,
        _ => 2,
    });
    for (f, statements) in &made {
        for sql in statements {
            again
                .execute(sql, None)
                .unwrap_or_else(|err| panic!("{f:?}: {sql}\n{err}"));
        }
    }
    let count = |c: &Connection| {
        rows(
            c,
            "select count(*) from sqlite_schema where name not like 'sqlite\\_%' escape '\\'",
            &[],
        )[0][0]
            .clone()
    };
    assert_eq!(count(&again), count(&conn), "everything is made again");
    drop(again);
    drop(conn);
    let _ = std::fs::remove_file(copy);
    let _ = std::fs::remove_file(file);
}

#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn runs_batches_statement_by_statement() {
    let file = sample("batch");
    let conn = connect(&file);
    let batch = "create temp table probe (x);
insert into probe values (1), (2);
create temp trigger probe_twice after insert on probe begin
  insert into probe select x * 10 from probe where x = new.x and x < 5;
end;
insert into probe values (3);
select count(*), max(x) from probe;";
    let mut last = None;
    for sql in SQLITE.statements(batch) {
        for result in conn
            .execute(&sql, None)
            .unwrap_or_else(|err| panic!("{sql}\n{err}"))
        {
            if let StatementResult::Rows(table) = result {
                last = Some(table.rows);
            }
        }
    }
    assert_eq!(
        last.unwrap()[0],
        [Some("4".to_owned()), Some("30".to_owned())]
    );
    drop(conn);
    let _ = std::fs::remove_file(file);
}

#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn completion_and_data_compare_read_the_catalog() {
    let file = sample("lists");
    let conn = connect(&file);
    let queries = SQLITE.completion();
    assert!(rows(&conn, queries.keywords, &[]).len() > 100);
    let objects = rows(&conn, queries.objects, &[MAIN]);
    assert!(
        objects
            .iter()
            .any(|r| r[0].as_deref() == Some("open_alerts") && r[1].as_deref() == Some("view"))
    );
    let columns = rows(&conn, queries.columns, &[MAIN, "stations"]);
    assert_eq!(columns[0][0].as_deref(), Some("station_id"));

    let tables = rows(&conn, SQLITE.data_tables(), &[]);
    assert!(
        tables
            .iter()
            .any(|r| r[1].as_deref() == Some("measurements"))
    );
    let columns = rows(&conn, SQLITE.data_columns(), &[MAIN, "stations"]);
    assert_eq!(
        columns[0][2].as_deref(),
        Some("1"),
        "the key's first column"
    );
    let version = rows(&conn, SQLITE.version(), &[]);
    assert!(version[0][0].as_deref().unwrap().starts_with("SQLite 3."));
    drop(conn);
    let _ = std::fs::remove_file(file);
}

#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn alters_views_and_triggers() {
    let file = sample("forms");
    let conn = connect(&file);
    let forms = SQLITE.forms();
    let read = |reads: Vec<(&'static str, Vec<String>)>| -> Vec<Vec<Row>> {
        reads
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect()
    };
    let run = |statements: &[String]| {
        for sql in statements {
            conn.execute(sql, None)
                .unwrap_or_else(|err| panic!("{sql}\n{err}"));
        }
    };

    // A view renamed and changed keeps its INSTEAD OF trigger.
    let old = forms
        .view_def(
            MAIN,
            "open_alerts",
            &read(forms.view_reads(MAIN, "open_alerts")),
            Quote::Needed,
        )
        .unwrap();
    assert!(
        old.source.starts_with("CREATE VIEW open_alerts"),
        "{}",
        old.source
    );
    assert_eq!(old.dependents.len(), 1, "{:?}", old.dependents);
    let new = wds_catalog::forms::ViewDef {
        name: "alerts_open_now".into(),
        source: format!("{} -- changed", old.source),
        ..old.clone()
    };
    let statements = forms.alter_view(&old, &new, Quote::Needed);
    assert!(
        statements[1].starts_with("CREATE VIEW alerts_open_now"),
        "{statements:?}"
    );
    run(&statements);
    let trigger = rows(
        &conn,
        "select tbl_name from sqlite_schema where name = 'open_alerts_acknowledge'",
        &[],
    );
    assert_eq!(trigger[0][0].as_deref(), Some("alerts_open_now"));

    // A trigger's body is what follows its name.
    let reads = forms.trigger_reads(
        wds_catalog::Kind::Trigger,
        MAIN,
        "stations",
        "keep_retired_stations",
    );
    let old = forms
        .trigger_def(
            wds_catalog::Kind::Trigger,
            MAIN,
            "stations",
            "keep_retired_stations",
            &read(reads),
            Quote::Needed,
        )
        .unwrap();
    assert!(
        old.body
            .to_lowercase()
            .starts_with("before delete on stations"),
        "{}",
        old.body
    );
    let new = wds_catalog::forms::TriggerDef {
        name: "keep_retired".into(),
        ..old.clone()
    };
    run(&forms.alter_trigger(wds_catalog::Kind::Trigger, &old, &new, Quote::Needed));
    let names = rows(
        &conn,
        "select name from sqlite_schema where tbl_name = 'stations' and type = 'trigger' order by 1",
        &[],
    );
    assert!(
        names
            .iter()
            .any(|r| r[0].as_deref() == Some("keep_retired"))
    );
    assert!(
        !names
            .iter()
            .any(|r| r[0].as_deref() == Some("keep_retired_stations"))
    );
    drop(conn);
    let _ = std::fs::remove_file(file);
}

/// Every index made again under another name reads as it did.
#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn makes_every_index_again() {
    let file = sample("indexes");
    let conn = connect(&file);
    let forms = SQLITE.forms();
    let def = |table: &str, name: &str| {
        let read: Vec<Vec<Row>> = forms
            .index_reads(MAIN, table, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.index_def(MAIN, table, name, &read).unwrap()
    };
    let expressions = def("stations", "stations_name");
    assert!(expressions.columns[0].expression, "{expressions:?}");
    assert_eq!(expressions.columns[0].name, "lower(name)");
    let partial = def("alerts", "alerts_open");
    assert_eq!(partial.predicate, "acknowledged = 0");
    assert!(def("alerts", "alerts_raised").columns[0].descending);
    assert!(def("stations", "sqlite_autoindex_stations_1").unique);

    for object in objects(&conn, Folder::Indexes) {
        if object.name.starts_with("sqlite_") {
            continue;
        }
        let old = def(&object.table, &object.name);
        let new = wds_catalog::index::IndexDef {
            name: format!("{}_again", old.name),
            ..old.clone()
        };
        for sql in forms.alter_index(&old, &new, "", Quote::Needed) {
            conn.execute(&sql, None)
                .unwrap_or_else(|err| panic!("{sql}\n{err}"));
        }
        let again = def(&object.table, &new.name);
        assert_eq!(
            (&again.columns, again.unique, &again.predicate),
            (&old.columns, old.unique, &old.predicate),
            "{}",
            again.definition
        );
    }
    drop(conn);
    let _ = std::fs::remove_file(file);
}

fn table_def(conn: &Connection, name: &str) -> wds_catalog::table::TableDef {
    let forms = SQLITE.forms();
    let read: Vec<Vec<Row>> = forms
        .table_reads(MAIN, name)
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(conn, sql, &params)
        })
        .collect();
    forms.table_def(MAIN, name, &read)
}

/// Each table read by the form and written back is a table SQLite takes,
/// with its columns.
#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn writes_every_table_back() {
    let file = sample("tables");
    let conn = connect(&file);
    let copy =
        std::env::temp_dir().join(format!("wds-sqlite-{}-tables-again.db", std::process::id()));
    let _ = std::fs::remove_file(&copy);
    let again = connect(&copy);
    for object in objects(&conn, Folder::Tables) {
        let def = table_def(&conn, &object.name);
        assert!(!def.columns.is_empty(), "{}", object.name);
        for sql in SQLITE.forms().create_table(&def, Quote::Needed) {
            again
                .execute(&sql, None)
                .unwrap_or_else(|err| panic!("{sql}\n{err}"));
        }
        let columns = |c: &Connection| {
            rows(
                c,
                "select name, type, \"notnull\", pk from pragma_table_info(?)",
                &[&object.name],
            )
        };
        assert_eq!(columns(&again), columns(&conn), "{}", object.name);
    }
    drop(again);
    let _ = std::fs::remove_file(copy);
    drop(conn);
    let _ = std::fs::remove_file(file);
}

/// A change ALTER TABLE cannot make makes the table again, with its rows,
/// indexes and triggers, and the views on it still work.
#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn makes_a_table_again() {
    let file = sample("rebuild");
    let conn = connect(&file);
    let forms = SQLITE.forms();
    let count = |sql: &str| rows(&conn, sql, &[])[0][0].clone();
    let before = count("select count(*) from stations");
    let old = table_def(&conn, "stations");
    let mut new = old.clone();
    // NOT NULL goes only by making the table again; the table is STRICT.
    let lat = new.columns.iter_mut().find(|c| c.name == "lat").unwrap();
    lat.nullable = true;
    let code = new.columns.iter_mut().find(|c| c.name == "code").unwrap();
    code.name = "station_code".into();
    for constraint in &mut new.constraints {
        for column in &mut constraint.columns {
            if column == "code" {
                *column = "station_code".into();
            }
        }
    }
    new.columns.push(wds_catalog::table::ColumnDef {
        name: "note".into(),
        data_type: "TEXT".into(),
        nullable: true,
        ..Default::default()
    });
    let statements = forms.alter_table(&old, &new, Quote::Needed);
    conn.execute("begin", None).unwrap();
    for sql in &statements {
        conn.execute(sql, None)
            .unwrap_or_else(|err| panic!("{sql}\n{err}"));
    }
    conn.execute("commit", None).unwrap();
    assert_eq!(count("select count(*) from stations"), before);
    assert_eq!(
        count("select \"notnull\" from pragma_table_info('stations') where name = 'lat'")
            .as_deref(),
        Some("0")
    );
    let check = count("select sql from sqlite_schema where name = 'stations'").unwrap();
    assert!(check.contains("CHECK (station_code glob"), "{check}");
    let dependents = count(
        "select count(*) from sqlite_schema where tbl_name = 'stations' and type in ('index', 'trigger') and sql is not null",
    );
    assert_eq!(
        dependents.as_deref(),
        Some(old.dependents.len().to_string()).as_deref()
    );
    for view in ["open_alerts", "latest_levels", "station_stats"] {
        rows(&conn, &format!("select count(*) from {view}"), &[]);
    }
    assert!(rows(&conn, "pragma foreign_key_check", &[]).is_empty());
    assert!(rows(&conn, "pragma integrity_check", &[])[0][0].as_deref() == Some("ok"));

    // ALTER TABLE does what it can on its own.
    let old = table_def(&conn, "stations");
    let mut new = old.clone();
    new.columns.retain(|c| c.name != "note");
    new.columns.push(wds_catalog::table::ColumnDef {
        name: "remark".into(),
        data_type: "TEXT".into(),
        nullable: true,
        ..Default::default()
    });
    assert_eq!(
        forms.alter_table(&old, &new, Quote::Needed),
        [
            "ALTER TABLE stations DROP COLUMN note",
            "ALTER TABLE stations ADD COLUMN remark TEXT"
        ]
    );
    drop(conn);
    let _ = std::fs::remove_file(file);
}

/// Database Properties: each page's read gives the values its page shows.
#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn database_properties_fill_their_pages() {
    let file = sample("properties");
    let conn = connect(&file);
    let properties = SQLITE.forms().database_pages("", MAIN);
    assert_eq!(properties.pages.len(), properties.reads.len());
    for (page, (sql, params)) in properties.pages.iter().zip(&properties.reads) {
        let params: Vec<&str> = params.iter().map(String::as_str).collect();
        let found = rows(&conn, sql, &params);
        assert!(!found.is_empty(), "{}", page.title);
        for row in &found {
            assert_eq!(row.len(), page.content.columns(), "{}", page.title);
        }
        println!("{}: {:?}", page.title, found.first());
    }
    let largest = rows(&conn, properties.reads[2].0, &[MAIN]);
    assert_eq!(text_of(&largest[0], 0), "measurements");
    drop(conn);
    let _ = std::fs::remove_file(file);
}

/// SQLite's own schema table keeps no statement: its columns make one.
#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn reads_sqlite_schema() {
    let file = sample("schema");
    let conn = connect(&file);
    let def = table_def(&conn, "sqlite_schema");
    let columns: Vec<&str> = def.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["type", "name", "tbl_name", "rootpage", "sql"]);
    drop(conn);
    let _ = std::fs::remove_file(file);
}

/// Schema Script Generator: every object of the sample, scripted in its
/// order, runs in an empty file.
#[test]
#[ignore = "needs testenv/sqlite/waterdata.db, see testenv/README.md"]
fn schema_script_runs_in_an_empty_file() {
    use wds_catalog::schema_script::{self, Settings};
    let file = sample("generate");
    let conn = connect(&file);
    let mut objects = Vec::new();
    for f in schema_script::folders(SQLITE) {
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
    let o = options();
    let plan = schema_script::plan(SQLITE, &objects, &Settings::default(), &o, MAIN, None);
    let read: Vec<Vec<Row>> = plan
        .reads
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let statements = plan.statements(SQLITE, &o, &read);
    println!("{}", wds_catalog::script(&statements, ""));

    let empty = std::env::temp_dir().join(format!("wds-sqlite-{}-empty.db", std::process::id()));
    let _ = std::fs::remove_file(&empty);
    let target = connect(&empty);
    let failed: Vec<String> = statements
        .iter()
        .flat_map(|sql| wds_catalog::sqlite::ddl::statements(sql))
        .filter_map(|sql| {
            target.execute(&sql, None).err().map(|err| {
                format!(
                    "{sql}\n  => {}",
                    err.to_string().lines().next().unwrap_or("")
                )
            })
        })
        .collect();
    let made = |conn: &Connection| {
        rows(
            conn,
            "select type || ' ' || name from sqlite_schema where name not like 'sqlite\\_%' escape '\\' order by 1",
            &[],
        )
        .into_iter()
        .map(|row| text_of(&row, 0))
        .collect::<Vec<_>>()
    };
    let (source, made_there) = (made(&conn), made(&target));
    drop(target);
    drop(conn);
    let _ = std::fs::remove_file(&empty);
    let _ = std::fs::remove_file(file);
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
    assert_eq!(source, made_there);
}
