//! A table's definition, as the Create Table and Alter Table forms edit it.

use std::collections::BTreeMap;

use crate::Row;
use crate::tree::text;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableDef {
    pub schema: String,
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub constraints: Vec<ConstraintDef>,
    pub owner: String,
    /// Empty: the database's default tablespace.
    pub tablespace: String,
    /// As in `WITH (...)`, e.g. "fillfactor=70, autovacuum_enabled=false".
    pub storage_parameters: String,
    pub temporary: bool,
    pub comment: String,
    pub grants: Vec<Grant>,
    /// Kept as the server writes them: elements besides columns and
    /// constraints (SQL Server's `PERIOD FOR SYSTEM_TIME (…)`), and what
    /// follows the element list (`AS NODE`).
    pub elements: Vec<String>,
    pub suffix: String,
    /// SQL Server's filegroup of large values (TEXTIMAGE_ON); empty for none.
    pub lob_tablespace: String,
    /// What makes again what making the table again drops: SQLite's
    /// indexes and triggers of the table.
    pub dependents: Vec<String>,
    /// The dialect's own settings, by [`crate::forms::ObjectOption::key`];
    /// a missing one is the server's default.
    pub options: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnDef {
    /// The column's name in the loaded table; `None` for a new column.
    pub original: Option<String>,
    pub name: String,
    /// Without modifiers: "character varying", "numeric", "alert_level";
    /// "smallserial", "serial" or "bigserial" for an integer column that
    /// takes its default from a sequence it owns.
    pub data_type: String,
    /// The sequence of a loaded serial column, schema-qualified.
    pub sequence: String,
    /// The schema of a loaded column's type, unless `pg_catalog`; types of
    /// the table's own schema have none in `data_type`.
    pub type_schema: String,
    /// Character types' length.
    pub length: String,
    /// Numeric precision, or the fractional seconds of time types.
    pub precision: String,
    pub scale: String,
    /// "" for a plain column, "1" for `type[]`, "2" for `type[][]`.
    pub array_dimensions: String,
    pub nullable: bool,
    /// The name of the column's NOT NULL constraint (PostgreSQL 18+); empty
    /// lets the server name it.
    pub not_null_name: String,
    /// An SQL expression; empty for none. Identity, computed and generated
    /// columns have their clause here instead.
    pub default: String,
    /// The name of the column's default constraint (SQL Server); empty lets
    /// the server name it.
    pub default_name: String,
    /// What follows the default, as the server writes it: MySQL's
    /// `ON UPDATE …`, `INVISIBLE`, `SRID …`.
    pub options: String,
    pub comment: String,
    /// The column's collation where it is not the database's (SQL Server);
    /// empty for the database's.
    pub collation: String,
    /// SQL Server's IDENTITY; `None` for an ordinary column.
    pub identity: Option<Identity>,
    /// SQL Server's ROWGUIDCOL.
    pub row_guid: bool,
    /// The rule bound to the column itself (SQL Server), `schema.rule`;
    /// empty for none or for its type's.
    pub rule: String,
    /// The default bound to the column itself (SQL Server's CREATE DEFAULT),
    /// `schema.default`; empty as `rule`.
    pub bound_default: String,
    /// (name, value) of the column's extended properties but its
    /// description, which is `comment` (SQL Server).
    pub extended_properties: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Identity {
    pub seed: String,
    pub increment: String,
    pub not_for_replication: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConstraintDef {
    /// The constraint's name in the loaded table; `None` for a new one.
    pub original: Option<String>,
    pub name: String,
    pub kind: ConstraintKind,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    /// A check constraint's condition, without CHECK and parentheses.
    pub check: String,
    /// The index tablespace of a primary key or unique constraint.
    pub tablespace: String,
    pub comment: String,
    /// The server's definition of a loaded constraint (pg_get_constraintdef);
    /// kept for kinds the form cannot edit, such as exclusion constraints.
    /// SQL Server: options after the column list, `WITH (BUCKET_COUNT = 64)`.
    pub definition: String,
    /// SQL keywords, such as "SET NULL"; empty for NO ACTION.
    pub on_delete: String,
    pub on_update: String,
    /// Empty for SIMPLE.
    pub match_type: String,
    pub deferrable: bool,
    pub initially_deferred: bool,
    /// The index of a primary key or unique constraint: "CLUSTERED" or
    /// "NONCLUSTERED" (SQL Server); empty for the server's choice.
    pub index_type: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConstraintKind {
    #[default]
    PrimaryKey,
    Unique,
    ForeignKey,
    Check,
    Exclusion,
    /// An edge table's allowed connections (SQL Server).
    Connection,
}

impl ConstraintKind {
    /// The kinds a new constraint can be.
    pub const EDITABLE: [ConstraintKind; 4] = [
        ConstraintKind::PrimaryKey,
        ConstraintKind::Unique,
        ConstraintKind::ForeignKey,
        ConstraintKind::Check,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ConstraintKind::PrimaryKey => "Primary Key",
            ConstraintKind::Unique => "Unique",
            ConstraintKind::ForeignKey => "Foreign Key",
            ConstraintKind::Check => "Check",
            ConstraintKind::Exclusion => "Exclusion",
            ConstraintKind::Connection => "Connection",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Privilege {
    Select,
    Insert,
    Update,
    Delete,
    Truncate,
    References,
    Trigger,
    Alter,
    Control,
    TakeOwnership,
    ViewDefinition,
    ViewChangeTracking,
    Execute,
    Index,
    Create,
    Drop,
    CreateView,
    ShowView,
    DeleteHistory,
    AlterRoutine,
    CreateRoutine,
    CreateTemporaryTables,
    LockTables,
    Event,
    Reload,
    Shutdown,
    Process,
    File,
    CreateUser,
    ShowDatabases,
    ReplicationClient,
    ReplicationSlave,
    Super,
    CreateTablespace,
    CreateRole,
    DropRole,
    ShowCreateRoutine,
    Usage,
    Connect,
    Temporary,
}

impl Privilege {
    pub const ALL: [Privilege; 7] = [
        Privilege::Select,
        Privilege::Insert,
        Privilege::Update,
        Privilege::Delete,
        Privilege::References,
        Privilege::Trigger,
        Privilege::Truncate,
    ];

    /// The privileges the view forms show; TRUNCATE does not apply to views.
    pub const VIEW: [Privilege; 6] = [
        Privilege::Select,
        Privilege::Insert,
        Privilege::Update,
        Privilege::Delete,
        Privilege::References,
        Privilege::Trigger,
    ];

    /// The privileges that can be granted on columns.
    pub const COLUMN: [Privilege; 4] = [
        Privilege::Select,
        Privilege::Insert,
        Privilege::Update,
        Privilege::References,
    ];

    /// As in GRANT.
    pub fn keyword(self) -> &'static str {
        match self {
            Privilege::Select => "SELECT",
            Privilege::Insert => "INSERT",
            Privilege::Update => "UPDATE",
            Privilege::Delete => "DELETE",
            Privilege::Truncate => "TRUNCATE",
            Privilege::References => "REFERENCES",
            Privilege::Trigger => "TRIGGER",
            Privilege::Alter => "ALTER",
            Privilege::Control => "CONTROL",
            Privilege::TakeOwnership => "TAKE OWNERSHIP",
            Privilege::ViewDefinition => "VIEW DEFINITION",
            Privilege::ViewChangeTracking => "VIEW CHANGE TRACKING",
            Privilege::Execute => "EXECUTE",
            Privilege::Index => "INDEX",
            Privilege::Create => "CREATE",
            Privilege::Drop => "DROP",
            Privilege::CreateView => "CREATE VIEW",
            Privilege::ShowView => "SHOW VIEW",
            Privilege::DeleteHistory => "DELETE HISTORY",
            Privilege::AlterRoutine => "ALTER ROUTINE",
            Privilege::CreateRoutine => "CREATE ROUTINE",
            Privilege::CreateTemporaryTables => "CREATE TEMPORARY TABLES",
            Privilege::LockTables => "LOCK TABLES",
            Privilege::Event => "EVENT",
            Privilege::Reload => "RELOAD",
            Privilege::Shutdown => "SHUTDOWN",
            Privilege::Process => "PROCESS",
            Privilege::File => "FILE",
            Privilege::CreateUser => "CREATE USER",
            Privilege::ShowDatabases => "SHOW DATABASES",
            Privilege::ReplicationClient => "REPLICATION CLIENT",
            Privilege::ReplicationSlave => "REPLICATION SLAVE",
            Privilege::Super => "SUPER",
            Privilege::CreateTablespace => "CREATE TABLESPACE",
            Privilege::CreateRole => "CREATE ROLE",
            Privilege::DropRole => "DROP ROLE",
            Privilege::ShowCreateRoutine => "SHOW CREATE ROUTINE",
            Privilege::Usage => "USAGE",
            Privilege::Connect => "CONNECT",
            Privilege::Temporary => "TEMPORARY",
        }
    }

    /// From its keyword, as servers list it.
    pub fn parse(keyword: &str) -> Option<Privilege> {
        Privilege::EVERY
            .into_iter()
            .find(|p| p.keyword().eq_ignore_ascii_case(keyword))
    }

    const EVERY: [Privilege; 40] = [
        Privilege::Select,
        Privilege::Insert,
        Privilege::Update,
        Privilege::Delete,
        Privilege::Truncate,
        Privilege::References,
        Privilege::Trigger,
        Privilege::Alter,
        Privilege::Control,
        Privilege::TakeOwnership,
        Privilege::ViewDefinition,
        Privilege::ViewChangeTracking,
        Privilege::Execute,
        Privilege::Index,
        Privilege::Create,
        Privilege::Drop,
        Privilege::CreateView,
        Privilege::ShowView,
        Privilege::DeleteHistory,
        Privilege::AlterRoutine,
        Privilege::CreateRoutine,
        Privilege::CreateTemporaryTables,
        Privilege::LockTables,
        Privilege::Event,
        Privilege::Reload,
        Privilege::Shutdown,
        Privilege::Process,
        Privilege::File,
        Privilege::CreateUser,
        Privilege::ShowDatabases,
        Privilege::ReplicationClient,
        Privilege::ReplicationSlave,
        Privilege::Super,
        Privilege::CreateTablespace,
        Privilege::CreateRole,
        Privilege::DropRole,
        Privilege::ShowCreateRoutine,
        Privilege::Usage,
        Privilege::Connect,
        Privilege::Temporary,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Privilege::Select => "Select",
            Privilege::Insert => "Insert",
            Privilege::Update => "Update",
            Privilege::Delete => "Delete",
            Privilege::Truncate => "Truncate",
            Privilege::References => "References",
            Privilege::Trigger => "Trigger",
            Privilege::Alter => "Alter",
            Privilege::Control => "Control",
            Privilege::TakeOwnership => "Take Ownership",
            Privilege::ViewDefinition => "View Definition",
            Privilege::ViewChangeTracking => "View Change Tracking",
            Privilege::Execute => "Execute",
            Privilege::Index => "Index",
            Privilege::Create => "Create",
            Privilege::Drop => "Drop",
            Privilege::CreateView => "Create View",
            Privilege::ShowView => "Show View",
            Privilege::DeleteHistory => "Delete History",
            Privilege::AlterRoutine => "Alter Routine",
            Privilege::CreateRoutine => "Create Routine",
            Privilege::CreateTemporaryTables => "Create Temporary Tables",
            Privilege::LockTables => "Lock Tables",
            Privilege::Event => "Event",
            Privilege::Reload => "Reload",
            Privilege::Shutdown => "Shutdown",
            Privilege::Process => "Process",
            Privilege::File => "File",
            Privilege::CreateUser => "Create User",
            Privilege::ShowDatabases => "Show Databases",
            Privilege::ReplicationClient => "Replication Client",
            Privilege::ReplicationSlave => "Replication Slave",
            Privilege::Super => "Super",
            Privilege::CreateTablespace => "Create Tablespace",
            Privilege::CreateRole => "Create Role",
            Privilege::DropRole => "Drop Role",
            Privilege::ShowCreateRoutine => "Show Create Routine",
            Privilege::Usage => "Usage",
            Privilege::Connect => "Connect",
            Privilege::Temporary => "Temporary",
        }
    }
}

/// Rows of (name, privilege keyword, grantable "1"/"0") as privileges by
/// name, in order; privileges not in `known` are left out.
pub fn privilege_lists(
    rows: &[Row],
    known: &[Privilege],
) -> Vec<(String, BTreeMap<Privilege, bool>)> {
    let mut lists: Vec<(String, BTreeMap<Privilege, bool>)> = Vec::new();
    for row in rows {
        let (name, keyword) = (text(row, 0), text(row, 1));
        let Some(privilege) = Privilege::parse(&keyword).filter(|p| known.contains(p)) else {
            continue;
        };
        if lists.last().is_none_or(|(n, _)| *n != name) {
            lists.push((name, BTreeMap::new()));
        }
        let (_, privileges) = lists.last_mut().expect("just pushed");
        *privileges.entry(privilege).or_default() |= text(row, 2) == "1";
    }
    lists
}

pub fn grant_list(rows: &[Row], known: &[Privilege]) -> Vec<Grant> {
    privilege_lists(rows, known)
        .into_iter()
        .map(|(grantee, privileges)| Grant {
            grantee,
            privileges,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Grant {
    pub grantee: String,
    /// Granted privileges; `true` when with grant option.
    pub privileges: BTreeMap<Privilege, bool>,
}

/// One grantee's privileges on one column.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnGrant {
    pub column: String,
    /// Granted privileges; `true` when with grant option.
    pub privileges: BTreeMap<Privilege, bool>,
}

/// `((0))` as `0`: servers keep defaults and conditions in parentheses.
pub(crate) fn unwrap_parens(text: &str) -> &str {
    let mut text = text.trim();
    while text.starts_with('(') && text.ends_with(')') && closes_at_end(text) {
        text = text[1..text.len() - 1].trim();
    }
    text
}

/// Whether the parenthesis opening `text` is the one closing it.
fn closes_at_end(text: &str) -> bool {
    let mut depth = 0;
    let mut quoted = false;
    for (ix, c) in text.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return ix == text.len() - 1;
                }
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parentheses() {
        assert_eq!(unwrap_parens("((0))"), "0");
        assert_eq!(unwrap_parens("(sysutcdatetime())"), "sysutcdatetime()");
        assert_eq!(
            unwrap_parens("([a]>(0) AND [b]<(1))"),
            "[a]>(0) AND [b]<(1)"
        );
        assert_eq!(
            unwrap_parens("([a]>(0)) AND ([b]<(1))"),
            "([a]>(0)) AND ([b]<(1))"
        );
        assert_eq!(unwrap_parens("(N'(no note)')"), "N'(no note)'");
    }
}
