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
    for node in [Node::ProcessInfo] {
        assert!(!children(&conn, &node).is_empty(), "{node:?}");
    }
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
