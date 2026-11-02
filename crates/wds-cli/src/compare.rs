//! `wds compare schema` and `wds compare data`: the script that makes a
//! target database's objects, or its rows, like a source's, read and
//! written by the service the desktop app's compares run on.

use std::cell::{Cell, RefCell};
use std::fs;
use std::io::{self, IsTerminal};
use std::path::PathBuf;

use clap::{Args, Subcommand};
use futures::executor::block_on;
use futures::future;
use wds_catalog::data_compare::Statements;
use wds_catalog::schema_sync::{self, Difference, Fill, NotNull, Status};
use wds_catalog::{Dialect, Folder, Node};
use wds_servers::{Location, Registration};
use wds_service::Connections;
use wds_service::connections::catalog_for;
use wds_service::data_compare;
use wds_service::options::Options;
use wds_service::reader::On;
use wds_service::schema_compare::{self, Heading, Side, Snapshot};

use crate::registered::{Access, load, settings};

#[derive(Subcommand)]
pub enum Compare {
    /// The script that makes the target's objects like the source's
    #[command(after_help = SCHEMA_EXAMPLES)]
    Schema(SchemaArgs),
    /// The script that makes the target's rows like the source's
    #[command(after_help = DATA_EXAMPLES)]
    Data(DataArgs),
}

const SIDES: &str = "SOURCE and TARGET are ID[/DATABASE[/SCHEMA,…]]: a connection's ID, or its
first characters; the database, else the connection's; the schemas, else
every schema but the system's. The target names a schema only when the
source names one, to compare it with another of another name.";

const SCHEMA_EXAMPLES: &str = "Examples:
  wds compare schema 3f2a/waterdata/hydro 3f2a/waterdata2 -o upgrade.sql
  wds compare schema dev-1/app prod-7/app --list
  wds compare schema 3f2a/waterdata 3f2a/waterdata2 --kinds tables,views \\
      --fill hydro.stations.elevation_m=0

Tables are changed in place; other objects are dropped and made again, or
replaced. Everything runs in the order the objects need each other: what
in the target depends on an object that goes or changes is dropped first
and made again after it. Run the script with wds run on the target.";

const DATA_EXAMPLES: &str = "Examples:
  wds compare data 3f2a/waterdata/hydro 3f2a/waterdata2 -o rows.sql
  wds compare data dev-1/app prod-7/app --tables rivers,stations --no-delete
  wds compare data 3f2a/waterdata 3f2a/waterdata2 --list

Rows are matched by their table's primary key. Rows are added and changed
with referenced tables first, and removed with referencing tables first,
as the target's foreign keys need.";

#[derive(Args)]
struct Sides {
    #[arg(help = "The side the target is made like", long_help = SIDES)]
    source: String,
    /// The side the script changes, and runs on
    target: String,
    /// Write the script to this file [default: standard output]
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// List the differences instead of writing the script
    #[arg(long)]
    list: bool,
    /// A line holding only this ends each batch; "" ends statements with ; [default: the Settings']
    #[arg(long)]
    separator: Option<String>,
    /// Leave out the comments the script starts with
    #[arg(long)]
    no_header: bool,
    /// Settings folder the connections are in [default: ~/.waterdatastudio]
    #[arg(long, env = "WDS_CONFIG_DIR")]
    config_dir: Option<PathBuf>,
    #[command(flatten)]
    access: Access,
}

#[derive(Args)]
pub struct SchemaArgs {
    #[command(flatten)]
    sides: Sides,
    /// The kinds of objects compared, as the tree names them: tables,views,functions [default: all]
    #[arg(long, value_delimiter = ',')]
    kinds: Vec<String>,
    /// Keep the objects only the target has
    #[arg(long)]
    no_drop: bool,
    /// A column that becomes NOT NULL gets VALUE, an SQL value, where it has none: [SCHEMA.]TABLE.COLUMN=VALUE
    #[arg(long, value_name = "COLUMN=VALUE")]
    fill: Vec<String>,
    /// A column that would become NOT NULL stays nullable: [SCHEMA.]TABLE.COLUMN
    #[arg(long, value_name = "COLUMN")]
    allow_null: Vec<String>,
    /// Compare the grants
    #[arg(long)]
    grants: bool,
    /// Compare the owners
    #[arg(long)]
    owners: bool,
    /// Compare the storage: tablespaces and storage parameters
    #[arg(long)]
    storage: bool,
    /// Tables whose columns are in another order differ
    #[arg(long)]
    column_order: bool,
    /// Leave the comments on objects out of the compare
    #[arg(long)]
    ignore_comments: bool,
    /// Definitions that differ only in letter case are alike
    #[arg(long)]
    ignore_case: bool,
    /// Leave out the comment over each object's statements
    #[arg(long)]
    no_comments: bool,
}

#[derive(Args)]
pub struct DataArgs {
    #[command(flatten)]
    sides: Sides,
    /// Only these of the source's tables: TABLE or SCHEMA.TABLE, separated by commas
    #[arg(long, value_delimiter = ',')]
    tables: Vec<String>,
    /// Leave out the INSERTs of rows only the source has
    #[arg(long)]
    no_insert: bool,
    /// Leave out the UPDATEs of rows that differ
    #[arg(long)]
    no_update: bool,
    /// Leave out the DELETEs of rows only the target has
    #[arg(long)]
    no_delete: bool,
    /// Values that differ only in letter case are alike
    #[arg(long)]
    ignore_case: bool,
    /// Let the target's triggers run for the rows the script changes [default: off meanwhile, where the server can turn them off]
    #[arg(long)]
    fire_triggers: bool,
}

pub fn run(compare: Compare) -> Result<(), String> {
    match compare {
        Compare::Schema(args) => schema(args),
        Compare::Data(args) => data(args),
    }
}

/// `ID[/DATABASE[/SCHEMA,…]]`.
struct Spec {
    id: String,
    database: Option<String>,
    schemas: Vec<String>,
}

fn spec(text: &str) -> Spec {
    let mut parts = text.splitn(3, '/');
    let id = parts.next().unwrap_or_default().to_owned();
    let database = parts
        .next()
        .filter(|d| !d.trim().is_empty())
        .map(|d| d.trim().to_owned());
    let schemas = parts
        .next()
        .map(|list| {
            list.split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Spec {
        id,
        database,
        schemas,
    }
}

/// Both sides logged in and connected, their schemas known.
struct Opened {
    connections: RefCell<Connections>,
    dialect: Dialect,
    source: Side,
    target: Side,
    labels: (String, String),
    settings: Options,
}

impl Opened {
    fn readers(&self) -> (On<'_>, On<'_>) {
        let on = |side: &Side| On {
            connections: &self.connections,
            server: side.server.clone(),
        };
        (on(&self.source), on(&self.target))
    }

    fn map(&self) -> Vec<(String, String)> {
        schema_compare::schema_map(self.dialect, &self.source, &self.target)
    }

    fn separator(&self, sides: &Sides) -> String {
        sides
            .separator
            .clone()
            .unwrap_or_else(|| self.settings.separator(self.dialect))
    }

    /// The script, to the file or standard output.
    fn write(&self, sides: &Sides, text: &str) -> Result<(), String> {
        match &sides.output {
            Some(path) => {
                fs::write(path, text)
                    .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
                eprintln!("Wrote {}.", path.display());
                Ok(())
            }
            None => {
                print!("{text}");
                Ok(())
            }
        }
    }
}

fn open(sides: &Sides) -> Result<Opened, String> {
    let registry = load(sides.config_dir.clone())?;
    let (source, target) = (spec(&sides.source), spec(&sides.target));
    let source_reg = registry.find_id(&source.id)?.clone();
    let target_reg = registry.find_id(&target.id)?.clone();
    let Some(dialect) = catalog_for(&source_reg) else {
        return Err(format!("{} cannot be compared yet.", source_reg.name));
    };
    if catalog_for(&target_reg) != Some(dialect) {
        return Err("The source and the target must be servers of the same type.".into());
    }
    if !target.schemas.is_empty() && source.schemas.len() != 1 {
        return Err(
            "The target names a schema only when the source names one, to compare it with.".into(),
        );
    }
    if !dialect.has_schemas() && (!source.schemas.is_empty() || !target.schemas.is_empty()) {
        return Err(format!(
            "{} has no schemas: name the databases.",
            source_reg.server_type
        ));
    }
    let database = |spec: &Spec, reg: &Registration| {
        spec.database
            .clone()
            .unwrap_or_else(|| own_database(dialect, reg))
    };
    let (source_db, target_db) = (
        database(&source, &source_reg),
        database(&target, &target_reg),
    );
    let access = &sides.access;
    access.start()?;
    let mut connections = Connections::new(registry.servers());
    access.log_in(&mut connections, &source_reg, &source_db)?;
    if target_reg.id != source_reg.id {
        access.log_in(&mut connections, &target_reg, &target_db)?;
    } else if target_db != source_db {
        block_on(connections.open(&target_reg.id, &target_db))
            .map_err(|err| wds_service::error_text(&err.message))?;
    }
    let mut opened = Opened {
        connections: RefCell::new(connections),
        dialect,
        source: Side {
            server: source_reg.id.clone(),
            database: source_db.clone(),
            schemas: source.schemas,
        },
        target: Side {
            server: target_reg.id.clone(),
            database: target_db.clone(),
            schemas: target.schemas,
        },
        labels: (
            format!("{} › {source_db}", source_reg.name),
            format!("{} › {target_db}", target_reg.name),
        ),
        settings: settings(sides.config_dir.as_deref()),
    };
    if dialect.has_schemas() && opened.source.schemas.is_empty() {
        let (mut reader, _) = opened.readers();
        let schemas = block_on(schema_compare::schemas(&mut reader, dialect, &source_db))?;
        opened.source.schemas = schemas;
    }
    let (s, t) = (&opened.source, &opened.target);
    if s.server == t.server
        && s.database == t.database
        && opened.map().iter().all(|(from, to)| from == to)
    {
        return Err("The source and the target are the same.".into());
    }
    Ok(opened)
}

/// The connection's database; for a file, its own as the tree names it.
fn own_database(dialect: Dialect, reg: &Registration) -> String {
    match wds_servers::by_name(&reg.server_type).map(|ty| ty.location) {
        Some(Location::File) => dialect
            .catalog()
            .server_nodes()
            .into_iter()
            .find_map(|node| match node {
                Node::Database { db } => Some(db),
                _ => None,
            })
            .unwrap_or_else(|| reg.database.clone()),
        _ => reg.database.clone(),
    }
}

fn kinds(dialect: Dialect, names: &[String]) -> Result<Vec<Folder>, String> {
    let all = schema_compare::folders(dialect);
    if names.is_empty() {
        return Ok(all);
    }
    let plain = |text: &str| text.to_lowercase().replace(['-', '_', ' '], "");
    names
        .iter()
        .map(|name| {
            all.iter()
                .copied()
                .find(|f| plain(f.label()) == plain(name))
                .ok_or_else(|| {
                    let known: Vec<String> = all
                        .iter()
                        .map(|f| f.label().to_lowercase().replace(' ', "-"))
                        .collect();
                    format!(
                        "No kind \"{name}\" is compared here; the kinds are {}.",
                        known.join(", ")
                    )
                })
        })
        .collect()
}

fn schema(args: SchemaArgs) -> Result<(), String> {
    let sides = &args.sides;
    let opened = open(sides)?;
    let dialect = opened.dialect;
    let folders = kinds(dialect, &args.kinds)?;
    let compared = schema_sync::Options {
        ignore_case: args.ignore_case,
        grants: args.grants,
        comments: !args.ignore_comments,
        owners: args.owners,
        storage: args.storage,
        column_order: args.column_order,
        ..schema_sync::Options::default()
    };
    let options = opened.settings.script_options(dialect);
    let map = opened.map();
    let target_side = Side {
        schemas: map.iter().map(|(_, t)| t.clone()).collect(),
        ..opened.target.clone()
    };
    let (mut source_reader, mut target_reader) = opened.readers();
    // How far each side is, shown on a terminal.
    let read = Cell::new((0f32, 0f32));
    let interactive = io::stderr().is_terminal();
    let report = |source: Option<f32>, target: Option<f32>| {
        let (a, b) = read.get();
        let (a, b) = (source.unwrap_or(a), target.unwrap_or(b));
        read.set((a, b));
        if interactive {
            eprint!(
                "\r\x1b[KReading the source and the target… {:.0}%",
                (a + b) / 2.
            );
        }
    };
    let (source, target) = block_on(future::join(
        schema_compare::snapshot(
            &mut source_reader,
            &opened.source,
            dialect,
            &folders,
            &compared,
            &options,
            &mut |percent| report(Some(percent), None),
        ),
        schema_compare::snapshot(
            &mut target_reader,
            &target_side,
            dialect,
            &folders,
            &compared,
            &options,
            &mut |percent| report(None, Some(percent)),
        ),
    ));
    if interactive {
        eprint!("\r\x1b[K");
    }
    let source = source.map_err(|err| format!("The source: {err}"))?;
    let target = target.map_err(|err| format!("The target: {err}"))?;
    let mut differences =
        schema_sync::compare(dialect, &source.defined, &target.defined, &map, &compared);
    let defined = |d: &Difference| match (d.source, d.target) {
        (Some(s), _) => &source.defined[s],
        (None, Some(t)) => &target.defined[t],
        (None, None) => unreachable!("a difference has a side"),
    };
    differences.sort_by_key(|d| {
        (
            d.status,
            d.folder.label(),
            schema_sync::label(defined(d)).to_lowercase(),
        )
    });
    let chosen: Vec<Difference> = differences
        .iter()
        .filter(|d| d.status != Status::Identical)
        .filter(|d| !(args.no_drop && d.status == Status::OnlyInTarget))
        .cloned()
        .collect();
    let count = |status: Status| differences.iter().filter(|d| d.status == status).count();
    eprintln!(
        "{} different, {} only in the source, {} only in the target, {} alike.",
        count(Status::Different),
        count(Status::OnlyInSource),
        count(Status::OnlyInTarget),
        count(Status::Identical)
    );
    if sides.list {
        for d in differences.iter().filter(|d| d.status != Status::Identical) {
            println!(
                "{:<15} {:<20} {}",
                d.status.label(),
                d.folder.label(),
                schema_sync::label(defined(d))
            );
        }
        return Ok(());
    }
    let dependents = schema_sync::dependents(
        dialect,
        &chosen,
        &source.defined,
        &target.defined,
        &target.edges,
    );
    let fills = fills(dialect, &args, &chosen, &source, &target)?;
    let plan = schema_compare::plan(
        dialect,
        opened.settings.quote(dialect),
        &source,
        &target,
        &map,
        &compared,
        &chosen,
        &dependents,
        &fills,
    );
    for warning in &plan.warnings {
        eprintln!(
            "warning ({}): {}: {}",
            warning.level.label().to_lowercase(),
            warning.object,
            warning.text
        );
    }
    let heading = Heading {
        source: &opened.labels.0,
        target: &opened.labels.1,
        schemas: &map,
    };
    let text = schema_compare::script(
        dialect,
        &plan,
        &opened.separator(sides),
        (!sides.no_header).then_some(&heading),
        !args.no_comments,
    );
    opened.write(sides, &text)
}

/// What becomes of each column that becomes NOT NULL, as --fill and
/// --allow-null say; the others are left as they are, and told.
fn fills(
    dialect: Dialect,
    args: &SchemaArgs,
    chosen: &[Difference],
    source: &Snapshot,
    target: &Snapshot,
) -> Result<Vec<(NotNull, Fill)>, String> {
    let issues = schema_sync::not_null(dialect, chosen, &source.defined, &target.defined);
    let name = |issue: &NotNull| {
        let table = &target.defined[issue.table].object;
        (
            format!("{}.{}.{}", table.schema, table.name, issue.column),
            format!("{}.{}", table.name, issue.column),
        )
    };
    let names = |issue: &NotNull, given: &str| {
        let (long, short) = name(issue);
        given.eq_ignore_ascii_case(&long) || given.eq_ignore_ascii_case(&short)
    };
    let mut given: Vec<(String, Fill)> = Vec::new();
    for fill in &args.fill {
        let (column, value) = fill
            .split_once('=')
            .ok_or_else(|| format!("--fill takes COLUMN=VALUE, not \"{fill}\"."))?;
        given.push((
            column.trim().to_owned(),
            Fill::Value(value.trim().to_owned()),
        ));
    }
    given.extend(
        args.allow_null
            .iter()
            .map(|column| (column.trim().to_owned(), Fill::AllowNull)),
    );
    for (column, _) in &given {
        if !issues.iter().any(|issue| names(issue, column)) {
            return Err(format!(
                "No column {column} becomes NOT NULL; those that do are: {}.",
                match issues.is_empty() {
                    true => "none".to_owned(),
                    false => issues
                        .iter()
                        .map(|i| name(i).0)
                        .collect::<Vec<_>>()
                        .join(", "),
                }
            ));
        }
    }
    Ok(issues
        .into_iter()
        .map(|issue| {
            let fill = given
                .iter()
                .find(|(column, _)| names(&issue, column))
                .map(|(_, fill)| fill.clone())
                .unwrap_or_else(|| {
                    let (long, _) = name(&issue);
                    let what = match issue.added {
                        true => "is added NOT NULL without a default",
                        false => "becomes NOT NULL",
                    };
                    eprintln!(
                        "warning: {long} {what}: rows without a value make the script fail; \
                         --fill {long}=VALUE or --allow-null {long}."
                    );
                    Fill::Leave
                });
            (issue, fill)
        })
        .collect())
}

fn data(args: DataArgs) -> Result<(), String> {
    let sides = &args.sides;
    let opened = open(sides)?;
    let dialect = opened.dialect;
    let options = data_compare::Options {
        statements: Statements {
            insert: !args.no_insert,
            update: !args.no_update,
            delete: !args.no_delete,
        },
        ignore_case: args.ignore_case,
        tables: args.tables.clone(),
    };
    let (mut source_reader, mut target_reader) = opened.readers();
    let interactive = io::stderr().is_terminal();
    let mut progress = |table: &str, done: usize, total: usize| {
        if interactive {
            eprint!("\r\x1b[KComparing {table} ({}/{total})…", done + 1);
        }
    };
    let plan = block_on(data_compare::compare(
        &mut source_reader,
        &mut target_reader,
        dialect,
        opened.settings.quote(dialect),
        &opened.source,
        &opened.target,
        &options,
        &mut progress,
    ));
    if interactive {
        eprint!("\r\x1b[K");
    }
    let plan = plan?;
    for (table, why) in &plan.skipped {
        eprintln!("warning: not compared: {table}: {why}");
    }
    let switchable = wds_catalog::data_compare::triggers_off(dialect, "").is_some();
    if !switchable && !args.fire_triggers {
        let changing = plan
            .tables
            .iter()
            .filter(|t| t.triggers && (t.added > 0 || t.changed > 0 || t.removed > 0));
        for table in changing {
            eprintln!(
                "warning: {}'s triggers run for the rows the script changes: the server \
                 cannot turn them off within a transaction.",
                table.target
            );
        }
    }
    let width = plan
        .tables
        .iter()
        .map(|t| t.target.chars().count())
        .max()
        .unwrap_or(0);
    let lines: Vec<String> = plan
        .tables
        .iter()
        .map(|t| {
            format!(
                "{:<width$}  {} added, {} changed, {} removed",
                t.target, t.added, t.changed, t.removed
            )
        })
        .collect();
    if sides.list {
        for line in &lines {
            println!("{line}");
        }
        return Ok(());
    }
    for line in &lines {
        eprintln!("{line}");
    }
    let map = opened.map();
    let heading = Heading {
        source: &opened.labels.0,
        target: &opened.labels.1,
        schemas: &map,
    };
    let text = data_compare::script(
        dialect,
        &plan,
        &opened.separator(sides),
        (!sides.no_header).then_some(&heading),
        args.fire_triggers,
    );
    opened.write(sides, &text)
}
