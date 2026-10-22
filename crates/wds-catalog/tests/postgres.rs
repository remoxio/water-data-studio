//! Walks the PostgreSQL object tree of the test VM, running every catalog
//! query. Needs the VM (see `testenv/`):
//!
//!     cargo test -p wds-catalog --test postgres -- --ignored --nocapture

mod common;

use std::collections::BTreeMap;
use std::env;

use wds_catalog::index::{IndexColumn, IndexDef};
use wds_catalog::postgres::ddl::Quote;
use wds_catalog::postgres::{index, table};
use wds_catalog::table::{
    ColumnDef, ColumnGrant, ConstraintDef, ConstraintKind, Grant, Privilege, TableDef,
};
use wds_catalog::{Child, Dialect, Expand, Folder, Node, postgres};

const DIALECT: Dialect = Dialect::Postgres;
use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

fn connect(db: &str) -> Connection {
    jvm::start(&JvmOptions::default()).expect("JVM starts");
    let host = env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into());
    let password = env::var("WDS_TESTENV_PASSWORD").unwrap_or_else(|_| "Wds_Test_2026".into());
    wds_jdbc::connect(&ConnectOptions {
        url: format!("jdbc:postgresql://{host}:5432/{db}"),
        user: Some("postgres".into()),
        password: Some(password),
        drivers_dir: drivers::default_drivers_dir(),
        ..Default::default()
    })
    .expect("connects")
}

/// Children of `node`, running its query in `conn` when it has one.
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

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn walks_the_postgres_server() {
    let conn = connect("postgres");

    let server = children(&conn, &Node::Server);
    assert_eq!(
        labels(&server),
        ["Databases", "Storage", "Management", "Security"]
    );

    let databases = children(&conn, &Node::Databases);
    println!("databases: {:?}", labels(&databases));
    let template0 = databases
        .iter()
        .find(|c| c.node.label() == "template0")
        .expect("template0 is listed");
    assert!(template0.empty, "template0 accepts no connections");

    let db = Node::Database {
        db: "postgres".into(),
    };
    let db_children = children(&conn, &db);
    println!("postgres: {:?}", labels(&db_children));
    assert_eq!(
        &labels(&db_children)[db_children.len() - 2..],
        ["Roles", "Users"]
    );

    for schema in db_children
        .iter()
        .filter(|c| matches!(c.node, Node::Schema { .. }))
    {
        let folders = children(&conn, &schema.node);
        let mut summary = Vec::new();
        for folder in &folders {
            let listed = children(&conn, &folder.node).len();
            // Each folder expands, and lists what it has when opened.
            assert!(!folder.empty, "{:?}", folder.node);
            summary.push(format!("{} {listed}", folder.node.label()));
        }
        println!("  {}: {}", schema.node.label(), summary.join(", "));
    }

    for node in [Node::Tablespaces, Node::ProcessInfo] {
        let listed = children(&conn, &node);
        println!("{}: {:?}", node.label(), labels(&listed));
        assert!(!listed.is_empty(), "{node:?}");
    }
    let security = children(&conn, &Node::Security);
    for roles in &security {
        println!(
            "Security/{}: {:?}",
            roles.node.label(),
            labels(&children(&conn, &roles.node))
        );
    }
}

/// The sample database (`testenv/postgres/waterdata.sql`) has at least one
/// object in every folder of its `hydro` schema; Tables, Views, Functions,
/// Aggregates and Operators start with their System folder.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sample_database_fills_every_folder() {
    let conn = connect("waterdata");
    let schema = Node::Schema {
        db: "waterdata".into(),
        schema: "hydro".into(),
    };
    let folders = children(&conn, &schema);
    assert!(
        labels(&folders)
            .iter()
            .all(|label| !label.starts_with("System")),
        "{:?}",
        labels(&folders)
    );
    for folder in folders {
        let mut objects = children(&conn, &folder.node);
        println!(
            "{}: {:?}",
            folder.node.label(),
            labels(&objects).iter().take(6).collect::<Vec<_>>()
        );
        if let Node::Folder {
            folder:
                kind @ (Folder::Tables
                | Folder::Views
                | Folder::Functions
                | Folder::Aggregates
                | Folder::Operators),
            ..
        } = folder.node
        {
            let system = objects.remove(0);
            assert_eq!(system.node.label(), format!("System {}", kind.label()));
            assert!(
                !children(&conn, &system.node).is_empty(),
                "{} is empty",
                system.node.label()
            );
        }
        assert!(
            !folder.empty && !objects.is_empty(),
            "{} is empty",
            folder.node.label()
        );
    }
    let folder = |folder: Folder| Node::Folder {
        db: "waterdata".into(),
        schema: "hydro".into(),
        folder,
    };
    let columns_of = |list: &[Child], label: &str| {
        let item = list
            .iter()
            .find(|c| c.node.label() == label)
            .unwrap_or_else(|| panic!("{label}"));
        assert!(!item.empty, "{label} expands");
        labels(&children(&conn, &children(&conn, &item.node)[0].node))
    };
    let index_list = children(&conn, &folder(Folder::Indexes));
    assert_eq!(
        columns_of(&index_list, "alerts_open [hydro.alerts]"),
        ["station_id (ASC)"]
    );
    let constraint_list = children(&conn, &folder(Folder::Constraints));
    assert_eq!(
        columns_of(
            &constraint_list,
            "alerts_acknowledged_not_null [hydro.alerts]"
        ),
        ["acknowledged"]
    );
    let constraints = labels(&constraint_list);
    for expected in [
        "alarm_above_warning [hydro.stations]",
        "alerts_acknowledged_not_null [hydro.alerts]",
        "alerts_pkey [hydro.alerts]",
    ] {
        assert!(
            constraints.contains(&expected.to_owned()),
            "{constraints:?}"
        );
    }
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn table_subtree_of_the_sample_alerts() {
    let conn = connect("waterdata");
    let table = Node::Object {
        db: "waterdata".into(),
        schema: "hydro".into(),
        folder: Folder::Tables,
        name: "alerts".into(),
        table: String::new(),
    };
    assert_eq!(table.label(), "hydro.alerts");
    let parts = children(&conn, &table);
    assert_eq!(
        labels(&parts),
        [
            "Columns",
            "Constraints",
            "Dependencies",
            "Indexes",
            "Rules",
            "Triggers"
        ]
    );
    assert!(parts.iter().all(|part| !part.empty), "parts show unread");
    assert!(children(&conn, &parts[4].node).is_empty(), "no rules");

    let columns = children(&conn, &parts[0].node);
    assert_eq!(
        labels(&columns),
        [
            "alert_no (integer)",
            "station_id (integer)",
            "raised_at (timestamp with time zone)",
            "level (alert_level)",
            "water_level (level_cm)",
            "acknowledged (boolean)"
        ]
    );

    let constraints = children(&conn, &parts[1].node);
    println!("constraints: {:?}", labels(&constraints));
    let pkey = constraints
        .iter()
        .find(|c| c.node.label() == "alerts_pkey")
        .expect("alerts_pkey");
    let key_columns = children(&conn, &children(&conn, &pkey.node)[0].node);
    assert_eq!(labels(&key_columns), ["alert_no"]);
    assert!(
        labels(&constraints).contains(&"alerts_acknowledged_not_null".to_owned()),
        "PostgreSQL 18 names NOT NULL constraints"
    );

    let dependencies = children(&conn, &parts[2].node);
    assert_eq!(
        labels(&dependencies),
        [
            "Referenced By",
            "hydro.alert_level",
            "hydro.alert_number_seq",
            "hydro.level_cm",
            "hydro.stations"
        ]
    );
    let referenced_by = children(&conn, &dependencies[0].node);
    assert_eq!(
        labels(&referenced_by),
        ["alerts_open", "hydro.alert_number_seq", "hydro.open_alerts"]
    );
    let view_parts = children(&conn, &referenced_by[2].node);
    assert_eq!(labels(&view_parts), ["Columns", "Rules"]);
    assert!(children(&conn, &view_parts[1].node).is_empty(), "no rules");
    assert_eq!(
        labels(&children(&conn, &view_parts[0].node)),
        [
            "alert_no (integer)",
            "code (station_code)",
            "station (text)",
            "raised_at (timestamp with time zone)",
            "level (alert_level)",
            "water_level (level_cm)"
        ]
    );
    assert!(referenced_by[1].empty, "sequences have no parts");
    let stations = children(&conn, &dependencies[4].node);
    assert_eq!(
        labels(&stations),
        ["Columns", "Constraints", "Indexes", "Rules", "Triggers"]
    );
    let station_indexes = children(&conn, &stations[2].node);
    assert!(labels(&station_indexes).contains(&"stations_name".to_owned()));

    let indexes = children(&conn, &parts[3].node);
    assert_eq!(labels(&indexes), ["alerts_open", "alerts_pkey"]);
    let index_columns = children(&conn, &children(&conn, &indexes[0].node)[0].node);
    assert_eq!(labels(&index_columns), ["station_id (ASC)"]);
}

fn rows(conn: &Connection, sql: &str, params: &[&str]) -> Vec<wds_catalog::Row> {
    conn.query(sql, params)
        .unwrap_or_else(|err| panic!("{sql}: {err}"))
        .rows
}

fn load_table(conn: &Connection, schema: &str, name: &str) -> TableDef {
    let params = [schema, name];
    table::table_def(
        schema,
        name,
        &rows(conn, table::TABLE, &params),
        &rows(conn, table::COLUMNS, &params),
        &rows(conn, table::CONSTRAINTS, &params),
        &rows(conn, table::GRANTS, &params),
    )
}

fn run(conn: &Connection, statements: &[String]) {
    for statement in statements {
        println!("{statement};");
        conn.execute(statement, None)
            .unwrap_or_else(|err| panic!("{statement}: {err}"));
    }
}

fn column<'a>(def: &'a TableDef, name: &str) -> &'a ColumnDef {
    def.columns.iter().find(|c| c.name == name).expect(name)
}

fn constraint<'a>(def: &'a TableDef, name: &str) -> &'a ConstraintDef {
    def.constraints.iter().find(|c| c.name == name).expect(name)
}

fn privileges(entries: &[(Privilege, bool)]) -> BTreeMap<Privilege, bool> {
    entries.iter().copied().collect()
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn loads_table_definitions() {
    let conn = connect("waterdata");
    let alerts = load_table(&conn, "hydro", "alerts");
    println!("{alerts:#?}");
    assert_eq!(alerts.owner, "postgres");
    assert_eq!(alerts.tablespace, "pg_default");
    assert!(!alerts.temporary);
    let types: Vec<_> = alerts
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.data_type.as_str(), c.nullable))
        .collect();
    assert_eq!(
        types,
        [
            ("alert_no", "serial", false),
            ("station_id", "integer", false),
            ("raised_at", "timestamp with time zone", false),
            ("level", "alert_level", false),
            ("water_level", "level_cm", false),
            ("acknowledged", "boolean", false),
        ]
    );
    let alert_no = column(&alerts, "alert_no");
    assert_eq!(alert_no.original.as_deref(), Some("alert_no"));
    assert_eq!(alert_no.default, "");
    assert_eq!(alert_no.sequence, "hydro.alert_number_seq");
    assert_eq!(column(&alerts, "acknowledged").default, "false");
    assert_eq!(column(&alerts, "water_level").precision, "");
    // PostgreSQL 18 names them.
    assert_eq!(rows(&conn, table::SERVER, &[])[0][0].as_deref(), Some("1"));
    assert_eq!(alert_no.not_null_name, "alerts_alert_no_not_null");

    let names: Vec<_> = alerts.constraints.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["alerts_pkey", "alerts_station_id_fkey"]);
    let pkey = constraint(&alerts, "alerts_pkey");
    assert_eq!(pkey.kind, ConstraintKind::PrimaryKey);
    assert_eq!(pkey.columns, ["alert_no"]);
    assert_eq!(pkey.tablespace, "");
    let fkey = constraint(&alerts, "alerts_station_id_fkey");
    assert_eq!(fkey.kind, ConstraintKind::ForeignKey);
    assert_eq!(
        (fkey.ref_schema.as_str(), fkey.ref_table.as_str()),
        ("hydro", "stations")
    );
    assert_eq!(fkey.ref_columns, ["station_id"]);
    assert!(fkey.definition.ends_with("ON DELETE CASCADE"), "{fkey:?}");

    // The sample's own roles; the test users of users.sql have theirs too.
    let sample: Vec<_> = alerts
        .grants
        .iter()
        .filter(|g| g.grantee.starts_with("hydro_"))
        .cloned()
        .collect();
    assert_eq!(
        sample,
        [
            Grant {
                grantee: "hydro_readers".into(),
                privileges: privileges(&[(Privilege::Select, false)]),
            },
            Grant {
                grantee: "hydro_writers".into(),
                privileges: privileges(&[
                    (Privilege::Insert, false),
                    (Privilege::Update, false),
                    (Privilege::Delete, false),
                ]),
            },
        ]
    );

    let rivers = load_table(&conn, "hydro", "rivers");
    let river_id = column(&rivers, "river_id");
    assert_eq!(river_id.default, "GENERATED ALWAYS AS IDENTITY");
    let length = column(&rivers, "length_km");
    assert_eq!(
        (
            length.data_type.as_str(),
            length.precision.as_str(),
            length.scale.as_str()
        ),
        ("numeric", "6", "1")
    );
    let countries = column(&rivers, "countries");
    assert_eq!(
        (
            countries.data_type.as_str(),
            countries.array_dimensions.as_str()
        ),
        ("text", "1")
    );
    let check = constraint(&rivers, "rivers_length_km_check");
    assert_eq!(check.kind, ConstraintKind::Check);
    assert_eq!(check.check, "length_km > (0)::numeric");
    assert_eq!(check.columns, ["length_km"]);

    let windows = load_table(&conn, "hydro", "maintenance_windows");
    let exclusion = constraint(&windows, "no_overlapping_maintenance");
    assert_eq!(exclusion.kind, ConstraintKind::Exclusion);
    assert_eq!(exclusion.columns, ["station_id", "during"]);
    assert!(exclusion.definition.starts_with("EXCLUDE USING gist"));

    let schemas: Vec<_> = rows(&conn, table::SCHEMAS, &[])
        .into_iter()
        .map(|row| row[0].clone().unwrap_or_default())
        .collect();
    for schema in [
        "hydro",
        "information_schema",
        "pg_catalog",
        "pg_toast",
        "public",
    ] {
        assert!(
            schemas.iter().any(|s| s == schema),
            "{schema} in {schemas:?}"
        );
    }
    let tablespaces = rows(&conn, table::TABLESPACES, &[]);
    assert_eq!(tablespaces[0][0].as_deref(), Some("pg_default"));
    let roles = rows(&conn, table::ROLES, &[]);
    assert!(roles.contains(&vec![Some("analyst".into()), Some("1".into())]));
    assert!(roles.contains(&vec![Some("hydro_readers".into()), Some("0".into())]));

    let types: Vec<_> = rows(&conn, table::DATA_TYPES, &["hydro"])
        .into_iter()
        .map(|row| row[0].clone().unwrap_or_default())
        .collect();
    println!("{} data types: {types:?}", types.len());
    for name in [
        "integer",
        "character varying",
        "timestamp with time zone",
        "alert_level",
        "level_cm",
        "geo_point",
        "level_range",
        "tstzrange",
    ] {
        assert!(types.iter().any(|t| t == name), "{name}");
    }
    for name in ["_int4", "\"char\"", "record", "pg_node_tree", "stations"] {
        assert!(!types.iter().any(|t| t == name), "{name}");
    }
    let public_types = rows(&conn, table::DATA_TYPES, &["public"]);
    assert!(public_types.contains(&vec![Some("hydro.alert_level".into())]));
}

/// Copies `hydro.alerts` into a scratch schema with CREATE TABLE, then
/// alters the copy, reading it back after each step.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn creates_and_alters_tables() {
    const SCHEMA: &str = "wds_table_test";
    let conn = connect("waterdata");
    let reset = [format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE")];
    run(&conn, &reset);
    run(&conn, &[format!("CREATE SCHEMA {SCHEMA}")]);

    let mut copy = load_table(&conn, "hydro", "alerts");
    copy.schema = SCHEMA.into();
    // The types of hydro are another schema's now.
    for column in &mut copy.columns {
        if matches!(column.data_type.as_str(), "alert_level" | "level_cm") {
            column.data_type = format!("hydro.{}", column.data_type);
        }
    }
    // CREATE TABLE gives the serial column its own sequence.
    copy.columns[0].sequence = format!("{SCHEMA}.alerts_alert_no_seq");
    copy.comment = "Alerts' copy".into();
    copy.storage_parameters = "fillfactor=70".into();
    copy.columns[3].comment = "Alert level".into();
    copy.constraints[0].comment = "The key".into();
    run(&conn, &table::create_table(&copy, Quote::Always));
    let created = load_table(&conn, SCHEMA, "alerts");
    assert_eq!(created, copy);
    assert!(table::alter_table(&created, &created, Quote::Needed).is_empty());

    let mut edited = created.clone();
    edited.name = "alerts_copy".into();
    edited.comment = String::new();
    edited.storage_parameters = "fillfactor=80, autovacuum_enabled=false".into();
    edited.columns.retain(|c| c.name != "raised_at");
    let level = edited
        .columns
        .iter_mut()
        .find(|c| c.name == "level")
        .unwrap();
    level.nullable = true;
    level.not_null_name = String::new();
    level.comment = String::new();
    let water_level = edited
        .columns
        .iter_mut()
        .find(|c| c.name == "water_level")
        .unwrap();
    water_level.data_type = "numeric".into();
    water_level.type_schema.clear();
    water_level.precision = "8".into();
    water_level.scale = "2".into();
    let acknowledged = edited
        .columns
        .iter_mut()
        .find(|c| c.name == "acknowledged")
        .unwrap();
    acknowledged.name = "is_acknowledged".into();
    acknowledged.default = "true".into();
    edited.columns[0].default = String::new();
    edited.columns[0].not_null_name = "alert_no_required".into();
    edited.columns.push(ColumnDef {
        name: "notes".into(),
        data_type: "character varying".into(),
        length: "200".into(),
        array_dimensions: "1".into(),
        nullable: false,
        not_null_name: "notes_required".into(),
        comment: "Operator's notes".into(),
        ..Default::default()
    });
    // A changed primary key, a renamed foreign key and a new check.
    edited.constraints[0].name = "alerts_copy_pkey".into();
    edited.constraints[0].columns.push("station_id".into());
    edited.constraints[1].name = "alerts_copy_station_fkey".into();
    edited.constraints[1].comment = "Station".into();
    edited.constraints.push(ConstraintDef {
        name: "station_positive".into(),
        kind: ConstraintKind::Check,
        columns: vec!["station_id".into()],
        check: "station_id > 0".into(),
        ..Default::default()
    });
    edited.grants[1].privileges.remove(&Privilege::Delete);
    edited.grants.insert(
        0,
        Grant {
            grantee: "analyst".into(),
            privileges: privileges(&[(Privilege::Select, true), (Privilege::Update, false)]),
        },
    );
    run(&conn, &table::alter_table(&created, &edited, Quote::Needed));

    let altered = load_table(&conn, SCHEMA, "alerts_copy");
    let pkey = constraint(&altered, "alerts_copy_pkey");
    assert_eq!(pkey.definition, "PRIMARY KEY (alert_no, station_id)");
    assert!(
        constraint(&altered, "alerts_copy_station_fkey")
            .definition
            .ends_with("ON DELETE CASCADE")
    );
    // What the server fills in: names of the originals, definitions.
    let mut expected = edited;
    for column in &mut expected.columns {
        column.original = Some(column.name.clone());
    }
    for c in &mut expected.constraints {
        c.original = Some(c.name.clone());
        c.definition = constraint(&altered, &c.name).definition.clone();
    }
    expected.constraints.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(altered, expected);
    assert!(table::alter_table(&altered, &expected, Quote::Needed).is_empty());

    let mut required = altered.clone();
    let level = required
        .columns
        .iter_mut()
        .find(|c| c.name == "level")
        .unwrap();
    level.nullable = false;
    level.not_null_name = "level_required".into();
    run(
        &conn,
        &table::alter_table(&altered, &required, Quote::Needed),
    );
    assert_eq!(load_table(&conn, SCHEMA, "alerts_copy"), required);

    let column_grants = |grantee: &str| {
        table::column_grants(&rows(
            &conn,
            table::COLUMN_GRANTS,
            &[SCHEMA, "alerts_copy", grantee],
        ))
    };
    let grant = |column: &str, privileges: &[(Privilege, bool)]| ColumnGrant {
        column: column.into(),
        privileges: self::privileges(privileges),
    };
    let granted = [
        grant("alert_no", &[(Privilege::Select, false)]),
        grant(
            "notes",
            &[(Privilege::Select, true), (Privilege::Update, false)],
        ),
    ];
    for (grantee, old, new) in [
        ("analyst", &[][..], &granted[..]),
        ("PUBLIC", &[][..], &granted[..1]),
        ("analyst", &granted[..], &granted[1..]),
    ] {
        let statements =
            table::alter_column_grants(SCHEMA, "alerts_copy", grantee, old, new, Quote::Needed);
        run(&conn, &statements);
        assert_eq!(column_grants(grantee), new, "{grantee}");
    }
    assert!(column_grants("hydro_readers").is_empty());

    let altered = load_table(&conn, SCHEMA, "alerts_copy");
    let mut serials = altered.clone();
    for column in &mut serials.columns {
        match column.name.as_str() {
            "alert_no" => column.data_type = "bigserial".into(),
            "station_id" => column.data_type = "serial".into(),
            _ => {}
        }
    }
    run(
        &conn,
        &table::alter_table(&altered, &serials, Quote::Needed),
    );
    let loaded = load_table(&conn, SCHEMA, "alerts_copy");
    let serial = |def: &TableDef, name: &str| {
        let c = column(def, name);
        (c.data_type.clone(), c.sequence.clone(), c.default.clone())
    };
    assert_eq!(
        serial(&loaded, "alert_no"),
        (
            "bigserial".into(),
            format!("{SCHEMA}.alerts_alert_no_seq"),
            "".into()
        )
    );
    assert_eq!(
        serial(&loaded, "station_id"),
        (
            "serial".into(),
            format!("{SCHEMA}.alerts_copy_station_id_seq"),
            "".into()
        )
    );
    let mut plain = loaded.clone();
    for column in &mut plain.columns {
        if column.name == "station_id" {
            column.data_type = "integer".into();
        }
    }
    run(&conn, &table::alter_table(&loaded, &plain, Quote::Needed));
    let loaded = load_table(&conn, SCHEMA, "alerts_copy");
    assert_eq!(
        serial(&loaded, "station_id"),
        ("integer".into(), "".into(), "".into())
    );
    let sequence = format!("{SCHEMA}.alerts_copy_station_id_seq");
    let rows = rows(
        &conn,
        "select pg_catalog.to_regclass(?)::text",
        &[&sequence],
    );
    assert_eq!(rows[0][0], None, "the sequence is dropped");

    let drop = DIALECT
        .forms()
        .drop_table(SCHEMA, "alerts_copy", Quote::Needed);
    assert_eq!(drop, format!("DROP TABLE {SCHEMA}.alerts_copy"));
    run(&conn, &[drop]);
    let table = format!("{SCHEMA}.alerts_copy");
    let left = conn
        .query("select pg_catalog.to_regclass(?)::text", &[&table])
        .unwrap()
        .rows;
    assert_eq!(left[0][0], None, "the table is dropped");
    run(&conn, &reset);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn completion_lists() {
    use postgres::completion::{COLUMNS, KEYWORDS, OBJECTS, SCHEMAS};
    let conn = connect("waterdata");
    let first = |rows: Vec<wds_catalog::Row>| -> Vec<String> {
        rows.into_iter()
            .map(|row| row[0].clone().unwrap_or_default())
            .collect()
    };
    let keywords = first(rows(&conn, KEYWORDS, &[]));
    assert!(keywords.iter().any(|k| k == "SELECT"), "{keywords:?}");
    let schemas = first(rows(&conn, SCHEMAS, &[]));
    assert!(schemas.contains(&"hydro".to_owned()), "{schemas:?}");
    assert!(!schemas.iter().any(|s| s == "pg_toast"));
    let objects: Vec<(String, String)> = rows(&conn, OBJECTS, &["hydro", "hydro", "hydro"])
        .into_iter()
        .map(|row| {
            (
                row[0].clone().unwrap_or_default(),
                row[1].clone().unwrap_or_default(),
            )
        })
        .collect();
    println!("{objects:?}");
    for expected in [("alerts", "table"), ("alert_level", "type")] {
        assert!(
            objects
                .iter()
                .any(|(name, kind)| (name.as_str(), kind.as_str()) == expected),
            "{expected:?}"
        );
    }
    let columns = first(rows(&conn, COLUMNS, &["hydro", "alerts"]));
    assert_eq!(
        columns,
        [
            "alert_no",
            "station_id",
            "raised_at",
            "level",
            "water_level",
            "acknowledged"
        ]
    );
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_tables() {
    use postgres::script::{self, ScriptOptions};
    const SCHEMA: &str = "wds_script_test";
    let conn = connect("waterdata");
    let first = |sql: &str, schema: &str, table: &str| -> Vec<String> {
        rows(&conn, sql, &[schema, table])
            .into_iter()
            .map(|row| row[0].clone().unwrap_or_default())
            .collect()
    };
    let indexes = rows(&conn, table::INDEXES, &["hydro", "alerts"]);
    assert_eq!(indexes.len(), 1, "{indexes:?}");
    let index = script::Index::from_row(&indexes[0]);
    assert!(
        index
            .definition
            .starts_with("CREATE INDEX alerts_open ON hydro.alerts")
    );
    assert_eq!(index.opclasses, ["int4_ops"]);
    let triggers = first(table::TRIGGERS, "hydro", "stations");
    println!("{triggers:?}");
    assert!(triggers.iter().all(|t| t.starts_with("CREATE TRIGGER")));

    let reset = [format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE")];
    run(&conn, &reset);
    run(&conn, &[format!("CREATE SCHEMA {SCHEMA}")]);
    let mut def = load_table(&conn, "hydro", "alerts");
    def.schema = SCHEMA.into();
    let options = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: true,
        format_select: false,
    };
    let privileges = |schema: &str, table: &str| -> Vec<script::ColumnPrivilege> {
        rows(&conn, table::COLUMN_PRIVILEGES, &[schema, table])
            .iter()
            .filter_map(script::ColumnPrivilege::from_row)
            .collect()
    };
    let original = privileges("hydro", "alerts");
    // The owner's own column rights; hydro_readers' are the table's.
    assert!(
        original
            .iter()
            .all(|p| p.grantee == "postgres" && p.grantable)
    );
    assert_eq!(original.len(), def.columns.len() * 4);
    let statements = script::create(&def, &options, None, &original);
    println!("{}", wds_catalog::script(&statements, "GO"));
    run(&conn, &statements);
    let created = load_table(&conn, SCHEMA, "alerts");
    let mut expected = def.clone();
    // The serial column keeps reading its sequence, which has a name of
    // its own and is not the copy's; hydro's types are another schema's now.
    expected.columns[0].data_type = "integer".into();
    expected.columns[0].default = "nextval('alert_number_seq'::regclass)".into();
    expected.columns[0].sequence = String::new();
    for column in &mut expected.columns {
        if column.type_schema == "hydro" {
            column.data_type = format!("hydro.{}", column.data_type);
        }
    }
    assert_eq!(created.columns, expected.columns);
    assert_eq!(created.constraints, expected.constraints);
    let key = |p: &script::ColumnPrivilege| {
        (
            p.column.clone(),
            p.grantee.clone(),
            p.privilege,
            p.grantable,
        )
    };
    assert_eq!(
        privileges(SCHEMA, "alerts")
            .iter()
            .map(key)
            .collect::<Vec<_>>(),
        original.iter().map(key).collect::<Vec<_>>()
    );
    assert_eq!(created.grants, def.grants);
    for verb in [
        script::select,
        script::insert,
        script::update,
        script::delete,
    ] {
        let sql = verb(&created, &options);
        assert!(!sql.is_empty());
    }
    run(&conn, &[script::select_all(&created, &options)]);
    run(&conn, &[script::select(&created, &options)]);
    run(&conn, &[script::drop(&created, &options)]);

    // CREATE (Full): WITHOUT OIDS, and the index with its operator class.
    let index = script::Index {
        definition: index
            .definition
            .replace("ON hydro.alerts", &format!("ON {SCHEMA}.alerts")),
        opclasses: index.opclasses.clone(),
    };
    let extras = script::Extras {
        indexes: vec![index],
        triggers: vec![],
    };
    let full = script::create(&def, &options, Some(&extras), &[]);
    println!("{}", wds_catalog::script(&full, "GO"));
    run(&conn, &full);
    let indexes = first(table::INDEXES, SCHEMA, "alerts");
    assert!(
        indexes[0].starts_with(&format!("CREATE INDEX alerts_open ON {SCHEMA}.alerts")),
        "{indexes:?}"
    );

    // A materialized view, copied with its unique index.
    let mut summary = load_table(&conn, "hydro", "daily_summary");
    let view = rows(&conn, table::VIEW_QUERY, &["hydro", "daily_summary"]);
    let query = view[0][0].clone().unwrap_or_default();
    let populated = view[0][1].as_deref() == Some("1");
    let view_indexes: Vec<script::Index> = rows(&conn, table::INDEXES, &["hydro", "daily_summary"])
        .iter()
        .map(script::Index::from_row)
        .map(|mut index| {
            index.definition = index
                .definition
                .replace("ON hydro.", &format!("ON {SCHEMA}."));
            index
        })
        .collect();
    assert_eq!(view_indexes[0].opclasses, ["int4_ops", "date_ops"]);
    summary.schema = SCHEMA.into();
    let statements =
        script::create_materialized_view(&summary, &query, populated, &view_indexes, &options, &[]);
    println!("{}", wds_catalog::script(&statements, "GO"));
    run(&conn, &statements);
    let copied = first(table::INDEXES, SCHEMA, "daily_summary");
    assert!(
        copied[0].starts_with("CREATE UNIQUE INDEX daily_summary_key"),
        "{copied:?}"
    );
    run(&conn, &[script::drop_materialized_view(&summary, &options)]);

    // A view, created and replaced.
    let mut levels = load_table(&conn, "hydro", "latest_levels");
    let query = rows(&conn, table::VIEW_QUERY, &["hydro", "latest_levels"])[0][0]
        .clone()
        .unwrap_or_default();
    levels.schema = SCHEMA.into();
    for replace in [false, true] {
        let statements = script::create_view(&levels, &query, replace, &options, &[]);
        println!("{}", wds_catalog::script(&statements, "GO"));
        run(&conn, &statements);
    }
    let names = |schema: &str| -> Vec<String> {
        let def = load_table(&conn, schema, "latest_levels");
        def.columns.into_iter().map(|c| c.name).collect()
    };
    assert_eq!(names(SCHEMA), names("hydro"));
    run(&conn, &[script::drop_view(&levels, &options)]);
    run(&conn, &reset);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn creates_alters_and_scripts_indexes() {
    use postgres::script::{self, ScriptOptions};
    const SCHEMA: &str = "wds_index_test";
    let conn = connect("waterdata");
    let load = |schema: &str, name: &str| -> Option<IndexDef> {
        let params = [schema, name];
        index::index_def(
            schema,
            name,
            &rows(&conn, index::INDEX, &params),
            &rows(&conn, index::INDEX_COLUMNS, &params),
        )
    };
    assert_eq!(load("hydro", "no_such_index"), None);
    let open = load("hydro", "alerts_open").expect("alerts_open");
    assert_eq!(open.table, "alerts");
    assert_eq!((open.unique, open.method.as_str()), (false, "btree"));
    assert_eq!(
        open.columns,
        [IndexColumn {
            name: "station_id".into(),
            ..Default::default()
        }]
    );
    assert_eq!(open.predicate, "NOT acknowledged");
    assert_eq!(open.opclasses, ["int4_ops"]);
    let lower = load("hydro", "stations_name").expect("stations_name");
    assert_eq!(lower.columns[0].name, "lower(name)");
    assert!(lower.columns[0].expression);

    let options = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    assert_eq!(
        script::create_index(&open, &options, true),
        [
            "CREATE INDEX alerts_open\n    ON hydro.alerts USING btree (station_id int4_ops)\n    WHERE (NOT acknowledged)"
        ]
    );
    let methods: Vec<_> = rows(&conn, index::METHODS, &[])
        .into_iter()
        .map(|row| row[0].clone().unwrap_or_default())
        .collect();
    assert!(methods.contains(&"btree".to_owned()) && methods.contains(&"gist".to_owned()));
    let tables: Vec<_> = rows(&conn, index::TABLES, &["hydro"])
        .into_iter()
        .map(|row| row[0].clone().unwrap_or_default())
        .collect();
    assert!(tables.contains(&"alerts".to_owned()) && tables.contains(&"daily_summary".to_owned()));
    let default_tablespace = rows(&conn, index::DEFAULT_TABLESPACE, &[])[0][0]
        .clone()
        .unwrap_or_default();
    assert_eq!(default_tablespace, "pg_default");

    run(&conn, &[format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE")]);
    run(
        &conn,
        &[
            format!("CREATE SCHEMA {SCHEMA}"),
            format!(
                "CREATE TABLE {SCHEMA}.readings (station_id integer, taken_at timestamptz, level numeric, note text)"
            ),
        ],
    );
    let new = IndexDef {
        schema: SCHEMA.into(),
        name: "readings_latest".into(),
        table: "readings".into(),
        unique: true,
        columns: vec![
            IndexColumn {
                name: "station_id".into(),
                ..Default::default()
            },
            IndexColumn {
                name: "taken_at".into(),
                descending: true,
                ..Default::default()
            },
        ],
        include: vec!["level".into()],
        predicate: "level IS NOT NULL".into(),
        comment: "Latest readings".into(),
        ..Default::default()
    };
    run(&conn, &index::create_index(&new, Quote::Needed));
    let created = load(SCHEMA, "readings_latest").expect("created");
    assert_eq!(created.method, "btree");
    assert_eq!(created.columns, new.columns);
    assert_eq!(created.include, new.include);
    assert_eq!(created.predicate, "level IS NOT NULL");
    assert_eq!(
        (created.unique, created.comment.as_str()),
        (true, "Latest readings")
    );

    let renamed = IndexDef {
        name: "readings_newest".into(),
        comment: String::new(),
        ..created.clone()
    };
    run(
        &conn,
        &index::alter_index(&created, &renamed, &default_tablespace, Quote::Needed),
    );
    assert_eq!(load(SCHEMA, "readings_latest"), None);
    let altered = load(SCHEMA, "readings_newest").expect("renamed");
    assert_eq!(altered.comment, "");

    // The script recreates the same index.
    let script = script::create_index(&altered, &options, true);
    run(
        &conn,
        &[index::drop_index(SCHEMA, "readings_newest", Quote::Needed)],
    );
    assert_eq!(load(SCHEMA, "readings_newest"), None);
    run(&conn, &script);
    let recreated = load(SCHEMA, "readings_newest").expect("recreated");
    assert_eq!(recreated.definition, altered.definition);
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_and_drops_constraints() {
    use postgres::script::{self, ScriptOptions};
    const SCHEMA: &str = "wds_constraint_test";
    let conn = connect("waterdata");
    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
            format!(
                "CREATE TABLE {SCHEMA}.gauges (id integer, code text CONSTRAINT gauges_code_nn NOT NULL, \
                 low numeric, high numeric, CONSTRAINT gauges_pkey PRIMARY KEY (id), \
                 CONSTRAINT high_above_low CHECK (high > low))"
            ),
        ],
    );
    let def = load_table(&conn, SCHEMA, "gauges");
    let options = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: false,
        format_select: false,
    };
    assert_eq!(
        script::create_constraint(&def, "high_above_low", &options).unwrap(),
        [format!(
            "ALTER TABLE {SCHEMA}.gauges\n    ADD CONSTRAINT high_above_low\n    CHECK (high > low)"
        )]
    );
    assert_eq!(
        script::drop_constraint(&def, "high_above_low", &options),
        format!("ALTER TABLE {SCHEMA}.gauges\n    DROP CONSTRAINT high_above_low CASCADE")
    );
    for name in ["high_above_low", "gauges_pkey", "gauges_code_nn"] {
        let create = script::create_constraint(&def, name, &options).expect(name);
        run(
            &conn,
            &[table::drop_constraint(
                SCHEMA,
                "gauges",
                name,
                Quote::Needed,
            )],
        );
        let dropped = load_table(&conn, SCHEMA, "gauges");
        assert_ne!(dropped, def, "{name} dropped");
        run(&conn, &create);
        assert_eq!(load_table(&conn, SCHEMA, "gauges"), def, "{name} recreated");
    }
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn alters_and_drops_views() {
    use postgres::view;
    const SCHEMA: &str = "wds_view_test";
    let conn = connect("waterdata");
    let load = |name: &str| {
        let params = [SCHEMA, name];
        view::view_def(
            SCHEMA,
            name,
            &rows(&conn, view::VIEW, &params),
            &rows(&conn, table::GRANTS, &params),
            Quote::Needed,
        )
    };
    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
            format!("CREATE TABLE {SCHEMA}.gauges (id integer, level numeric)"),
            format!(
                "CREATE VIEW {SCHEMA}.high WITH (check_option = local) AS \
                 SELECT id, level FROM {SCHEMA}.gauges WHERE level > 100"
            ),
        ],
    );
    let old = load("high").expect("view");
    assert!(
        old.source.starts_with(&format!(
            "CREATE OR REPLACE VIEW {SCHEMA}.high WITH (check_option=local)\nAS\n"
        )),
        "{}",
        old.source
    );
    assert_eq!(load("no_such_view"), None);

    let new = view::ViewDef {
        name: "very_high".into(),
        source: old.source.replace("100", "200"),
        comment: "Gauges above 200".into(),
        grants: vec![Grant {
            grantee: "analyst".into(),
            privileges: privileges(&[(Privilege::Select, false)]),
        }],
        ..old.clone()
    };
    run(&conn, &view::alter_view(&old, &new, Quote::Needed));
    assert_eq!(load("high"), None);
    let altered = load("very_high").expect("renamed");
    assert!(altered.source.contains("200"), "{}", altered.source);
    assert!(altered.source.contains("WITH (check_option=local)"));
    assert_eq!(altered.comment, new.comment);
    assert_eq!(altered.grants, new.grants);
    assert!(view::alter_view(&altered, &altered, Quote::Needed).is_empty());

    run(
        &conn,
        &[view::drop_view(SCHEMA, "very_high", false, Quote::Needed)],
    );
    assert_eq!(load("very_high"), None);

    run(
        &conn,
        &[format!(
            "CREATE MATERIALIZED VIEW {SCHEMA}.peaks AS SELECT max(level) AS level FROM {SCHEMA}.gauges"
        )],
    );
    run(
        &conn,
        &[view::drop_view(SCHEMA, "peaks", true, Quote::Needed)],
    );
    let matviews = "select 1 from pg_catalog.pg_matviews where schemaname = ? and matviewname = ?";
    assert!(rows(&conn, matviews, &[SCHEMA, "peaks"]).is_empty());
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn identity_sequences_depend_on_their_table() {
    let conn = connect("waterdata");
    let dependents: Vec<String> = rows(
        &conn,
        postgres::REFERENCED_BY,
        &["hydro", "maintenance_windows"],
    )
    .into_iter()
    .map(|row| row[1].clone().unwrap_or_default())
    .collect();
    assert_eq!(dependents, ["hydro.maintenance_windows_window_id_seq"]);
}

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn foreign_key_behaviour_round_trip() {
    const SCHEMA: &str = "wds_fk_test";
    let conn = connect("waterdata");
    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
            format!("CREATE TABLE {SCHEMA}.rivers (id integer PRIMARY KEY)"),
            format!("CREATE TABLE {SCHEMA}.gauges (id integer, river integer)"),
        ],
    );
    let old = load_table(&conn, SCHEMA, "gauges");
    let mut new = old.clone();
    new.constraints.push(ConstraintDef {
        name: "gauges_river_fkey".into(),
        kind: ConstraintKind::ForeignKey,
        columns: vec!["river".into()],
        ref_schema: SCHEMA.into(),
        ref_table: "rivers".into(),
        ref_columns: vec!["id".into()],
        on_delete: "SET NULL".into(),
        on_update: "CASCADE".into(),
        match_type: "FULL".into(),
        deferrable: true,
        initially_deferred: true,
        ..Default::default()
    });
    run(&conn, &table::alter_table(&old, &new, Quote::Needed));
    let loaded = load_table(&conn, SCHEMA, "gauges");
    let fk = constraint(&loaded, "gauges_river_fkey");
    assert_eq!(
        (
            fk.on_delete.as_str(),
            fk.on_update.as_str(),
            fk.match_type.as_str()
        ),
        ("SET NULL", "CASCADE", "FULL")
    );
    assert!(fk.deferrable && fk.initially_deferred);
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

/// Triggers and rules through the forms: created from the new body, read
/// back, changed, renamed and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn creates_alters_and_drops_triggers_and_rules() {
    use wds_catalog::Kind;
    use wds_catalog::forms::TriggerDef;
    const SCHEMA: &str = "wds_trigger_test";
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
            format!("CREATE TABLE {SCHEMA}.gauges (id integer, level numeric)"),
            format!(
                "CREATE FUNCTION {SCHEMA}.touch() RETURNS trigger LANGUAGE plpgsql \
                 AS $$ BEGIN RETURN NEW; END $$"
            ),
        ],
    );
    let load = |kind: Kind, name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .trigger_reads(kind, SCHEMA, "gauges", name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.trigger_def(kind, SCHEMA, "gauges", name, &rows, quote)
    };
    for (kind, from, to) in [
        (Kind::Trigger, "AFTER", "BEFORE"),
        (Kind::Rule, "INSERT", "UPDATE"),
    ] {
        let body = forms
            .new_trigger_body(kind, SCHEMA, "gauges", quote)
            .replace("<function>", &format!("{SCHEMA}.touch"));
        let def = TriggerDef {
            schema: SCHEMA.into(),
            table: "gauges".into(),
            name: "first".into(),
            body,
        };
        run(&conn, &[forms.create_trigger(kind, &def, quote)]);
        let created = load(kind, "first").expect("created");
        println!("{kind:?}: {}", created.body);
        assert!(created.body.contains(from), "{}", created.body);

        let changed = TriggerDef {
            body: created.body.replace(from, to),
            ..created.clone()
        };
        run(&conn, &forms.alter_trigger(kind, &created, &changed, quote));
        let altered = load(kind, "first").expect("altered");
        assert!(altered.body.contains(to), "{}", altered.body);
        assert!(
            forms
                .alter_trigger(kind, &altered, &altered, quote)
                .is_empty()
        );

        let renamed = TriggerDef {
            name: "second".into(),
            ..altered.clone()
        };
        run(&conn, &forms.alter_trigger(kind, &altered, &renamed, quote));
        assert_eq!(load(kind, "first"), None);
        assert_eq!(load(kind, "second").expect("renamed").body, altered.body);

        run(
            &conn,
            &[forms.drop_trigger(kind, SCHEMA, "gauges", "second", quote)],
        );
        assert_eq!(load(kind, "second"), None);
    }
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

/// Every column of the sample, as the table form loads it, has only the
/// length, precision and scale its type takes: the form drops the others.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sample_columns_take_their_modifiers() {
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let tables = children(
        &conn,
        &Node::Folder {
            db: "waterdata".into(),
            schema: "hydro".into(),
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

#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn database_properties_fill_their_pages() {
    for db in ["waterdata", "template0"] {
        let properties = DIALECT.forms().database_pages("postgres", db);
        let shared = connect(&properties.run_in);
        // template0 refuses connections: its own pages stay empty.
        let own = (db == "waterdata").then(|| connect(db));
        let mut pages = Vec::new();
        for (ix, (page, (sql, params))) in
            properties.pages.iter().zip(&properties.reads).enumerate()
        {
            let conn = match (properties.local.contains(&ix), &own) {
                (false, _) => &shared,
                (true, Some(own)) => own,
                (true, None) => continue,
            };
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            let rows = rows(conn, sql, &params);
            for row in &rows {
                assert_eq!(row.len(), page.content.columns(), "{}: {row:?}", page.title);
            }
            pages.push((page.title, rows));
        }
        let page = |title: &str| &pages.iter().find(|(t, _)| *t == title).unwrap().1;
        assert_eq!(page("General")[0][0].as_deref(), Some(db));
        assert!(
            page("Privileges")
                .iter()
                .any(|row| row[1].as_deref() == Some("CONNECT"))
        );
        if db == "waterdata" {
            assert!(
                page("Settings")
                    .iter()
                    .any(|row| row[1].as_deref() == Some("search_path")),
                "{:?}",
                page("Settings")
            );
            assert!(
                page("Schemas")
                    .iter()
                    .any(|row| row[0].as_deref() == Some("hydro"))
            );
            assert!(
                page("Extensions")
                    .iter()
                    .any(|row| row[0].as_deref() == Some("plpgsql"))
            );
            assert_eq!(
                page("Largest Tables")[0][1].as_deref(),
                Some("measurements")
            );
            assert_eq!(page("Space Usage").len(), 1);
        }
    }
}

/// Script Object of every trigger and rule of the sample: CREATE (after a
/// DROP IF EXISTS), ALTER and DROP run, in a transaction rolled back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_triggers_and_rules() {
    use wds_catalog::scripts::{ScriptOptions, Scripted};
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
    let mut scripted = 0;
    conn.begin().unwrap();
    for folder in [Folder::Triggers, Folder::Rules] {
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
                run(&conn, &statements);
                scripted += 1;
            }
        }
    }
    conn.rollback().unwrap();
    assert!(scripted >= 9, "{scripted} scripts");
}

/// Procedures and functions through the forms: created from the new
/// source, read back by name and arguments, replaced, renamed, commented,
/// granted and dropped; and a system function read as Alter shows it.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn procedures_and_functions_through_the_forms() {
    use wds_catalog::forms::RoutineDef;
    use wds_catalog::table::{Grant, Privilege};
    const SCHEMA: &str = "wds_routine_test";
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
        ],
    );
    let load = |folder: Folder, schema: &str, listed: &str| -> Result<RoutineDef, String> {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .routine_reads(schema, listed)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.routine_def(folder, schema, listed, &rows, quote)
    };
    for folder in [Folder::Functions, Folder::Procedures] {
        let source = forms.new_routine_source(folder).unwrap();
        run(
            &conn,
            &forms.create_routine(folder, SCHEMA, "touch", source, quote),
        );
        let node = Node::Folder {
            db: "waterdata".into(),
            schema: SCHEMA.into(),
            folder,
        };
        // Functions starts with System Functions.
        let objects: Vec<Child> = children(&conn, &node)
            .into_iter()
            .filter(|child| matches!(child.node, Node::Object { .. }))
            .collect();
        let listed = labels(&objects);
        assert_eq!(listed.len(), 1);
        // A procedure's arguments say IN.
        let touch = load(folder, SCHEMA, &listed[0]).expect("created");
        println!("{}", touch.source);
        assert_eq!(touch.procedure, folder == Folder::Procedures);
        assert_eq!(listed[0], format!("touch({})", touch.arguments));
        let renamed = format!("touched({})", touch.arguments);
        let changed = RoutineDef {
            name: "touched".into(),
            source: touch.source.replace("BEGIN", "BEGIN\n    PERFORM 1;"),
            comment: "Touches".into(),
            grants: vec![Grant {
                grantee: "analyst".into(),
                privileges: BTreeMap::from([(Privilege::Execute, false)]),
            }],
            ..touch.clone()
        };
        run(&conn, &forms.alter_routine(&touch, &changed, quote));
        assert!(load(folder, SCHEMA, &listed[0]).is_err());
        let touched = load(folder, SCHEMA, &renamed).expect("renamed");
        assert!(touched.source.contains("PERFORM 1;"), "{}", touched.source);
        assert_eq!(touched.comment, "Touches");
        // The first grant writes out PUBLIC's default EXECUTE.
        let granted: Vec<&Grant> = touched
            .grants
            .iter()
            .filter(|g| g.grantee != "PUBLIC")
            .collect();
        assert_eq!(granted, changed.grants.iter().collect::<Vec<_>>());
        assert!(forms.alter_routine(&touched, &touched, quote).is_empty());
        run(
            &conn,
            &[forms.drop_routine(folder, SCHEMA, &renamed, quote)],
        );
        assert!(
            children(&conn, &node)
                .iter()
                .all(|child| !matches!(child.node, Node::Object { .. }))
        );
    }
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);

    let system = Node::Folder {
        db: "waterdata".into(),
        schema: "pg_catalog".into(),
        folder: Folder::SystemFunctions,
    };
    let first = children(&conn, &system).remove(0);
    let Node::Object { schema, name, .. } = &first.node else {
        panic!("{first:?}");
    };
    let def = load(Folder::Functions, schema, name).expect("system function");
    assert!(
        def.source.starts_with("CREATE OR REPLACE FUNCTION"),
        "{}",
        def.source
    );
}

/// Script Object of the sample's types: each CREATE makes a copy under
/// another name, in a transaction rolled back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_datatypes() {
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: true,
        grants: false,
        format_select: false,
    };
    let node = Node::Folder {
        db: "waterdata".into(),
        schema: "hydro".into(),
        folder: Folder::Datatypes,
    };
    let mut created = 0;
    conn.begin().unwrap();
    for child in children(&conn, &node) {
        let Node::Object { schema, name, .. } = &child.node else {
            continue;
        };
        let object = Scripted {
            folder: Some(Folder::Datatypes),
            schema: schema.clone(),
            name: name.clone(),
            table: String::new(),
        };
        let script = |verb| {
            let rows: Vec<Vec<wds_catalog::Row>> = scripts
                .reads(&object, verb, &o)
                .iter()
                .map(|(sql, params)| {
                    let params: Vec<&str> = params.iter().map(String::as_str).collect();
                    rows(&conn, sql, &params)
                })
                .collect();
            scripts.script(&object, verb, &rows, &o)
        };
        assert_eq!(
            script(Verb::Drop).unwrap(),
            [format!("DROP TYPE IF EXISTS hydro.{name}")]
        );
        let statements = match script(Verb::Create) {
            Ok(statements) => statements,
            Err(err) if name.contains("multirange") => {
                println!("{err}");
                continue;
            }
            Err(err) => panic!("{name}: {err}"),
        };
        let copy = format!("hydro.{name}_copy");
        let statements: Vec<String> = statements
            .iter()
            .map(|s| s.replace(&format!("hydro.{name} "), &format!("{copy} ")))
            .collect();
        println!("{}", statements.join(";\n"));
        assert!(statements[0].starts_with(&format!("CREATE TYPE {copy} ")));
        run(&conn, &statements);
        created += 1;
    }
    conn.rollback().unwrap();
    assert!(created >= 4, "{created} types");
}

/// Domains through the forms: the sample's read, one created, altered,
/// renamed, commented, granted and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn domains_through_the_forms() {
    use wds_catalog::forms::DomainDef;
    use wds_catalog::table::{Grant, Privilege};
    const SCHEMA: &str = "wds_domain_test";
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    let load = |schema: &str, name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .domain_reads(schema, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.domain_def(schema, name, &rows)
    };
    let code = load("hydro", "station_code").expect("sample domain");
    println!("{code:?}");
    assert_eq!(code.data_type, "text");
    assert!(!code.checks.is_empty());

    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
        ],
    );
    let def = DomainDef {
        schema: SCHEMA.into(),
        name: "depth".into(),
        data_type: "numeric(7,1)".into(),
        default: "0".into(),
        not_null: true,
        checks: vec![("depth_positive".into(), "VALUE >= 0".into())],
        comment: "Water depth".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_domain(&def, quote));
    let created = load(SCHEMA, "depth").expect("created");
    assert_eq!(created.data_type, "numeric(7,1)");
    assert!(created.not_null);
    assert_eq!(created.comment, "Water depth");
    assert_eq!(created.checks[0].0, "depth_positive");
    let changed = DomainDef {
        name: "level".into(),
        default: String::new(),
        not_null: false,
        checks: vec![
            ("depth_positive".into(), "VALUE >= -10".into()),
            ("depth_small".into(), "VALUE < 1000".into()),
        ],
        comment: String::new(),
        grants: vec![Grant {
            grantee: "analyst".into(),
            privileges: BTreeMap::from([(Privilege::Usage, false)]),
        }],
        ..created.clone()
    };
    run(&conn, &forms.alter_domain(&created, &changed, quote));
    assert_eq!(load(SCHEMA, "depth"), None);
    let altered = load(SCHEMA, "level").expect("renamed");
    println!("{altered:?}");
    assert_eq!(altered.default, "");
    assert!(!altered.not_null);
    assert_eq!(altered.checks.len(), 2);
    assert_eq!(altered.comment, "");
    assert!(altered.grants.iter().any(|g| g.grantee == "analyst"));
    assert!(forms.alter_domain(&altered, &altered, quote).is_empty());
    run(&conn, &[forms.drop_domain(SCHEMA, "level", quote)]);
    assert_eq!(load(SCHEMA, "level"), None);
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

/// Types through the forms: an enum and a composite type created, read
/// back, altered, renamed, commented, granted and dropped; a value cannot
/// be taken out of an enum.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn datatypes_through_the_forms() {
    use wds_catalog::forms::{TypeDef, TypeKind, TypePart};
    use wds_catalog::table::{Grant, Privilege};
    const SCHEMA: &str = "wds_type_test";
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
        ],
    );
    let load = |name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .datatype_reads(SCHEMA, name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.datatype_def(SCHEMA, name, &rows)
    };
    let part = |name: &str, data_type: &str| TypePart {
        name: name.into(),
        data_type: data_type.into(),
        ..Default::default()
    };
    let level = TypeDef {
        schema: SCHEMA.into(),
        name: "level".into(),
        kind: TypeKind::Enum,
        parts: vec![part("green", ""), part("red", "")],
        comment: "Alert levels".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_datatype(&level, quote));
    let created = load("level").expect("enum");
    assert_eq!(created.kind, TypeKind::Enum);
    assert_eq!(created.comment, "Alert levels");
    let mut changed = created.clone();
    changed.parts.insert(1, part("yellow", ""));
    changed.parts[2].name = "crimson".into();
    changed.name = "alert".into();
    changed.grants = vec![Grant {
        grantee: "analyst".into(),
        privileges: BTreeMap::from([(Privilege::Usage, false)]),
    }];
    run(
        &conn,
        &forms.alter_datatype(&created, &changed, quote).unwrap(),
    );
    assert_eq!(load("level"), None);
    let altered = load("alert").expect("renamed");
    let values: Vec<&str> = altered.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(values, ["green", "yellow", "crimson"]);
    assert!(altered.grants.iter().any(|g| g.grantee == "analyst"));
    let mut fewer = altered.clone();
    fewer.parts.pop();
    assert!(forms.alter_datatype(&altered, &fewer, quote).is_err());

    let point = TypeDef {
        schema: SCHEMA.into(),
        name: "point".into(),
        kind: TypeKind::Composite,
        parts: vec![
            part("lat", "double precision"),
            part("lon", "double precision"),
        ],
        ..Default::default()
    };
    run(&conn, &forms.create_datatype(&point, quote));
    let created = load("point").expect("composite");
    let mut changed = created.clone();
    changed.parts.remove(0);
    changed.parts[0].name = "longitude".into();
    changed.parts[0].data_type = "numeric(9,6)".into();
    changed.parts.push(part("alt", "real"));
    run(
        &conn,
        &forms.alter_datatype(&created, &changed, quote).unwrap(),
    );
    let altered = load("point").expect("altered");
    let attributes: Vec<(&str, &str)> = altered
        .parts
        .iter()
        .map(|p| (p.name.as_str(), p.data_type.as_str()))
        .collect();
    assert_eq!(attributes, [("longitude", "numeric(9,6)"), ("alt", "real")]);
    assert!(
        forms
            .alter_datatype(&altered, &altered, quote)
            .unwrap()
            .is_empty()
    );

    let range = TypeDef {
        schema: SCHEMA.into(),
        name: "depth_range".into(),
        kind: TypeKind::Range,
        subtype: "numeric".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_datatype(&range, quote));
    assert_eq!(load("depth_range").expect("range").subtype, "numeric");
    run(
        &conn,
        &[
            forms.drop_datatype(SCHEMA, "depth_range", quote),
            forms.drop_datatype(SCHEMA, "point", quote),
            forms.drop_datatype(SCHEMA, "alert", quote),
        ],
    );
    assert_eq!(load("alert"), None);
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

/// Every Script Object of the sample's types and domains; each domain's
/// CREATE makes a copy, and USAGE granted comes back in GRANT and REVOKE,
/// in a transaction rolled back.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_types_and_domains() {
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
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
    conn.begin().unwrap();
    run(
        &conn,
        &[
            "GRANT USAGE ON TYPE hydro.alert_level TO analyst".into(),
            "GRANT USAGE ON DOMAIN hydro.level_cm TO analyst WITH GRANT OPTION".into(),
        ],
    );
    let mut scripted = 0;
    for folder in [Folder::Datatypes, Folder::Domains] {
        let node = Node::Folder {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder,
        };
        for child in children(&conn, &node) {
            let Node::Object { schema, name, .. } = &child.node else {
                continue;
            };
            let object = Scripted {
                folder: Some(folder),
                schema: schema.clone(),
                name: name.clone(),
                table: String::new(),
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
                let statements = match scripts.script(&object, verb, &rows, &o) {
                    Ok(statements) => statements,
                    Err(err) if name.contains("multirange") => {
                        println!("{err}");
                        continue;
                    }
                    Err(err) => panic!("{name} {verb:?}: {err}"),
                };
                println!("{name} {verb:?}: {statements:?}");
                common::says_what_it_does(verb, &statements);
                match (name.as_str(), verb) {
                    // With PUBLIC's default USAGE, written out by the grant.
                    ("alert_level", Verb::Grant) => assert!(
                        statements
                            .contains(&"GRANT USAGE ON TYPE hydro.alert_level TO analyst".into()),
                        "{statements:?}"
                    ),
                    ("level_cm", Verb::Revoke) => assert!(
                        statements.contains(
                            &"REVOKE USAGE ON DOMAIN hydro.level_cm FROM analyst CASCADE".into()
                        ),
                        "{statements:?}"
                    ),
                    (_, Verb::Alter) => assert!(statements[0].starts_with("ALTER ")),
                    (_, Verb::Create) if folder == Folder::Domains => {
                        let copy: Vec<String> = statements
                            .iter()
                            .map(|s| {
                                s.replace(&format!("hydro.{name}"), &format!("hydro.{name}_copy"))
                            })
                            .collect();
                        run(&conn, &copy);
                    }
                    _ => {}
                }
                scripted += 1;
            }
        }
    }
    conn.rollback().unwrap();
    assert!(scripted >= 25, "{scripted} scripts");
}

/// Operators through the forms: the sample's read back by its listed name;
/// an infix and a prefix operator created, given estimators, a commutator,
/// HASHES and a comment, refused what PostgreSQL cannot change, and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn operators_through_the_forms() {
    use wds_catalog::forms::OperatorDef;
    const SCHEMA: &str = "wds_operator_test";
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    // The schema's own; the system's follow them.
    let listed = |schema: &str| -> Vec<String> {
        let node = Node::Folder {
            db: "waterdata".into(),
            schema: schema.into(),
            folder: Folder::Operators,
        };
        children(&conn, &node)
            .into_iter()
            .filter_map(|child| match child.node {
                Node::Object {
                    schema: own, name, ..
                } if own == schema => Some(name),
                _ => None,
            })
            .collect()
    };
    let load = |schema: &str, listed: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .operator_reads(schema, listed)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.operator_def(schema, &rows)
    };
    let sample = listed("hydro");
    println!("{sample:?}");
    let distance = load("hydro", &sample[0]).expect("sample operator");
    println!("{distance:?}");
    assert_eq!(distance.name, "<->");
    assert_eq!(distance.function, "hydro.geo_distance_km");
    assert_eq!(distance.commutator, "OPERATOR(hydro.<->)");

    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
            format!(
                "CREATE FUNCTION {SCHEMA}.near(a numeric, b numeric) RETURNS boolean \
                 LANGUAGE sql IMMUTABLE AS 'select abs(a - b) < 1'"
            ),
            format!(
                "CREATE FUNCTION {SCHEMA}.halve(a numeric) RETURNS numeric \
                 LANGUAGE sql IMMUTABLE AS 'select a / 2'"
            ),
        ],
    );
    let near = OperatorDef {
        schema: SCHEMA.into(),
        name: "~==".into(),
        left: "numeric".into(),
        right: "numeric".into(),
        function: format!("{SCHEMA}.near"),
        restrict: "eqsel".into(),
        ..Default::default()
    };
    let halve = OperatorDef {
        schema: SCHEMA.into(),
        name: "~/".into(),
        right: "numeric".into(),
        function: format!("{SCHEMA}.halve"),
        comment: "Half of it".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_operator(&near, quote));
    run(&conn, &forms.create_operator(&halve, quote));
    let names = listed(SCHEMA);
    assert_eq!(names, ["~/(NONE, numeric)", "~==(numeric, numeric)"]);
    let created = load(SCHEMA, &names[1]).expect("created");
    assert_eq!(created.restrict, "eqsel");
    assert_eq!(created.commutator, "");
    let prefix = load(SCHEMA, &names[0]).expect("prefix");
    assert_eq!(prefix.left, "");
    assert_eq!(prefix.comment, "Half of it");

    let changed = OperatorDef {
        restrict: String::new(),
        join: "eqjoinsel".into(),
        commutator: format!("OPERATOR({SCHEMA}.~==)"),
        hashes: true,
        comment: "Within one".into(),
        ..created.clone()
    };
    let statements = forms.alter_operator(&created, &changed, quote).unwrap();
    println!("{statements:?}");
    run(&conn, &statements);
    let altered = load(SCHEMA, &names[1]).expect("altered");
    println!("{altered:?}");
    assert_eq!(altered, changed);
    assert!(
        forms
            .alter_operator(&altered, &altered, quote)
            .unwrap()
            .is_empty()
    );
    let unhashed = OperatorDef {
        hashes: false,
        ..altered.clone()
    };
    assert!(forms.alter_operator(&altered, &unhashed, quote).is_err());
    let retyped = OperatorDef {
        right: "integer".into(),
        ..altered.clone()
    };
    assert!(forms.alter_operator(&altered, &retyped, quote).is_err());

    run(&conn, &[forms.drop_operator(&altered, quote)]);
    run(&conn, &[forms.drop_operator(&prefix, quote)]);
    assert!(listed(SCHEMA).is_empty());
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

/// Aggregates through the forms: the sample's read back; one created with
/// its options, renamed, commented, granted EXECUTE, refused a new state
/// type, and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn aggregates_through_the_forms() {
    use wds_catalog::forms::AggregateDef;
    use wds_catalog::table::{Grant, Privilege};
    const SCHEMA: &str = "wds_aggregate_test";
    let conn = connect("waterdata");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    let load = |schema: &str, listed: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .aggregate_reads(schema, listed)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.aggregate_def(schema, &rows)
    };
    let spread = load("hydro", "spread(numeric)").expect("sample aggregate");
    println!("{spread:?}");
    assert_eq!(spread.state_function, "hydro.spread_step");
    assert_eq!(spread.state_type, "numeric[]");
    assert_eq!(spread.final_function, "hydro.spread_final");
    assert_eq!(spread.comment, "Maximum minus minimum");

    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
            format!(
                "CREATE FUNCTION {SCHEMA}.add_up(total numeric, value numeric) RETURNS numeric \
                 LANGUAGE sql IMMUTABLE AS 'select total + coalesce(value, 0)'"
            ),
        ],
    );
    let def = AggregateDef {
        schema: SCHEMA.into(),
        name: "total".into(),
        arguments: "numeric".into(),
        state_function: format!("{SCHEMA}.add_up"),
        state_type: "numeric".into(),
        initial_condition: "0".into(),
        combine_function: format!("{SCHEMA}.add_up"),
        parallel: "SAFE".into(),
        comment: "Sum, zero when empty".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_aggregate(&def, quote));
    let node = Node::Folder {
        db: "waterdata".into(),
        schema: SCHEMA.into(),
        folder: Folder::Aggregates,
    };
    let listed = children(&conn, &node);
    let names: Vec<String> = listed
        .iter()
        .filter_map(|child| match &child.node {
            Node::Object { schema, name, .. } if schema == SCHEMA => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["total(numeric)"]);
    // The system's come first, in their own folder.
    assert_eq!(labels(&listed), ["System Aggregates", "total(numeric)"]);
    let system = labels(&children(&conn, &listed[0].node));
    assert!(system.contains(&"avg(integer)".to_owned()), "{system:?}");
    let created = load(SCHEMA, "total(numeric)").expect("created");
    println!("{created:?}");
    assert_eq!(created.initial_condition, "0");
    assert_eq!(created.combine_function, format!("{SCHEMA}.add_up"));
    assert_eq!(created.parallel, "SAFE");
    assert_eq!(created.comment, "Sum, zero when empty");

    let changed = AggregateDef {
        name: "grand_total".into(),
        comment: String::new(),
        grants: vec![Grant {
            grantee: "analyst".into(),
            privileges: BTreeMap::from([(Privilege::Execute, false)]),
        }],
        ..created.clone()
    };
    let statements = forms.alter_aggregate(&created, &changed, quote).unwrap();
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(SCHEMA, "total(numeric)"), None);
    let altered = load(SCHEMA, "grand_total(numeric)").expect("renamed");
    assert_eq!(altered.comment, "");
    assert!(altered.grants.iter().any(|g| g.grantee == "analyst"));
    assert!(
        forms
            .alter_aggregate(&altered, &altered, quote)
            .unwrap()
            .is_empty()
    );
    let restated = AggregateDef {
        state_type: "integer".into(),
        ..altered.clone()
    };
    assert!(forms.alter_aggregate(&altered, &restated, quote).is_err());

    run(&conn, &[forms.drop_aggregate(&altered, quote)]);
    assert_eq!(load(SCHEMA, "grand_total(numeric)"), None);
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

/// Every Script Object of the sample's operators and aggregates; each
/// CREATE makes a copy, and EXECUTE granted comes back in GRANT and REVOKE,
/// in a transaction rolled back. The system's have none.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_operators_and_aggregates() {
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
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
    conn.begin().unwrap();
    run(
        &conn,
        &["GRANT EXECUTE ON FUNCTION hydro.spread(numeric) TO analyst".into()],
    );
    for folder in [Folder::SystemOperators, Folder::SystemAggregates] {
        assert!(scripts.menu(Some(folder)).is_empty());
    }
    let mut scripted = 0;
    for folder in [Folder::Operators, Folder::Aggregates] {
        let node = Node::Folder {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder,
        };
        for child in children(&conn, &node) {
            let Node::Object { schema, name, .. } = &child.node else {
                continue;
            };
            let object = Scripted {
                folder: Some(folder),
                schema: schema.clone(),
                name: name.clone(),
                table: String::new(),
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
                    .unwrap_or_else(|err| panic!("{schema}.{name} {verb:?}: {err}"));
                println!("{name} {verb:?}: {statements:?}");
                common::says_what_it_does(verb, &statements);
                match (name.as_str(), verb) {
                    ("spread(numeric)", Verb::Grant) => assert!(
                        statements.contains(
                            &"GRANT EXECUTE ON FUNCTION hydro.spread(numeric) TO analyst".into()
                        ),
                        "{statements:?}"
                    ),
                    ("spread(numeric)", Verb::Revoke) => assert!(
                        statements.contains(
                            &"REVOKE EXECUTE ON FUNCTION hydro.spread(numeric) FROM analyst".into()
                        ),
                        "{statements:?}"
                    ),
                    (_, Verb::Alter) => assert!(statements[0].starts_with("ALTER ")),
                    (_, Verb::Create) => {
                        // Another symbol or name, the commutator following.
                        let copy: Vec<String> = statements
                            .iter()
                            .map(|s| {
                                s.replace("hydro.<->", "hydro.<~>")
                                    .replace("hydro.spread(", "hydro.spread_copy(")
                            })
                            .collect();
                        run(&conn, &copy);
                    }
                    _ => {}
                }
                scripted += 1;
            }
        }
    }
    conn.rollback().unwrap();
    assert_eq!(scripted, 8, "{scripted} scripts");
}

/// Every Script Object of the sample's procedures and functions, run where
/// it makes sense in a transaction rolled back, and CREATE of the system
/// functions listed.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_procedures_and_functions() {
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
    let conn = connect("waterdata");
    let scripts = DIALECT.scripts();
    let o = ScriptOptions {
        quote: Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: true,
        grants: false,
        format_select: false,
    };
    conn.begin().unwrap();
    let (mut scripted, mut system) = (0, 0);
    for folder in [Folder::Functions, Folder::Procedures] {
        let node = Node::Folder {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder,
        };
        let listed = children(&conn, &node);
        let system_folder = listed
            .iter()
            .find(|child| matches!(child.node, Node::Folder { .. }))
            .map(|child| children(&conn, &child.node))
            .unwrap_or_default();
        for child in listed.iter().chain(&system_folder) {
            let Node::Object {
                schema,
                name,
                folder,
                ..
            } = &child.node
            else {
                continue;
            };
            let object = Scripted {
                folder: Some(*folder),
                schema: schema.clone(),
                name: name.clone(),
                table: String::new(),
            };
            for &verb in scripts.scripted(Some(*folder)) {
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
                    .unwrap_or_else(|err| panic!("{schema}.{name} {verb:?}: {err}"));
                common::says_what_it_does(verb, &statements);
                let first = statements[0].as_str();
                match verb {
                    Verb::Create => assert!(
                        first.starts_with("CREATE FUNCTION")
                            || first.starts_with("CREATE PROCEDURE"),
                        "{statements:?}"
                    ),
                    Verb::Execute => assert!(
                        first.starts_with("SELECT ") || first.starts_with("CALL "),
                        "{statements:?}"
                    ),
                    Verb::ExecuteBind => assert!(
                        first.starts_with("PREPARE ") || first.starts_with("DO $$"),
                        "{statements:?}"
                    ),
                    _ => {}
                }
                if folder.is_system() {
                    system += 1;
                    continue;
                }
                println!("{name} {verb:?}: {statements:?}");
                match verb {
                    Verb::CreateOrReplace => {
                        assert!(first.starts_with("CREATE OR REPLACE"));
                        run(&conn, &statements);
                    }
                    Verb::Drop => assert!(first.starts_with("DROP ")),
                    _ => {}
                }
                scripted += 1;
            }
        }
    }
    // Always quoted, the name in the definition is too.
    let quoted = ScriptOptions {
        quote: Quote::Always,
        ..o
    };
    let object = Scripted {
        folder: Some(Folder::Procedures),
        schema: "hydro".into(),
        name: "acknowledge_alerts(IN p_code text)".into(),
        table: String::new(),
    };
    let script_of = |object: &Scripted, verb: Verb, o: &ScriptOptions| {
        let rows: Vec<Vec<wds_catalog::Row>> = scripts
            .reads(object, verb, o)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        scripts.script(object, verb, &rows, o).unwrap()
    };
    let create = script_of(&object, Verb::CreateOrReplace, &quoted);
    assert!(
        create[0].starts_with(
            "CREATE OR REPLACE PROCEDURE \"hydro\".\"acknowledge_alerts\"(IN p_code text)"
        ),
        "{create:?}"
    );
    run(&conn, &create);

    // Run with values filled in: the procedure in its DO block, the
    // function as a prepared statement.
    let bind = script_of(&object, Verb::ExecuteBind, &o);
    println!("{bind:?}");
    assert!(bind[0].contains("p_code text := <p_code>;"), "{bind:?}");
    run(&conn, &[bind[0].replace("<p_code>", "'XX001'")]);
    let function = Scripted {
        folder: Some(Folder::Functions),
        schema: "hydro".into(),
        name: "cm_to_m(cm numeric)".into(),
        table: String::new(),
    };
    assert_eq!(
        script_of(&function, Verb::Execute, &o),
        ["SELECT hydro.cm_to_m(<cm>)"]
    );
    let bind = script_of(&function, Verb::ExecuteBind, &o);
    assert_eq!(
        bind,
        [
            "PREPARE cm_to_m_bind(numeric) AS\n    SELECT hydro.cm_to_m($1)",
            "EXECUTE cm_to_m_bind(<cm>)",
            "DEALLOCATE cm_to_m_bind",
        ]
    );
    run(&conn, &bind[..1]);
    let metres = rows(&conn, &bind[1].replace("<cm>", "150"), &[]);
    println!("{metres:?}");
    assert!(
        metres[0][0]
            .as_deref()
            .is_some_and(|m| m.starts_with("1.5"))
    );
    run(&conn, &bind[2..]);
    // A notice comes back with the results.
    let results = conn
        .execute("DO $$ BEGIN RAISE NOTICE 'from the server'; END $$", None)
        .unwrap();
    assert!(
        results.iter().any(
            |r| matches!(r, wds_jdbc::StatementResult::Message(m) if m.contains("from the server"))
        ),
        "{results:?}"
    );
    conn.rollback().unwrap();
    println!("{scripted} scripts, {system} of the system's");
    assert!(scripted >= 10, "{scripted} scripts");
    assert!(system >= 1, "{system} of the system's");
}

/// A view and a materialized view expand like a table: their columns, what
/// they read under Dependencies, and their rules or indexes.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn views_list_their_parts() {
    let conn = connect("waterdata");
    let object = |folder: Folder, name: &str| Node::Object {
        db: "waterdata".into(),
        schema: "hydro".into(),
        folder,
        name: name.into(),
        table: String::new(),
    };
    for (folder, name, parts, reads) in [
        (
            Folder::Views,
            "open_alerts",
            ["Columns", "Dependencies", "Rules"],
            ["hydro.alerts", "hydro.stations"],
        ),
        (
            Folder::MaterializedViews,
            "daily_summary",
            ["Columns", "Dependencies", "Indexes"],
            ["hydro.measurements", "hydro.measurements"],
        ),
    ] {
        let view = object(folder, name);
        assert!(!view.is_leaf());
        let listed = children(&conn, &view);
        assert_eq!(labels(&listed), parts);
        assert!(!listed[0].empty, "{name} has columns");
        let dependencies = labels(&children(&conn, &listed[1].node));
        println!("{name}: {dependencies:?}");
        assert_eq!(dependencies[0], "Referenced By");
        for table in reads {
            assert!(dependencies.contains(&table.to_owned()), "{dependencies:?}");
        }
    }
}

/// Sequences through the forms: the sample's read back with the column it
/// goes with; one created, renamed, restarted, given a comment and USAGE,
/// and dropped.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn sequences_through_the_forms() {
    use wds_catalog::forms::SequenceDef;
    use wds_catalog::table::{Grant, Privilege};
    const SCHEMA: &str = "wds_sequence_test";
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
    assert_eq!(sample.data_type, "bigint");
    assert_eq!(sample.start, "1000");
    assert_eq!(sample.owned_by, "alerts.alert_no");

    run(
        &conn,
        &[
            format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE"),
            format!("CREATE SCHEMA {SCHEMA}"),
            format!("CREATE TABLE {SCHEMA}.gauges (gauge_no integer)"),
        ],
    );
    let def = SequenceDef {
        schema: SCHEMA.into(),
        name: "gauge_seq".into(),
        data_type: "integer".into(),
        start: "10".into(),
        increment: "10".into(),
        maximum: "100000".into(),
        cache: "5".into(),
        owned_by: format!("{SCHEMA}.gauges.gauge_no"),
        comment: "Gauge numbers".into(),
        ..Default::default()
    };
    run(&conn, &forms.create_sequence(&def, quote));
    let created = load(SCHEMA, "gauge_seq").expect("created");
    println!("{created:?}");
    assert_eq!(
        (created.data_type.as_str(), created.start.as_str()),
        ("integer", "10")
    );
    assert_eq!(created.maximum, "100000");
    assert_eq!(created.owned_by, "gauges.gauge_no");
    assert_eq!(created.comment, "Gauge numbers");

    let changed = SequenceDef {
        name: "gauge_no_seq".into(),
        data_type: "bigint".into(),
        increment: "1".into(),
        maximum: String::new(),
        owned_by: String::new(),
        restart: "500".into(),
        cycle: true,
        comment: String::new(),
        grants: vec![Grant {
            grantee: "analyst".into(),
            privileges: BTreeMap::from([(Privilege::Usage, false)]),
        }],
        ..created.clone()
    };
    let statements = forms.alter_sequence(&created, &changed, quote).unwrap();
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(SCHEMA, "gauge_seq"), None);
    let altered = load(SCHEMA, "gauge_no_seq").expect("renamed");
    println!("{altered:?}");
    assert_eq!(altered.data_type, "bigint");
    assert_eq!(altered.maximum, "9223372036854775807");
    assert!(altered.cycle);
    assert_eq!(altered.owned_by, "");
    assert_eq!(altered.comment, "");
    assert!(altered.grants.iter().any(|g| g.grantee == "analyst"));
    let next = rows(
        &conn,
        "select nextval(?)::text",
        &[&format!("{SCHEMA}.gauge_no_seq")],
    );
    assert_eq!(next[0][0].as_deref(), Some("500"));
    assert!(
        forms
            .alter_sequence(&altered, &altered, quote)
            .unwrap()
            .is_empty()
    );

    run(&conn, &[forms.drop_sequence(SCHEMA, "gauge_no_seq", quote)]);
    assert_eq!(load(SCHEMA, "gauge_no_seq"), None);
    run(&conn, &[format!("DROP SCHEMA {SCHEMA} CASCADE")]);
}

/// Every Script Object of the sample's sequences, run in a transaction
/// rolled back: CREATE as a copy, ALTER as it is. System views script their
/// query and grants, and read back for their properties.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn scripts_sequences_and_system_views() {
    use wds_catalog::scripts::{ScriptOptions, Scripted, Verb};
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
    conn.begin().unwrap();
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
            }
            Verb::Alter => run(&conn, &statements),
            Verb::Drop => assert_eq!(statements, ["DROP SEQUENCE hydro.alert_number_seq"]),
            Verb::Grant => assert!(
                statements
                    .iter()
                    .any(|s| s.contains("ON SEQUENCE hydro.alert_number_seq TO wds_writer")),
                "{statements:?}"
            ),
            _ => {}
        }
    }
    conn.rollback().unwrap();
    assert_eq!(
        scripts.scripted(Some(Folder::SystemViews)),
        [
            Verb::SelectAll,
            Verb::Select,
            Verb::Create,
            Verb::Grant,
            Verb::Revoke
        ]
    );
    let create = script(
        Folder::SystemViews,
        "information_schema",
        "tables",
        Verb::Create,
    );
    println!("{create:?}");
    assert!(
        create[0].starts_with("CREATE VIEW information_schema.tables"),
        "{create:?}"
    );
    let grant = script(
        Folder::SystemViews,
        "information_schema",
        "tables",
        Verb::Grant,
    );
    assert!(grant.iter().any(|s| s.ends_with("TO PUBLIC")), "{grant:?}");
    let forms = DIALECT.forms();
    let reads: Vec<Vec<wds_catalog::Row>> = forms
        .view_reads("pg_catalog", "pg_stat_activity")
        .iter()
        .map(|(sql, params)| {
            let params: Vec<&str> = params.iter().map(String::as_str).collect();
            rows(&conn, sql, &params)
        })
        .collect();
    let view = forms
        .view_def("pg_catalog", "pg_stat_activity", &reads, Quote::Needed)
        .expect("a system view's properties");
    assert!(
        view.source.contains("pg_stat_get_activity"),
        "{}",
        view.source
    );
}

/// A role and a user created, altered and dropped through the account
/// forms, with privileges on a database and on objects in it.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn accounts_create_alter_and_drop() {
    use wds_catalog::accounts::ObjectGrant;
    use wds_catalog::table::Privilege::*;
    let accounts = DIALECT.accounts().expect("accounts");
    let quote = Quote::Needed;
    let server = connect("postgres");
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
    let load = |account: &str, role| {
        let rows = read(&server, &accounts.reads(account));
        accounts.account_def(account, role, &rows)
    };
    let objects = |account: &str, kind| {
        let rows = read(
            &waterdata,
            &accounts.object_reads(account, "waterdata", kind),
        );
        accounts.object_grants(&rows)
    };
    // What a run of the test before may have left.
    run(
        &waterdata,
        &[
            "drop owned by \"WDS Gauge\" cascade".into(),
            "drop role if exists \"WDS Gauge\"".into(),
        ]
        .into_iter()
        .filter(|_| {
            !rows(
                &server,
                "select 1 from pg_roles where rolname = 'WDS Gauge'",
                &[],
            )
            .is_empty()
        })
        .collect::<Vec<String>>(),
    );
    run(&server, &["drop role if exists wds_gauge_role".into()]);

    let lists = read(&server, &accounts.lists());
    assert!(
        lists[0]
            .iter()
            .any(|r| r[0].as_deref() == Some("hydro_readers"))
    );
    assert!(
        lists[1]
            .iter()
            .any(|r| r[0].as_deref() == Some("waterdata"))
    );

    let mut role = accounts.new_account(true);
    role.name = "wds_gauge_role".into();
    role.settings.insert("createdb".into(), "1".into());
    run(&server, &accounts.create(&role, quote));
    let made = load("wds_gauge_role", true);
    assert_eq!(made.settings.get("createdb").map(String::as_str), Some("1"));
    assert_eq!(made.settings.get("inherit").map(String::as_str), Some("1"));

    let mut user = accounts.new_account(false);
    user.name = "WDS Gauge".into();
    user.password = "Gauge_2026".into();
    user.roles = vec!["wds_gauge_role".into(), "hydro_readers".into()];
    user.settings.insert("connection_limit".into(), "3".into());
    user.settings
        .insert("valid_until".into(), "2030-01-01 00:00:00+00".into());
    user.access.insert(
        "waterdata".into(),
        [(Connect, false), (Temporary, true)].into(),
    );
    let statements = accounts.create(&user, quote);
    println!("{statements:?}");
    run(&server, &statements);
    let made = load("WDS Gauge", false);
    println!("{made:?}");
    assert_eq!(made.roles, ["hydro_readers", "wds_gauge_role"]);
    assert_eq!(
        made.settings.get("connection_limit").map(String::as_str),
        Some("3")
    );
    assert!(made.settings["valid_until"].starts_with("2030-01-01"));
    assert_eq!(
        made.access["waterdata"],
        [(Connect, false), (Temporary, true)].into()
    );
    let logs_in = rows(
        &server,
        "select rolcanlogin::text from pg_roles where rolname = 'WDS Gauge'",
        &[],
    );
    assert_eq!(logs_in[0][0].as_deref(), Some("true"));

    let changed = wds_catalog::accounts::AccountDef {
        roles: vec!["hydro_readers".into()],
        settings: [("inherit".into(), "1".into())].into(),
        access: [("waterdata".into(), [(Connect, false)].into())].into(),
        ..made.clone()
    };
    let statements = accounts.alter(&made, &changed, quote);
    println!("{statements:?}");
    run(&server, &statements);
    let altered = load("WDS Gauge", false);
    assert_eq!(altered.roles, ["hydro_readers"]);
    assert_eq!(altered.settings, changed.settings);
    assert_eq!(altered.access, changed.access);
    assert!(accounts.alter(&altered, &altered, quote).is_empty());

    // Objects of every kind, granted and revoked in their database.
    for kind in accounts.object_kinds() {
        let before = objects("WDS Gauge", *kind);
        assert!(!before.is_empty(), "{kind:?} lists nothing");
        let first = &before[0];
        let privilege = accounts.object_privileges(*kind)[0];
        let granted = vec![ObjectGrant {
            object: first.object.clone(),
            privileges: [(privilege, true)].into(),
        }];
        let statements =
            accounts.alter_objects("WDS Gauge", "waterdata", *kind, &before, &granted, quote);
        println!("{statements:?}");
        run(&waterdata, &statements);
        let after = objects("WDS Gauge", *kind);
        let now = after
            .iter()
            .find(|g| g.object == first.object)
            .expect("listed");
        assert_eq!(now.privileges, granted[0].privileges, "{kind:?}");
        let statements =
            accounts.alter_objects("WDS Gauge", "waterdata", *kind, &after, &[], quote);
        run(&waterdata, &statements);
        assert!(
            objects("WDS Gauge", *kind)
                .iter()
                .all(|g| g.privileges.is_empty()),
            "{kind:?}"
        );
    }
    let (schema, table) = accounts.object_table("waterdata", "hydro.alerts");
    assert_eq!((schema.as_str(), table.as_str()), ("hydro", "alerts"));

    // The database privileges go before the role can be dropped.
    let revoked = wds_catalog::accounts::AccountDef {
        access: Default::default(),
        ..altered.clone()
    };
    run(&server, &accounts.alter(&altered, &revoked, quote));
    run(&server, &[accounts.drop("WDS Gauge", false)]);
    run(&server, &[accounts.drop("wds_gauge_role", true)]);
    assert!(
        rows(
            &server,
            "select 1 from pg_roles where rolname in ('WDS Gauge', 'wds_gauge_role')",
            &[]
        )
        .is_empty()
    );
}

/// A tablespace made in a directory of the server's, altered and dropped
/// through the forms.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn tablespaces_through_the_forms() {
    use wds_catalog::forms::TablespaceDef;
    use wds_catalog::table::Grant;
    let conn = connect("postgres");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    let load = |name: &str| {
        let rows: Vec<Vec<wds_catalog::Row>> = forms
            .tablespace_reads(name)
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                rows(&conn, sql, &params)
            })
            .collect();
        forms.tablespace_def(name, &rows)
    };
    for name in ["wds_fast", "wds_quick"] {
        run(&conn, &[format!("drop tablespace if exists {name}")]);
    }
    let dir = "/var/lib/postgresql/wds_tablespace";
    run(
        &conn,
        &[format!("copy (select 1) to program 'mkdir -p {dir}'")],
    );
    let def = TablespaceDef {
        name: "wds_fast".into(),
        owner: "postgres".into(),
        location: dir.into(),
        options: vec![("random_page_cost".into(), "1.1".into())],
        comment: "For the tests".into(),
        ..TablespaceDef::default()
    };
    let statements = forms.create_tablespace(&def, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    let made = load("wds_fast").expect("made");
    println!("{made:?}");
    assert_eq!(made.location, dir);
    assert_eq!(made.comment, "For the tests");
    assert!(
        made.options
            .contains(&("random_page_cost".to_owned(), "1.1".to_owned()))
    );
    let changed = TablespaceDef {
        name: "wds_quick".into(),
        owner: "analyst".into(),
        options: made
            .options
            .iter()
            .map(|(k, _)| {
                (
                    k.clone(),
                    if k == "seq_page_cost" {
                        "0.5".into()
                    } else {
                        String::new()
                    },
                )
            })
            .collect(),
        comment: String::new(),
        grants: vec![Grant {
            grantee: "hydro_readers".into(),
            privileges: [(wds_catalog::table::Privilege::Create, false)].into(),
        }],
        ..made.clone()
    };
    let statements = forms.alter_tablespace(&made, &changed, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    let altered = load("wds_quick").expect("renamed");
    assert_eq!(
        altered,
        TablespaceDef {
            location: dir.into(),
            ..changed.clone()
        }
    );
    assert!(forms.alter_tablespace(&altered, &altered, quote).is_empty());
    run(&conn, &[forms.drop_tablespace("wds_quick", quote)]);
    assert!(load("wds_quick").is_none());
}

/// A test database's owner, connection limit and template flag changed by
/// Alter Database.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn alters_databases() {
    const DB: &str = "wds_alter_db";
    let conn = connect("postgres");
    let forms = DIALECT.forms();
    let quote = Quote::Needed;
    run(&conn, &[format!("drop database if exists {DB}")]);
    run(&conn, &[format!("create database {DB}")]);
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
    new.insert("owner".into(), "analyst".into());
    new.insert("connection_limit".into(), "7".into());
    new.insert("is_template".into(), "1".into());
    let statements = forms.alter_database(DB, &old, &new, quote);
    println!("{statements:?}");
    run(&conn, &statements);
    assert_eq!(load(), new);
    run(
        &conn,
        &[
            format!("alter database {DB} is_template false"),
            format!("drop database {DB}"),
        ],
    );
}

/// Schema Script Generator: every object of the sample's schema, scripted in
/// its order and run into an empty database, statement by statement.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn schema_script_runs_in_an_empty_database() {
    use wds_catalog::schema_script::{self, Settings};
    use wds_catalog::scripts::{ScriptOptions, Scripted};
    const TARGET: &str = "wds_script_test";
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
        quote: wds_catalog::Quote::Needed,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: true,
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
    println!("{}", wds_catalog::script(&statements, ""));

    let admin = connect("postgres");
    run(
        &admin,
        &[
            format!("DROP DATABASE IF EXISTS {TARGET} WITH (FORCE)"),
            format!("CREATE DATABASE {TARGET}"),
            format!("ALTER DATABASE {TARGET} SET search_path = hydro, public"),
        ],
    );
    let target = connect(TARGET);
    run(
        &target,
        &[
            "CREATE SCHEMA ext".into(),
            "CREATE EXTENSION btree_gist SCHEMA ext".into(),
            "CREATE SCHEMA hydro".into(),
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
    // What the schema holds, in both: relations, routines, types.
    let made = |conn: &Connection| {
        rows(
            conn,
            "select c.relkind::text || ' ' || c.relname::text from pg_class c \
             join pg_namespace n on n.oid = c.relnamespace where n.nspname = 'hydro' \
             union all select 'f ' || p.proname::text from pg_proc p \
             join pg_namespace n on n.oid = p.pronamespace where n.nspname = 'hydro' \
             union all select 't ' || t.typname::text from pg_type t \
             join pg_namespace n on n.oid = t.typnamespace where n.nspname = 'hydro' \
             order by 1",
            &[],
        )
        .into_iter()
        .map(|row| row[0].clone().unwrap_or_default())
        .collect::<Vec<_>>()
    };
    let (source, made_there) = (made(&conn), made(&target));
    drop(target);
    run(
        &admin,
        &[format!("DROP DATABASE IF EXISTS {TARGET} WITH (FORCE)")],
    );
    assert!(
        failed.is_empty(),
        "{} failed:\n{}",
        failed.len(),
        failed.join("\n")
    );
    assert_eq!(source, made_there);
}

/// A server script of a role, a user in it and the database it owns drops
/// them and makes them again, with the membership and the owner; the
/// server's own objects are not listed.
#[test]
#[ignore = "needs the test VM, see testenv/README.md"]
fn server_script_drops_and_makes_again() {
    use wds_catalog::scripts::{ScriptOptions, Scripted};
    use wds_catalog::server_script::{self, Settings};
    let admin = connect("postgres");
    let cleanup = [
        "DROP DATABASE IF EXISTS wds_server_db WITH (FORCE)".to_owned(),
        "DROP ROLE IF EXISTS wds_server_user".to_owned(),
        "DROP ROLE IF EXISTS wds_server_role".to_owned(),
    ];
    run(&admin, &cleanup);
    run(
        &admin,
        &[
            "CREATE ROLE wds_server_role".to_owned(),
            "CREATE USER wds_server_user PASSWORD 'x' CONNECTION LIMIT 3".to_owned(),
            "GRANT wds_server_role TO wds_server_user".to_owned(),
            "CREATE DATABASE wds_server_db OWNER wds_server_user".to_owned(),
            "GRANT CONNECT ON DATABASE wds_server_db TO wds_server_role".to_owned(),
        ],
    );
    let mut objects = Vec::new();
    for kind in server_script::kinds(DIALECT) {
        for row in rows(&admin, kind.list, &[]) {
            let name = row[1].clone().unwrap_or_default();
            assert!(
                !name.starts_with("pg_")
                    && !["postgres", "template0", "template1"].contains(&name.as_str()),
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
    assert_eq!(objects.len(), 3, "{objects:?}");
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
            rows(&admin, sql, &params)
        })
        .collect();
    let statements = plan.statements(DIALECT, &objects, &settings, &o, &read);
    run(&admin, &statements);
    let made = rows(
        &admin,
        "select pg_get_userbyid(d.datdba), u.rolconnlimit::text,
           (select string_agg(r.rolname, ',') from pg_auth_members m
            join pg_roles r on r.oid = m.roleid where m.member = u.oid)
         from pg_database d, pg_roles u
         where d.datname = 'wds_server_db' and u.rolname = 'wds_server_user'",
        &[],
    );
    assert_eq!(
        made,
        vec![vec![
            Some("wds_server_user".into()),
            Some("3".into()),
            Some("wds_server_role".into()),
        ]]
    );
    run(&admin, &cleanup);
}
