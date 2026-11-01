//! `wds`: connect to a database through a JDBC driver and run SQL, and
//! manage the connections WDS has registered.

mod conn;
mod prompt;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use wds_jdbc::{ConnectOptions, JvmOptions, ResultTable, StatementResult, drivers, jvm};

#[derive(Parser)]
#[command(
    version,
    about = "Run SQL through a JDBC driver hosted in an embedded JVM, and manage WDS's connections",
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    /// JDBC URL, e.g. jdbc:postgresql://localhost:5432/postgres
    #[arg(long, required_unless_present = "list_drivers")]
    url: Option<String>,

    #[arg(short, long, env = "WDS_USER")]
    user: Option<String>,

    #[arg(short, long, env = "WDS_PASSWORD", hide_env_values = true)]
    password: Option<String>,

    /// Driver property, repeatable: -P ssl=true
    #[arg(short = 'P', long = "property", value_parser = parse_property)]
    properties: Vec<(String, String)>,

    /// Directory holding the driver jars [default: ./drivers next to the executable]
    #[arg(long, env = "WDS_DRIVERS_DIR")]
    drivers_dir: Option<PathBuf>,

    /// Driver class, if the URL does not match a built-in driver
    #[arg(long)]
    driver_class: Option<String>,

    /// Driver jar (repeatable), if the URL does not match a built-in driver
    #[arg(long = "jar")]
    jars: Vec<PathBuf>,

    /// Java installation to host the JVM [default: WDS_JAVA_HOME, ./jre, JAVA_HOME, java on PATH]
    #[arg(long)]
    java_home: Option<PathBuf>,

    /// Maximum rows to fetch per result set (0 = unlimited)
    #[arg(long, default_value_t = 100)]
    max_rows: usize,

    /// List the built-in drivers and exit
    #[arg(long)]
    list_drivers: bool,

    /// SQL to execute, one argument per batch
    sql: Vec<String>,
}

#[derive(Subcommand)]
enum Command {
    /// The connections WDS has registered: list, show, add, edit, del, test
    #[command(
        visible_alias = "connection",
        long_flag = "conn",
        long_flag_alias = "connection",
        after_help = CONN_EXAMPLES
    )]
    Conn(conn::Conn),
}

const CONN_EXAMPLES: &str = "Examples:
  wds conn list
  wds conn add --name \"VM PostgreSQL\" --type postgresql --host 192.168.122.60 \\
      --database postgres --user postgres --remember-password
  wds conn edit 3f2a --port 5433
  wds conn test 3f2a
  wds conn del 3f2a

A connection is found by its ID, or the first characters of it (at least 4).";

pub(crate) fn parse_property(s: &str) -> Result<(String, String), String> {
    s.split_once('=')
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .ok_or_else(|| format!("expected key=value, got `{s}`"))
}

fn main() -> ExitCode {
    #[cfg(unix)]
    // SAFETY: before any other thread or output.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args = Args::parse();
    if let Some(Command::Conn(conn)) = args.command {
        return match conn::run(conn) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::FAILURE
            }
        };
    }
    if args.list_drivers {
        for d in drivers::BUILTIN {
            println!("{:<13} {:<46} {}", d.id, d.class, d.example_url);
        }
        return ExitCode::SUCCESS;
    }
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {}", jdbc_error(err));
            ExitCode::FAILURE
        }
    }
}

/// The error, with its SQLState when it has one.
pub(crate) fn jdbc_error(err: wds_jdbc::Error) -> String {
    match &err {
        wds_jdbc::Error::Java {
            sql_state: Some(state),
            ..
        } => format!("{err}\nSQLState: {state}"),
        _ => err.to_string(),
    }
}

fn run(args: Args) -> wds_jdbc::Result<()> {
    let java_home = jvm::find_java_home(args.java_home.as_deref())?;
    jvm::start(&JvmOptions {
        java_home: Some(java_home.clone()),
        ..Default::default()
    })?;
    println!("JVM:     {}", java_home.display());

    let opts = ConnectOptions {
        url: args.url.unwrap_or_default(),
        user: args.user,
        password: args.password,
        properties: args.properties,
        driver_class: args.driver_class,
        jars: args.jars,
        drivers_dir: args
            .drivers_dir
            .unwrap_or_else(drivers::default_drivers_dir),
    };
    let conn = wds_jdbc::connect(&opts)?;
    let info = conn.server_info()?;
    println!("Server:  {} {}", info.product_name, info.product_version);
    println!("Driver:  {} {}", info.driver_name, info.driver_version);

    let max_rows = (args.max_rows > 0).then_some(args.max_rows);
    // Every result is shown; a statement that failed among them fails the
    // run, as the server ran on past it.
    let mut failed = None;
    for sql in &args.sql {
        println!("\n> {sql}");
        for result in conn.execute(sql, max_rows)? {
            match result {
                StatementResult::Rows(table) => print_table(&table),
                StatementResult::UpdateCount(n) => println!("{n} row(s) affected"),
                StatementResult::Message(text) => println!("{text}"),
                StatementResult::Error(err) => {
                    eprintln!("{err}");
                    failed.get_or_insert(err);
                }
            }
        }
    }
    match failed {
        Some(err) => Err(err.into()),
        None => Ok(()),
    }
}

fn print_table(table: &ResultTable) {
    const NULL: &str = "NULL";
    let cell = |v: &Option<String>| {
        v.as_deref()
            .unwrap_or(NULL)
            .replace(['\n', '\r', '\t'], " ")
    };
    let rows: Vec<Vec<String>> = table
        .rows
        .iter()
        .map(|r| r.iter().map(cell).collect())
        .collect();

    let mut widths: Vec<usize> = table
        .columns
        .iter()
        .map(|c| c.name.chars().count())
        .collect();
    for row in &rows {
        for (w, value) in widths.iter_mut().zip(row) {
            *w = (*w).max(value.chars().count());
        }
    }

    let line = |values: &mut dyn Iterator<Item = &str>| {
        let cells: Vec<String> = values
            .zip(&widths)
            .map(|(v, &w)| format!("{v:<w$}"))
            .collect();
        println!("| {} |", cells.join(" | "));
    };
    let separator: Vec<String> = widths.iter().map(|&w| "-".repeat(w)).collect();

    line(&mut table.columns.iter().map(|c| c.name.as_str()));
    println!("|-{}-|", separator.join("-|-"));
    for row in &rows {
        line(&mut row.iter().map(String::as_str));
    }
    let more = if table.truncated {
        " (truncated, raise --max-rows)"
    } else {
        ""
    };
    println!("{} row(s){more}", rows.len());
}
