//! Task files (`.wds`): a tool's settings, saved to open again in the app's
//! wizard or to run with `wds task`. A connection is named by its ID and its
//! name; its password stays with the connection.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use wds_catalog::data_compare::{Direction, Statements};
use wds_catalog::schema_sync;
use wds_servers::registry::ServerRegistry;
use wds_servers::{Registration, ServerId};

use crate::script::Mode;

pub const EXTENSION: &str = "wds";
/// The format's version, written as `"wds"`; a file of a newer one is not read.
pub const VERSION: u64 = 1;

// Read from a file once, so its size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Task {
    SchemaCompare(SchemaCompare),
    DataCompare(DataCompare),
    Sql(Sql),
}

impl Task {
    pub fn title(&self) -> &'static str {
        match self {
            Task::SchemaCompare(_) => "Schema Compare",
            Task::DataCompare(_) => "Data Compare",
            Task::Sql(_) => "SQL Script",
        }
    }
}

/// A registered connection.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub connection: ServerId,
    /// What finds it where the ID is not registered, as on another computer.
    #[serde(default)]
    pub name: String,
}

impl Connection {
    pub fn of(reg: &Registration) -> Self {
        Self {
            connection: reg.id.clone(),
            name: reg.name.clone(),
        }
    }

    /// The connection by its ID, else by its name.
    pub fn find<'a>(&self, registry: &'a ServerRegistry) -> Result<&'a Registration, String> {
        if let Some(reg) = registry.get(&self.connection) {
            return Ok(reg);
        }
        let named: Vec<&Registration> = registry
            .servers()
            .iter()
            .filter(|reg| !self.name.is_empty() && reg.name == self.name)
            .collect();
        match named[..] {
            [reg] => Ok(reg),
            [] => Err(format!(
                "No connection \"{}\" is registered here.",
                match self.name.is_empty() {
                    true => self.connection.as_str(),
                    false => &self.name,
                }
            )),
            _ => Err(format!(
                "Several connections are named \"{}\", and none has the ID {}.",
                self.name,
                self.connection.as_str()
            )),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SchemaSide {
    #[serde(flatten)]
    pub at: Connection,
    pub database: String,
    /// The source's schemas; the target's one schema a single source schema
    /// is compared with. None: every schema, or the source's names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schemas: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SchemaCompare {
    pub source: SchemaSide,
    pub target: SchemaSide,
    /// The kinds of objects, as [`crate::schema_compare::kind_name`] names
    /// them; none for every kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    #[serde(default)]
    pub compared: Compared,
    /// Every difference checked for the script when the results show.
    #[serde(default)]
    pub check_all: bool,
}

/// [`schema_sync::Options`], as the file has them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Compared {
    pub ignore_whitespace: bool,
    pub ignore_case: bool,
    pub comments: bool,
    pub grants: bool,
    pub owners: bool,
    pub storage: bool,
    pub column_order: bool,
}

impl Default for Compared {
    fn default() -> Self {
        (&schema_sync::Options::default()).into()
    }
}

impl From<&schema_sync::Options> for Compared {
    fn from(o: &schema_sync::Options) -> Self {
        Self {
            ignore_whitespace: o.ignore_whitespace,
            ignore_case: o.ignore_case,
            comments: o.comments,
            grants: o.grants,
            owners: o.owners,
            storage: o.storage,
            column_order: o.column_order,
        }
    }
}

impl From<&Compared> for schema_sync::Options {
    fn from(c: &Compared) -> Self {
        Self {
            ignore_whitespace: c.ignore_whitespace,
            ignore_case: c.ignore_case,
            comments: c.comments,
            grants: c.grants,
            owners: c.owners,
            storage: c.storage,
            column_order: c.column_order,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DataSide {
    #[serde(flatten)]
    pub at: Connection,
    pub database: String,
    /// The table's schema; MySQL's is the database.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// When set, this query's rows instead of the table's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// The columns that match the rows, separated by commas.
    #[serde(default)]
    pub key: String,
    /// Separated by commas; `*` or nothing for all of them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub columns: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sort: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataCompare {
    pub source: DataSide,
    pub target: DataSide,
    #[serde(default)]
    pub only_different: bool,
    #[serde(default)]
    pub ignore_case: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<usize>,
    /// Which side the script changes; none for no script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Make>,
    #[serde(default)]
    pub statements: Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Make {
    TargetLikeSource,
    SourceLikeTarget,
}

impl From<Direction> for Make {
    fn from(d: Direction) -> Self {
        match d {
            Direction::TargetLikeSource => Make::TargetLikeSource,
            Direction::SourceLikeTarget => Make::SourceLikeTarget,
        }
    }
}

impl From<Make> for Direction {
    fn from(m: Make) -> Self {
        match m {
            Make::TargetLikeSource => Direction::TargetLikeSource,
            Make::SourceLikeTarget => Direction::SourceLikeTarget,
        }
    }
}

/// [`Statements`], as the file has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Changes {
    pub insert: bool,
    pub update: bool,
    pub delete: bool,
}

impl Default for Changes {
    fn default() -> Self {
        Self {
            insert: true,
            update: true,
            delete: true,
        }
    }
}

impl From<Statements> for Changes {
    fn from(s: Statements) -> Self {
        Self {
            insert: s.insert,
            update: s.update,
            delete: s.delete,
        }
    }
}

impl From<Changes> for Statements {
    fn from(c: Changes) -> Self {
        Self {
            insert: c.insert,
            update: c.update,
            delete: c.delete,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sql {
    #[serde(flatten)]
    pub at: Connection,
    /// None: the connection's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub database: String,
    /// A script file, relative to the task file's folder; else `sql`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql: Option<String>,
    #[serde(default)]
    pub run: Run,
    /// A line holding only this ends a batch; none: the Settings'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separator: Option<String>,
}

impl Sql {
    /// The script file, found from the task file at `task`.
    pub fn file_at(&self, task: &Path) -> Option<PathBuf> {
        let file = self.file.as_ref()?;
        Some(match task.parent() {
            Some(folder) if file.is_relative() => folder.join(file),
            _ => file.clone(),
        })
    }

    /// The SQL, read from the file when it names one.
    pub fn script(&self, task: &Path) -> Result<String, String> {
        match self.file_at(task) {
            Some(file) => fs::read_to_string(&file)
                .map_err(|e| format!("Could not read {}: {e}", file.display())),
            None => Ok(self.sql.clone().unwrap_or_default()),
        }
    }
}

/// `file` as the task file at `task` names it: relative when it is in the
/// task's folder or below.
pub fn relative(file: &Path, task: &Path) -> PathBuf {
    task.parent()
        .and_then(|folder| file.strip_prefix(folder).ok())
        .filter(|rest| !rest.as_os_str().is_empty())
        .map_or_else(|| file.to_owned(), Path::to_owned)
}

/// How a SQL task's statements commit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Run {
    /// Each statement commits as it ends.
    #[default]
    Each,
    /// All in one transaction: committed if every statement succeeds.
    Transaction,
    /// All in a transaction that is rolled back: what would fail.
    Check,
}

impl From<Run> for Mode {
    fn from(r: Run) -> Self {
        match r {
            Run::Each => Mode::AutoCommit,
            Run::Transaction => Mode::Transaction,
            Run::Check => Mode::Check,
        }
    }
}

pub fn read(path: &Path) -> Result<Task, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn parse(text: &str) -> Result<Task, String> {
    let mut value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let Some(object) = value.as_object_mut() else {
        return Err("This is not a Water Data Studio task.".into());
    };
    match object.remove("wds").and_then(|v| v.as_u64()) {
        None => return Err("This is not a Water Data Studio task.".into()),
        Some(version) if version > VERSION => {
            return Err("A newer Water Data Studio made this task: update to open it.".into());
        }
        Some(_) => {}
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

pub fn write(path: &Path, task: &Task) -> Result<(), String> {
    fs::write(path, text(task)).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

pub fn text(task: &Task) -> String {
    #[derive(Serialize)]
    struct File<'a> {
        wds: u64,
        #[serde(flatten)]
        task: &'a Task,
    }
    let file = File { wds: VERSION, task };
    let mut text = serde_json::to_string_pretty(&file).expect("a task is plain data");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: &str, name: &str) -> Connection {
        Connection {
            connection: serde_json::from_value(Value::String(id.into())).unwrap(),
            name: name.into(),
        }
    }

    #[test]
    fn tasks_come_back_as_written() {
        let tasks = [
            Task::SchemaCompare(SchemaCompare {
                source: SchemaSide {
                    at: at("3f2a", "VM PostgreSQL"),
                    database: "waterdata".into(),
                    schemas: vec!["hydro".into()],
                },
                target: SchemaSide {
                    at: at("3f2a", "VM PostgreSQL"),
                    database: "waterdata2".into(),
                    schemas: vec![],
                },
                objects: vec!["tables".into(), "views".into()],
                compared: Compared {
                    grants: true,
                    ..Compared::default()
                },
                check_all: true,
            }),
            Task::DataCompare(DataCompare {
                source: DataSide {
                    at: at("3f2a", "VM PostgreSQL"),
                    database: "waterdata".into(),
                    schema: Some("hydro".into()),
                    table: Some("stations".into()),
                    key: "id".into(),
                    ..DataSide::default()
                },
                target: DataSide {
                    at: at("9c1b", "VM MySQL"),
                    database: "waterdata".into(),
                    query: Some("select * from stations".into()),
                    key: "id".into(),
                    ..DataSide::default()
                },
                only_different: true,
                ignore_case: false,
                max_rows: Some(1000),
                script: Some(Make::TargetLikeSource),
                statements: Changes {
                    delete: false,
                    ..Changes::default()
                },
            }),
            Task::Sql(Sql {
                at: at("3f2a", "VM PostgreSQL"),
                database: "waterdata".into(),
                file: Some("nightly.sql".into()),
                sql: None,
                run: Run::Check,
                separator: Some("GO".into()),
            }),
        ];
        for task in tasks {
            let text = text(&task);
            assert!(text.starts_with("{\n  \"wds\": 1,\n  \"kind\": "), "{text}");
            assert_eq!(parse(&text), Ok(task));
        }
    }

    #[test]
    fn left_out_fields_take_their_defaults() {
        let text = r#"{"wds": 1, "kind": "schema-compare",
            "source": {"connection": "3f2a", "database": "a"},
            "target": {"connection": "3f2a", "database": "b"}}"#;
        let Ok(Task::SchemaCompare(task)) = parse(text) else {
            panic!("not read");
        };
        assert_eq!(task.compared, Compared::default());
        assert!(task.compared.ignore_whitespace && task.compared.comments);
        assert!(task.objects.is_empty() && !task.check_all);
    }

    #[test]
    fn other_files_and_newer_tasks_are_refused() {
        assert!(
            parse(r#"{"kind": "sql"}"#)
                .unwrap_err()
                .contains("not a Water")
        );
        assert!(parse("[1]").unwrap_err().contains("not a Water"));
        assert!(
            parse(r#"{"wds": 2, "kind": "sql"}"#)
                .unwrap_err()
                .contains("newer")
        );
        let unknown = parse(r#"{"wds": 1, "kind": "backup"}"#).unwrap_err();
        assert!(unknown.contains("backup"), "{unknown}");
    }

    #[test]
    fn script_files_are_found_from_the_task() {
        let sql = Sql {
            file: Some("scripts/a.sql".into()),
            ..Sql::default()
        };
        let task = Path::new("/work/tasks/nightly.wds");
        assert_eq!(
            sql.file_at(task),
            Some(PathBuf::from("/work/tasks/scripts/a.sql"))
        );
        assert_eq!(
            relative(Path::new("/work/tasks/scripts/a.sql"), task),
            PathBuf::from("scripts/a.sql")
        );
        assert_eq!(
            relative(Path::new("/elsewhere/a.sql"), task),
            PathBuf::from("/elsewhere/a.sql")
        );
    }
}
