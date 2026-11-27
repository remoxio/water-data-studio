//! `wds run`, `wds databases` and `wds browse`: work on a registered
//! connection through the service the desktop app runs on, logged in as
//! it would be.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

use clap::{Args, ValueEnum};
use futures::executor::block_on;
use wds_catalog::{Dialect, Node};
use wds_jdbc::{JvmOptions, ResultTable, ServerInfo, jvm};
use wds_servers::registry::{self, ServerRegistry};
use wds_servers::{Registration, ssh};
use wds_service::connections::catalog_for;
use wds_service::options::Options;
use wds_service::script::{self, Mode, Outcome, Ran, Script};
use wds_service::{Connections, Credentials, error_text, readable};

use crate::{jdbc_error, print_table, prompt};

/// How `wds` logs in and connects.
#[derive(Args)]
pub struct Access {
    /// Read the password from standard input's first line [default: the remembered one, WDS_PASSWORD, or asked]
    #[arg(long)]
    pub password_stdin: bool,
    /// Directory holding the driver jars, where they download on first use [default: ~/.waterdatastudio/drivers]
    #[arg(long, env = "WDS_DRIVERS_DIR")]
    pub drivers_dir: Option<PathBuf>,
    /// Java installation to host the JVM [default: WDS_JAVA_HOME, ./jre, JAVA_HOME, java on PATH]
    #[arg(long)]
    pub java_home: Option<PathBuf>,
}

/// A registered connection, found by its ID.
#[derive(Args)]
pub struct Target {
    /// The connection's ID, or its first characters
    id: String,
    /// Settings folder the connections are in [default: ~/.waterdatastudio]
    #[arg(long, env = "WDS_CONFIG_DIR")]
    config_dir: Option<PathBuf>,
    #[command(flatten)]
    access: Access,
}

#[derive(Args)]
pub struct RunArgs {
    #[command(flatten)]
    target: Target,
    /// SQL to run, each argument a batch of its own; with --file too, it runs first
    sql: Vec<String>,
    /// A script to run; - for standard input
    #[arg(short, long)]
    file: Option<PathBuf>,
    /// Database to run in [default: the connection's]
    #[arg(short, long)]
    database: Option<String>,
    /// A line holding only this ends a batch [default: the Settings', as the Query Analyzer has it]
    #[arg(long)]
    separator: Option<String>,
    /// Maximum rows to fetch per result set (0 = unlimited)
    #[arg(long, default_value_t = 100)]
    max_rows: usize,
    /// Run it all in one transaction: committed if every statement succeeds, else rolled back
    #[arg(long, conflicts_with = "check")]
    transaction: bool,
    /// Run it all in a transaction that is rolled back: what would fail, nothing kept
    #[arg(long)]
    check: bool,
    /// How result sets are written
    #[arg(long, value_enum, default_value_t = Format::Table)]
    format: Format,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Table,
    /// Comma-separated, with a header line; a blank line between result sets
    Csv,
    /// One JSON object per result set and line
    Json,
}

#[derive(Args)]
pub struct BrowseArgs {
    #[command(flatten)]
    target: Target,
    /// Where in the tree, one name per argument, as listed: Databases waterdata Schemas
    path: Vec<String>,
}

/// The registry in `config`, its unreadable files told on standard error.
pub fn load(config: Option<PathBuf>) -> Result<ServerRegistry, String> {
    let config = config.unwrap_or_else(registry::config_dir);
    let registry = ServerRegistry::load_from(&config).map_err(|e| {
        format!(
            "Could not read the connections in {}: {e}",
            config.display()
        )
    })?;
    for problem in registry.problems() {
        eprintln!("warning: skipped {problem}");
    }
    Ok(registry)
}

/// Logged in and connected.
pub struct Opened {
    pub connections: Connections,
    pub reg: Registration,
    pub database: String,
    pub info: ServerInfo,
    /// How long connecting took, in seconds.
    pub took: f64,
}

impl Access {
    /// Logs in to the connection `id` and connects to `database`, else to
    /// its own; on a terminal, asks what is missing.
    pub fn open(
        &self,
        registry: &ServerRegistry,
        id: &str,
        database: Option<&str>,
    ) -> Result<Opened, String> {
        let reg = registry.find_id(id)?.clone();
        self.start()?;
        let mut connections = Connections::new(registry.servers());
        let database = database.unwrap_or(&reg.database).to_owned();
        let (info, took) = self.log_in(&mut connections, &reg, &database)?;
        Ok(Opened {
            connections,
            reg,
            database,
            info,
            took,
        })
    }

    /// Starts the JVM, with the drivers where they were told to be.
    pub fn start(&self) -> Result<(), String> {
        if let Some(dir) = &self.drivers_dir {
            // SAFETY: before the JVM's and the sessions' threads start.
            unsafe { std::env::set_var("WDS_DRIVERS_DIR", dir) };
        }
        let java_home = jvm::find_java_home(self.java_home.as_deref()).map_err(jdbc_error)?;
        jvm::start(&JvmOptions {
            java_home: Some(java_home),
            ..Default::default()
        })
        .map(|_| ())
        .map_err(jdbc_error)
    }

    /// Logs in to `reg`'s server and connects to `database`: what it is,
    /// and how long connecting took, in seconds. With --password-stdin,
    /// each call reads a line.
    pub fn log_in(
        &self,
        connections: &mut Connections,
        reg: &Registration,
        database: &str,
    ) -> Result<(ServerInfo, f64), String> {
        let server = reg.id.clone();
        let label = format!("Password for {} on {}", reg.login, reg.name);
        let asked = match self.password_stdin {
            true => prompt::password(true, &label)?,
            false => match connections.credentials_for(&server) {
                Some(_) => None,
                None if reg.login.is_empty() => Some(String::new()),
                None => Some(prompt::password(false, &label)?.unwrap_or_default()),
            },
        };
        if let Some(password) = asked {
            let login = reg.login.clone();
            connections.log_in(&server, Credentials { login, password }, false);
        }
        let started = Instant::now();
        loop {
            let err = match block_on(connections.open(&server, database)) {
                Ok(info) => return Ok((info, started.elapsed().as_secs_f64())),
                Err(err) => err,
            };
            let asking = prompt::interactive();
            if let Some(key) = err.unknown_key.filter(|_| asking) {
                eprintln!(
                    "The SSH server {}:{} is not known; its key is {}.",
                    key.host,
                    key.port,
                    key.fingerprint()
                );
                if !prompt::yes("Trust it?", false)? {
                    return Err("Not connected: the SSH server is not trusted.".into());
                }
                ssh::trust(&key)?;
            } else if err.login_rejected && asking && !self.password_stdin {
                eprintln!("{}", readable(&err.message));
                let password = prompt::hidden(&label)?;
                let login = reg.login.clone();
                connections.log_in(&server, Credentials { login, password }, false);
            } else {
                return Err(error_text(&err.message));
            }
        }
    }
}

/// The settings in `config`, else in the settings folder; the defaults
/// when they cannot be read.
pub fn settings(config: Option<&Path>) -> Options {
    let (options, problem) =
        Options::load_from(&config.map_or_else(registry::config_dir, Path::to_owned));
    if let Some(problem) = problem {
        eprintln!("warning: {problem}");
    }
    options
}

impl Target {
    fn open(&self, database: Option<&str>) -> Result<Opened, String> {
        let registry = load(self.config_dir.clone())?;
        self.access.open(&registry, &self.id, database)
    }
}

pub fn run(args: RunArgs) -> Result<(), String> {
    let mut scripts = args.sql.clone();
    if let Some(file) = &args.file {
        let script = match file.to_str() {
            Some("-") if args.target.access.password_stdin => {
                return Err(
                    "The script and the password cannot both come from standard input.".into(),
                );
            }
            Some("-") => {
                let mut script = String::new();
                io::stdin()
                    .read_to_string(&mut script)
                    .map(|_| script)
                    .map_err(|e| format!("Could not read standard input: {e}"))
            }
            _ => fs::read_to_string(file)
                .map_err(|e| format!("Could not read {}: {e}", file.display())),
        }?;
        scripts.push(script);
    }
    if scripts.iter().all(|script| script.trim().is_empty()) {
        return Err("Give SQL to run, or a script with --file.".into());
    }
    let opened = args.target.open(args.database.as_deref())?;
    let mode = match (args.transaction, args.check) {
        (true, _) => Mode::Transaction,
        (_, true) => Mode::Check,
        _ => Mode::AutoCommit,
    };
    let separator = args.separator.unwrap_or_else(|| {
        settings(args.target.config_dir.as_deref()).separator_for(catalog_for(&opened.reg))
    });
    execute(
        opened,
        &scripts,
        &separator,
        args.max_rows,
        mode,
        args.format,
    )
}

/// Runs `scripts` where `opened` connected, batches ended by `separator`;
/// result sets as `format` writes them, at most `max_rows` (0 for all).
pub fn execute(
    opened: Opened,
    scripts: &[String],
    separator: &str,
    max_rows: usize,
    mode: Mode,
    format: Format,
) -> Result<(), String> {
    let Opened {
        mut connections,
        reg,
        database,
        ..
    } = opened;
    let dialect = catalog_for(&reg);
    let script = Script {
        units: scripts
            .iter()
            .flat_map(|text| script::units(text, separator, dialect))
            .collect(),
        max_rows: (max_rows > 0).then_some(max_rows),
        mode,
    };
    let mut sets = 0;
    let done = connections.run_script(&reg.id, &database, script, move |ran| {
        show(&ran, format, &mut sets)
    });
    block_on(done)?;
    match mode {
        Mode::AutoCommit => {}
        Mode::Transaction => eprintln!("Committed."),
        Mode::Check => eprintln!("Every statement ran; nothing was kept."),
    }
    Ok(())
}

/// What a statement gave: result sets on standard output, the rest on
/// standard error unless shown as a table.
fn show(ran: &Ran, format: Format, sets: &mut usize) {
    for outcome in &ran.outcomes {
        match outcome {
            Outcome::Rows(table) => {
                match format {
                    Format::Table if *sets > 0 => {
                        println!();
                        print_table(table);
                    }
                    Format::Table => print_table(table),
                    Format::Csv => print_csv(table, *sets > 0),
                    Format::Json => print_json(table),
                }
                if table.truncated && format != Format::Table {
                    eprintln!("{} row(s), truncated: raise --max-rows.", table.rows.len());
                }
                *sets += 1;
            }
            Outcome::Count(count) if format == Format::Table => {
                println!("{count} row(s) affected")
            }
            Outcome::Count(count) => eprintln!("{count} row(s) affected"),
            Outcome::Message(text) if format == Format::Table => println!("{text}"),
            Outcome::Message(text) => eprintln!("{text}"),
            Outcome::Error(message) => {
                let first = ran.sql.trim().lines().next().unwrap_or_default();
                eprintln!("error: {message}\n  in: {first}");
            }
        }
    }
}

fn print_csv(table: &ResultTable, after_another: bool) {
    let field = |value: &str| match value.contains([',', '"', '\n', '\r']) {
        true => format!("\"{}\"", value.replace('"', "\"\"")),
        false => value.to_owned(),
    };
    if after_another {
        println!();
    }
    let header: Vec<String> = table.columns.iter().map(|c| field(&c.name)).collect();
    println!("{}", header.join(","));
    for row in &table.rows {
        let cells: Vec<String> = row
            .iter()
            .map(|value| value.as_deref().map(field).unwrap_or_default())
            .collect();
        println!("{}", cells.join(","));
    }
}

fn print_json(table: &ResultTable) {
    let columns: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
    let set = serde_json::json!({
        "columns": columns,
        "rows": table.rows,
        "truncated": table.truncated,
    });
    println!("{set}");
}

pub fn databases(target: Target) -> Result<(), String> {
    let Opened {
        mut connections,
        reg,
        ..
    } = target.open(None)?;
    for database in block_on(connections.databases(&reg.id))? {
        println!("{database}");
    }
    Ok(())
}

pub fn browse(args: BrowseArgs) -> Result<(), String> {
    let Opened {
        mut connections,
        reg,
        ..
    } = args.target.open(None)?;
    let dialect = catalog_for(&reg)
        .ok_or_else(|| format!("Browsing {} servers is not available yet.", reg.server_type))?;
    let mut node = Node::Server;
    let mut at = Vec::new();
    for name in &args.path {
        let children = read(&mut connections, &reg, &node)?;
        let label = |child: &wds_catalog::Child| dialect.label(&child.node);
        let found = children
            .iter()
            .find(|child| label(child) == *name)
            .or_else(|| {
                let mut alike = children
                    .iter()
                    .filter(|child| label(child).eq_ignore_ascii_case(name));
                alike.next().filter(|_| alike.next().is_none())
            })
            .ok_or_else(|| {
                let place = match at.is_empty() {
                    true => format!("\"{}\"", reg.name),
                    false => at.join(" › "),
                };
                format!(
                    "{place} has no \"{name}\"; it lists:\n{}",
                    listed(dialect, &children)
                )
            })?;
        at.push(label(found));
        node = found.node.clone();
    }
    let children = read(&mut connections, &reg, &node)?;
    if !children.is_empty() {
        println!("{}", listed(dialect, &children));
    }
    Ok(())
}

fn read(
    connections: &mut Connections,
    reg: &Registration,
    node: &Node,
) -> Result<Vec<wds_catalog::Child>, String> {
    block_on(connections.children(&reg.id, node)).map_err(|err| error_text(&err.message))
}

/// One child a line, with its note, as the tree shows them.
fn listed(dialect: Dialect, children: &[wds_catalog::Child]) -> String {
    children
        .iter()
        .map(|child| match &child.note {
            Some(note) => format!("{} ({note})", dialect.label(&child.node)),
            None => dialect.label(&child.node),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
