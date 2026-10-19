//! A table's definition, as the Create Table and Alter Table forms edit it.

use std::collections::BTreeMap;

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
    /// An SQL expression; empty for none.
    pub default: String,
    pub comment: String,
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
    pub definition: String,
    /// SQL keywords, such as "SET NULL"; empty for NO ACTION.
    pub on_delete: String,
    pub on_update: String,
    /// Empty for SIMPLE.
    pub match_type: String,
    pub deferrable: bool,
    pub initially_deferred: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConstraintKind {
    #[default]
    PrimaryKey,
    Unique,
    ForeignKey,
    Check,
    Exclusion,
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
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Privilege::Select => "Select",
            Privilege::Insert => "Insert",
            Privilege::Update => "Update",
            Privilege::Delete => "Delete",
            Privilege::Truncate => "Truncate",
            Privilege::References => "References",
            Privilege::Trigger => "Trigger",
        }
    }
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
