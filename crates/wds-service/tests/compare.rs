//! Schema and data compares end to end on SQLite, which needs no server:
//! the scripts that make the target like the source, run on it, leave
//! nothing to change. Requires a Java runtime and `WDS_DRIVERS_DIR` (set
//! for cargo in `.cargo/config.toml`).

use std::cell::RefCell;

use futures::executor::block_on;
use futures::future;
use wds_catalog::schema_sync::{self, Difference, Status};
use wds_catalog::scripts::ScriptOptions;
use wds_catalog::{Dialect, Quote};
use wds_servers::{Registration, ServerId};
use wds_service::Connections;
use wds_service::data_compare::{self, Plan};
use wds_service::reader::On;
use wds_service::schema_compare::{self, Side, Snapshot};
use wds_service::script::{self, Mode, Script};

const SOURCE: &str = "
create table rivers (river_id integer primary key, name text not null, length_km real);
create table stations (
    station_id integer primary key,
    river_id integer not null references rivers (river_id),
    code text not null,
    name text
);
create index stations_code on stations (code);
create view river_stations as
    select r.name as river, s.code from rivers r join stations s using (river_id);
insert into rivers values (1, 'Duna', 2850), (2, 'Tisza', 966);
insert into stations values (1, 1, 'DU001', 'Budapest'), (2, 2, 'TI001', 'Szeged'),
    (3, 2, 'TI002', 'Csongrád');
";

const TARGET: &str = "
create table rivers (river_id integer primary key, name text not null);
create table stations (
    station_id integer primary key,
    river_id integer not null references rivers (river_id),
    code text not null
);
create table sensors (sensor_id integer primary key, station_id integer);
insert into rivers values (1, 'Duna'), (3, 'Sajó');
insert into stations values (1, 1, 'DU01'), (4, 3, 'SA001');
";

const SQLITE: Dialect = Dialect::Sqlite;

fn database(test: &str, side: &str) -> Registration {
    let dir = std::env::temp_dir().join(format!("wds-compare-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{test}-{side}.db"));
    let _ = std::fs::remove_file(&file);
    Registration {
        id: ServerId::new(),
        name: format!("{test} {side}"),
        server_type: "SQLite".into(),
        database: file.display().to_string(),
        ..Registration::default()
    }
}

fn run(connections: &RefCell<Connections>, reg: &Registration, sql: &str, mode: Mode) {
    let script = Script {
        units: script::units(sql, "GO", Some(SQLITE)),
        max_rows: None,
        mode,
    };
    let done = connections
        .borrow_mut()
        .run_script(&reg.id, &reg.database, script, |_| {});
    block_on(done).unwrap_or_else(|err| panic!("{err}\n{sql}"));
}

/// The file's own database, as the tree names it.
fn side(reg: &Registration) -> Side {
    Side {
        server: reg.id.clone(),
        database: "main".into(),
        schemas: Vec::new(),
    }
}

fn snapshots(connections: &RefCell<Connections>, source: &Side, target: &Side) -> [Snapshot; 2] {
    let options = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    let compared = schema_sync::Options::default();
    let folders = schema_compare::folders(SQLITE);
    let read = |side: &Side| {
        let side = side.clone();
        let (folders, compared, options) = (&folders, &compared, &options);
        async move {
            let mut reader = On {
                connections,
                server: side.server.clone(),
            };
            schema_compare::snapshot(
                &mut reader,
                &side,
                SQLITE,
                folders,
                compared,
                options,
                &mut |_| {},
            )
            .await
            .unwrap()
        }
    };
    let (source, target) = block_on(future::join(read(source), read(target)));
    [source, target]
}

fn differences(source: &Snapshot, target: &Snapshot, map: &[(String, String)]) -> Vec<Difference> {
    schema_sync::compare(
        SQLITE,
        &source.defined,
        &target.defined,
        map,
        &schema_sync::Options::default(),
    )
    .into_iter()
    .filter(|d| d.status != Status::Identical)
    .collect()
}

fn rows(connections: &RefCell<Connections>, source: &Side, target: &Side) -> Plan {
    let on = |side: &Side| On {
        connections,
        server: side.server.clone(),
    };
    let options = data_compare::Options {
        statements: wds_catalog::data_compare::Statements {
            insert: true,
            update: true,
            delete: true,
        },
        ignore_case: false,
        tables: Vec::new(),
    };
    block_on(data_compare::compare(
        &mut on(source),
        &mut on(target),
        SQLITE,
        Quote::Needed,
        source,
        target,
        &options,
        &mut |_, _, _| {},
    ))
    .unwrap()
}

#[test]
fn the_scripts_make_the_target_like_the_source() {
    let (source_reg, target_reg) = (database("sync", "source"), database("sync", "target"));
    let connections = RefCell::new(Connections::new(&[source_reg.clone(), target_reg.clone()]));
    run(&connections, &source_reg, SOURCE, Mode::AutoCommit);
    run(&connections, &target_reg, TARGET, Mode::AutoCommit);
    let (source, target) = (side(&source_reg), side(&target_reg));
    let map = schema_compare::schema_map(SQLITE, &source, &target);

    let [before, after] = snapshots(&connections, &source, &target);
    let chosen = differences(&before, &after, &map);
    assert_eq!(chosen.len(), 5, "{chosen:#?}");
    let dependents = schema_sync::dependents(
        SQLITE,
        &chosen,
        &before.defined,
        &after.defined,
        &after.edges,
    );
    let plan = schema_compare::plan(
        SQLITE,
        Quote::Needed,
        &before,
        &after,
        &map,
        &schema_sync::Options::default(),
        &chosen,
        &dependents,
        &[],
    );
    let schema_script = schema_compare::script(SQLITE, &plan, "GO", None, true);
    run(&connections, &target_reg, &schema_script, Mode::Transaction);
    let [before, after] = snapshots(&connections, &source, &target);
    assert_eq!(differences(&before, &after, &map), [], "{schema_script}");

    let plan = rows(&connections, &source, &target);
    let changed: Vec<(&str, usize, usize, usize)> = plan
        .tables
        .iter()
        .map(|t| (t.target.as_str(), t.added, t.changed, t.removed))
        .collect();
    assert_eq!(
        changed,
        [("main.rivers", 1, 1, 1), ("main.stations", 2, 1, 1)]
    );
    let rows_script = data_compare::script(SQLITE, &plan, "GO", None, false);
    let at = |part: &str| {
        rows_script
            .find(part)
            .unwrap_or_else(|| panic!("{part} in {rows_script}"))
    };
    // Rivers come before the stations on them, and go after them.
    assert!(at("INSERT INTO main.rivers") < at("INSERT INTO main.stations"));
    assert!(at("DELETE FROM main.stations") < at("DELETE FROM main.rivers"));
    run(
        &connections,
        &target_reg,
        "PRAGMA foreign_keys = ON",
        Mode::AutoCommit,
    );
    run(&connections, &target_reg, &rows_script, Mode::Transaction);
    let plan = rows(&connections, &source, &target);
    assert!(
        plan.tables
            .iter()
            .all(|t| t.added + t.changed + t.removed == 0),
        "{rows_script}"
    );
}
