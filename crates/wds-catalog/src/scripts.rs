//! Script Object, the same for every dialect: the dialect's [`Scripts`]
//! says what to read about an object, then writes the statements.

use std::collections::BTreeMap;

use crate::table::Privilege;
use crate::{Folder, Quote, Row};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verb {
    SelectAll,
    Select,
    Insert,
    Update,
    Delete,
    Create,
    CreateFull,
    CreateOrReplace,
    Alter,
    Drop,
    Grant,
    Revoke,
    /// Runs a procedure or function, its arguments to be filled in.
    Execute,
    /// Runs it with its arguments bound apart from the call.
    ExecuteBind,
}

impl Verb {
    pub fn label(self) -> &'static str {
        match self {
            Verb::SelectAll => "SELECT (*)",
            Verb::Select => "SELECT",
            Verb::Insert => "INSERT",
            Verb::Update => "UPDATE",
            Verb::Delete => "DELETE",
            Verb::Create => "CREATE",
            Verb::CreateFull => "CREATE (Full)",
            Verb::CreateOrReplace => "CREATE OR REPLACE",
            Verb::Alter => "ALTER",
            Verb::Drop => "DROP",
            Verb::Grant => "GRANT",
            Verb::Revoke => "REVOKE",
            Verb::Execute => "EXECUTE",
            Verb::ExecuteBind => "EXECUTE BIND",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScriptOptions {
    pub quote: Quote,
    /// Names with their schema.
    pub qualify: bool,
    /// Spaces per indentation level.
    pub indent: usize,
    /// CREATE starts with DROP.
    pub drop_first: bool,
    /// DROP … IF EXISTS.
    pub conditional_drop: bool,
    /// CREATE ends with the GRANTs; CREATE (Full) always does.
    pub grants: bool,
    /// SELECT lists one column per line.
    pub format_select: bool,
}

/// A schema (`folder` is `None`), or an object of a folder; `table` is the
/// table of an index or constraint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scripted {
    pub folder: Option<Folder>,
    pub schema: String,
    pub name: String,
    pub table: String,
}

/// Queries with their parameters.
pub type Reads = Vec<(&'static str, Vec<String>)>;

/// What an object's menu runs on it beyond scripting it: Start Job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub label: &'static str,
    /// Its rows are shown in a query window; else it is run and the folder
    /// read again.
    pub shows: bool,
    /// Asked first, as a DROP is.
    pub confirm: bool,
}

impl Command {
    pub const fn run(label: &'static str) -> Self {
        Self {
            label,
            shows: false,
            confirm: false,
        }
    }

    pub const fn show(label: &'static str) -> Self {
        Self {
            label,
            shows: true,
            confirm: false,
        }
    }

    pub const fn confirmed(label: &'static str) -> Self {
        Self {
            label,
            shows: false,
            confirm: true,
        }
    }
}

pub trait Scripts: Sync {
    /// The verbs of the Script Object menus, in groups.
    fn menu(&self, folder: Option<Folder>) -> &'static [&'static [Verb]];
    /// The verbs of [`Self::menu`] that are scripted; the others are not
    /// available yet.
    fn scripted(&self, folder: Option<Folder>) -> &'static [Verb];
    fn reads(&self, object: &Scripted, verb: Verb, o: &ScriptOptions) -> Reads;
    /// From the rows of [`Self::reads`], in order. `Err` says why there is
    /// no script, such as the object being gone. No statements: nothing to
    /// script, such as no privileges granted.
    fn script(
        &self,
        object: &Scripted,
        verb: Verb,
        rows: &[Vec<Row>],
        o: &ScriptOptions,
    ) -> Result<Vec<String>, String>;
    /// What the menu of an object of `folder` runs on it.
    fn commands(&self, _folder: Folder) -> &'static [Command] {
        &[]
    }
    /// The statement that `command` of [`Self::commands`] runs on `object`.
    fn command(&self, _object: &Scripted, _command: &Command, _quote: crate::Quote) -> String {
        String::new()
    }
    /// What the Schema Script Generator orders objects by: rows of (schema,
    /// name, referenced schema, referenced name, `part` when the object
    /// comes with the other) in `database`, of `schema` or, `None`, of
    /// every schema.
    fn dependency_reads(&self, _database: &str, _schema: Option<&str>) -> Reads {
        Vec::new()
    }
    /// Objects the server made, not compared: PostgreSQL's extension
    /// members, SQL Server's dropped ledger tables. Rows of (schema, name),
    /// no parameters.
    fn member_objects(&self) -> Option<&'static str> {
        None
    }
    /// Views, routines and triggers keep the text of the batch that made
    /// them, comments before the CREATE too.
    fn keeps_batch_text(&self) -> bool {
        false
    }
    /// What a generated script starts with.
    fn generator_preamble(&self) -> &'static [&'static str] {
        &[]
    }
    /// Folders whose objects the generator makes first, with the types.
    fn generator_first(&self) -> &'static [Folder] {
        &[]
    }
    /// The Server Script Generator's kinds of the server's own objects, in
    /// the order they are made; none where the server has none.
    fn server_kinds(&self) -> &'static [crate::server_script::ServerKind] {
        &[]
    }
}

/// One grantee's privilege on one column.
#[derive(Clone)]
pub struct ColumnPrivilege {
    pub column: String,
    pub grantee: String,
    pub privilege: Privilege,
    pub grantable: bool,
}

impl ColumnPrivilege {
    /// From a row of (column, grantee, privilege, grantable "1"/"0");
    /// `None` for a privilege the model does not have.
    pub fn from_row(row: &Row) -> Option<Self> {
        let text = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
        Some(Self {
            column: text(0),
            grantee: text(1),
            privilege: Privilege::parse(&text(2))?,
            grantable: text(3) == "1",
        })
    }
}

/// The privileges by column and grantee, in their order.
pub fn by_column(privileges: &[ColumnPrivilege]) -> Vec<(&str, &str, BTreeMap<Privilege, bool>)> {
    let mut groups: Vec<(&str, &str, BTreeMap<Privilege, bool>)> = Vec::new();
    for p in privileges {
        match groups.last_mut() {
            Some((column, grantee, map)) if *column == p.column && *grantee == p.grantee => {
                map.insert(p.privilege, p.grantable);
            }
            _ => groups.push((&p.column, &p.grantee, [(p.privilege, p.grantable)].into())),
        }
    }
    groups
}

/// `definition` with its leading CREATE keyword replaced, skipping
/// comments before it.
pub fn replace_create(definition: &str, with: &str) -> String {
    let mut rest = definition;
    let mut skipped = 0;
    loop {
        let trimmed = rest.trim_start();
        skipped += rest.len() - trimmed.len();
        rest = trimmed;
        if let Some(line) = rest.strip_prefix("--") {
            let end = line.find('\n').map_or(line.len(), |at| at + 1);
            skipped += 2 + end;
            rest = &line[end..];
        } else if let Some(block) = rest.strip_prefix("/*") {
            let end = block.find("*/").map_or(block.len(), |at| at + 2);
            skipped += 2 + end;
            rest = &block[end..];
        } else {
            break;
        }
    }
    if rest.len() >= 6 && rest[..6].eq_ignore_ascii_case("create") {
        format!("{}{with}{}", &definition[..skipped], &rest[6..])
    } else {
        definition.to_owned()
    }
}
