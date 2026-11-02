//! The service end to end on SQLite, which needs no server: scripts in
//! each mode, and the tree's reads. Requires a Java runtime and
//! `WDS_DRIVERS_DIR` (set for cargo in `.cargo/config.toml`).

use std::sync::mpsc;

use futures::executor::block_on;
use wds_catalog::{Dialect, Node};
use wds_servers::{Registration, ServerId};
use wds_service::Connections;
use wds_service::script::{self, Mode, Outcome, Script};

/// A database file of the test's own, with a table of one key.
fn database(test: &str) -> (Connections, Registration) {
    let dir = std::env::temp_dir().join(format!("wds-service-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{test}.db"));
    let _ = std::fs::remove_file(&file);
    let reg = Registration {
        id: ServerId::new(),
        name: test.into(),
        server_type: "SQLite".into(),
        database: file.display().to_string(),
        ..Registration::default()
    };
    let mut connections = Connections::new(std::slice::from_ref(&reg));
    block_on(connections.open(&reg.id, &reg.database))
        .unwrap_or_else(|err| panic!("{}", err.message));
    run(
        &mut connections,
        &reg,
        "create table t (id integer primary key)",
        Mode::AutoCommit,
    )
    .unwrap();
    (connections, reg)
}

/// What the script gave, its errors as text.
fn run(
    connections: &mut Connections,
    reg: &Registration,
    sql: &str,
    mode: Mode,
) -> Result<Vec<String>, String> {
    let script = Script {
        units: script::units(sql, "GO", Some(Dialect::Sqlite)),
        max_rows: None,
        mode,
    };
    let (tx, rx) = mpsc::channel();
    let done = connections.run_script(&reg.id, &reg.database, script, move |ran| {
        for outcome in ran.outcomes {
            let _ = tx.send(match outcome {
                Outcome::Rows(table) => table.rows[0][0].clone().unwrap_or_default(),
                Outcome::Count(count) => format!("{count} row(s)"),
                Outcome::Message(text) | Outcome::Error(text) => text,
            });
        }
    });
    block_on(done)?;
    Ok(rx.into_iter().collect())
}

fn ids(connections: &mut Connections, reg: &Registration) -> String {
    let sql = "select coalesce(group_concat(id), '') from (select id from t order by id)";
    run(connections, reg, sql, Mode::AutoCommit)
        .unwrap()
        .concat()
}

#[test]
fn a_transaction_keeps_all_or_nothing() {
    let (mut connections, reg) = database("transaction");
    let failed = run(
        &mut connections,
        &reg,
        "insert into t values (1); insert into t values (1); insert into t values (2);",
        Mode::Transaction,
    )
    .unwrap_err();
    assert!(failed.contains("rolled back"), "{failed}");
    assert_eq!(ids(&mut connections, &reg), "");

    let ran = run(
        &mut connections,
        &reg,
        "insert into t values (1); insert into t values (2);",
        Mode::Transaction,
    );
    assert_eq!(ran.unwrap(), ["1 row(s)", "1 row(s)"]);
    assert_eq!(ids(&mut connections, &reg), "1,2");
}

#[test]
fn a_check_keeps_nothing() {
    let (mut connections, reg) = database("check");
    run(
        &mut connections,
        &reg,
        "insert into t values (1)",
        Mode::Check,
    )
    .unwrap();
    assert_eq!(ids(&mut connections, &reg), "");
    let failed = run(
        &mut connections,
        &reg,
        "insert into nowhere values (1)",
        Mode::Check,
    );
    assert!(failed.unwrap_err().contains("A statement failed"));
}

#[test]
fn auto_commit_keeps_what_ran_and_stops_at_a_failure() {
    let (mut connections, reg) = database("auto_commit");
    let failed = run(
        &mut connections,
        &reg,
        "insert into t values (1);\ninsert into t values (1);\ninsert into t values (2);",
        Mode::AutoCommit,
    )
    .unwrap_err();
    assert!(failed.contains("the 1 after it did not run"), "{failed}");
    assert_eq!(ids(&mut connections, &reg), "1");
}

#[test]
fn the_tree_lists_the_tables() {
    let (mut connections, reg) = database("tree");
    let mut node = Node::Server;
    // Down the first child that leads to the tables, as the tree opens.
    for _ in 0..6 {
        let children = block_on(connections.children(&reg.id, &node))
            .unwrap_or_else(|err| panic!("{}", err.message));
        if let Some(table) = children.iter().find(|child| child.node.label() == "main.t") {
            assert!(
                matches!(table.node, Node::Object { .. }),
                "{:?}",
                table.node
            );
            return;
        }
        let labels: Vec<String> = children.iter().map(|child| child.node.label()).collect();
        let next = ["Databases", "main", "Tables"]
            .iter()
            .find_map(|label| children.iter().find(|child| child.node.label() == *label))
            .unwrap_or_else(|| panic!("no way to the tables in {labels:?}"));
        node = next.node.clone();
    }
    panic!("the table was not listed");
}
