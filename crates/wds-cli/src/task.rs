//! `wds task`: run a task file (`.wds`) as the app's wizards save it: a
//! schema or data compare's script, or a SQL script on its connection.

use std::path::PathBuf;

use clap::Args;
use wds_service::task::{self, Task};

use crate::compare::{self, Out};
use crate::registered::{self, Format, load, settings};

#[derive(Args)]
pub struct TaskArgs {
    /// The task file, as the app's Save writes it
    file: PathBuf,
    #[command(flatten)]
    out: Out,
    /// Maximum rows to fetch per result set of a SQL task (0 = unlimited)
    #[arg(long, default_value_t = 100)]
    max_rows: usize,
    /// How a SQL task's result sets are written
    #[arg(long, value_enum, default_value_t = Format::Table)]
    format: Format,
}

pub fn run(args: TaskArgs) -> Result<(), String> {
    match task::read(&args.file)? {
        Task::SchemaCompare(task) => compare::schema_task(&task, args.out),
        Task::DataCompare(task) => compare::data_task(&task, args.out),
        Task::Sql(task) => sql(&task, args),
    }
}

/// A SQL task, run as `wds run` runs a script.
fn sql(task: &task::Sql, args: TaskArgs) -> Result<(), String> {
    let out = &args.out;
    if out.output.is_some() || out.list {
        return Err("--output and --list are a compare's: a SQL task runs its script.".into());
    }
    let script = task.script(&args.file)?;
    if script.trim().is_empty() {
        return Err("The task has no SQL to run.".into());
    }
    let registry = load(out.config_dir.clone())?;
    let reg = task.at.find(&registry)?;
    let database = Some(task.database.trim()).filter(|d| !d.is_empty());
    let opened = out.access.open(&registry, reg.id.as_str(), database)?;
    let separator = match out.separator.clone().or_else(|| task.separator.clone()) {
        Some(separator) => separator,
        None => settings(out.config_dir.as_deref())
            .separator_for(wds_service::connections::catalog_for(&opened.reg)),
    };
    registered::execute(
        opened,
        &[script],
        &separator,
        args.max_rows,
        task.run.into(),
        args.format,
    )
}
