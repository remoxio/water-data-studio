//! What the object forms read and run, the same for every dialect: Create,
//! Alter and Properties of databases, schemas, tables, indexes, views,
//! triggers and rules, and column permissions. A dialect's [`Forms`] supplies the queries, the
//! statements and which fields apply.

use std::collections::BTreeMap;

use crate::index::IndexDef;
use crate::scripts::{ColumnPrivilege, Reads};
use crate::table::{ColumnDef, ColumnGrant, ConstraintKind, Grant, Privilege, TableDef};
use crate::{Folder, Kind, Quote, Row};

/// A view as Alter View edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ViewDef {
    pub schema: String,
    pub name: String,
    /// The whole statement that creates or replaces it, as Alter edits it.
    pub source: String,
    pub comment: String,
    pub grants: Vec<crate::table::Grant>,
    /// (name, value) of its extended properties but its description, which
    /// is `comment` (SQL Server).
    pub extended_properties: Vec<(String, String)>,
    /// What makes again what replacing it drops: SQLite's triggers on it.
    pub dependents: Vec<String>,
}

/// A stored procedure or function as Alter edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoutineDef {
    pub schema: String,
    pub name: String,
    pub procedure: bool,
    /// Its arguments as PostgreSQL tells overloaded functions apart:
    /// "p_code text"; empty for SQL Server.
    pub arguments: String,
    /// The whole statement that alters it; a package's specification.
    pub source: String,
    /// A package's body, the whole statement; empty for none.
    pub body: String,
    pub comment: String,
    pub grants: Vec<crate::table::Grant>,
    /// What can be granted on it: a table-valued function's differ.
    pub privileges: &'static [Privilege],
    pub extended_properties: Vec<(String, String)>,
}

/// A sequence as its form edits it. The numbers are kept as written; an
/// empty one is the server's default.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SequenceDef {
    pub schema: String,
    pub name: String,
    pub data_type: String,
    pub start: String,
    pub increment: String,
    pub minimum: String,
    pub maximum: String,
    /// "0" caches none.
    pub cache: String,
    pub cycle: bool,
    /// The column it goes with (PostgreSQL): "alerts.alert_no".
    pub owned_by: String,
    /// The value it gave last, as read; never written.
    pub current: String,
    /// Alter: where it goes on from; empty to go on as it is.
    pub restart: String,
    pub comment: String,
    pub grants: Vec<crate::table::Grant>,
    pub extended_properties: Vec<(String, String)>,
}

/// What a server's sequences have.
#[derive(Debug, Clone, Copy, Default)]
pub struct SequenceFeatures {
    pub data_types: &'static [&'static str],
    /// Alter changes the data type.
    pub retypes: bool,
    /// Alter changes the start value; else Restart With alone moves it.
    pub alters_start: bool,
    /// It can go with a column (OWNED BY).
    pub owned_by: bool,
    /// A cache of 0 caches none.
    pub caches_none: bool,
}

/// A synonym as its form edits it: the object it stands for, by the parts
/// [`Forms::synonym_parts`] names.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SynonymDef {
    pub schema: String,
    pub name: String,
    /// Oracle's, for every schema.
    pub public: bool,
    pub target: Vec<String>,
    /// What it stands for, where CREATE names that (Db2: SEQUENCE, MODULE);
    /// empty for a table.
    pub kind: String,
    pub grants: Vec<crate::table::Grant>,
}

/// A default or rule of SQL Server as its form edits it: what it says, and
/// the types and columns it is bound to, which Alter binds again.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BoundDef {
    pub schema: String,
    pub name: String,
    /// A default's value, or a rule's condition.
    pub source: String,
    /// The types it is bound to: (schema, type).
    pub types: Vec<(String, String)>,
    /// The columns bound to it themselves, not through their type:
    /// (schema, table, column).
    pub columns: Vec<(String, String, String)>,
}

/// Alter Database's settings whose values differ: (key, new value, empty
/// for none or off).
pub fn changed_settings<'a>(
    settings: &[crate::accounts::Setting],
    old: &BTreeMap<String, String>,
    new: &'a BTreeMap<String, String>,
) -> Vec<(&'static str, &'a str)> {
    let value = |map: &BTreeMap<String, String>, key: &str| {
        map.get(key).map_or(String::new(), |v| v.trim().to_owned())
    };
    settings
        .iter()
        .filter(|s| value(old, s.key) != value(new, s.key))
        .map(|s| (s.key, new.get(s.key).map_or("", |v| v.trim())))
        .collect()
}

/// Alter Database's values from the last of its reads, in the settings'
/// order; a check is "1" when on.
pub fn setting_values(
    settings: &[crate::accounts::Setting],
    rows: &[Vec<Row>],
) -> BTreeMap<String, String> {
    let Some(row) = rows.last().and_then(|rows| rows.first()) else {
        return BTreeMap::new();
    };
    settings
        .iter()
        .enumerate()
        .map(|(ix, s)| (s.key.to_owned(), crate::tree::text(row, ix)))
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

/// A scheduled event (MySQL, MariaDB) as its form edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EventDef {
    pub schema: String,
    pub name: String,
    /// What follows ON SCHEDULE: `EVERY 1 DAY STARTS '…'`, `AT '…'`.
    pub schedule: String,
    /// Kept after its last run.
    pub preserve: bool,
    /// One of [`EVENT_STATUSES`].
    pub status: String,
    pub comment: String,
    pub body: String,
}

pub const EVENT_STATUSES: [&str; 3] = ["ENABLE", "DISABLE", "DISABLE ON SLAVE"];

/// A tablespace as its form edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TablespaceDef {
    pub name: String,
    pub owner: String,
    /// Its directory; set when it is made.
    pub location: String,
    /// (option, value), as [`Forms::tablespace_options`] names them; empty
    /// values are the server's.
    pub options: Vec<(String, String)>,
    pub comment: String,
    pub grants: Vec<crate::table::Grant>,
}

/// A domain (PostgreSQL) as its form edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DomainDef {
    pub schema: String,
    pub name: String,
    pub data_type: String,
    /// Empty for the type's own.
    pub collation: String,
    pub default: String,
    pub not_null: bool,
    /// (name, condition) of its CHECK constraints.
    pub checks: Vec<(String, String)>,
    pub comment: String,
    pub grants: Vec<crate::table::Grant>,
}

/// What a user-made type is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeKind {
    #[default]
    Enum,
    Composite,
    Range,
    /// Made in C, or with a range: only renamed, commented and granted.
    Other,
    /// Another name for a system type, with its size (SQL Server).
    Alias,
    /// A table's columns and constraints (SQL Server).
    Table,
}

/// A value of an enum, or an attribute of a composite type; `original` is
/// its name as read, `None` for a new one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TypePart {
    pub original: Option<String>,
    pub name: String,
    /// An attribute's type.
    pub data_type: String,
    /// An attribute's collation; empty for its type's own.
    pub collation: String,
}

/// A type (PostgreSQL) as its form edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TypeDef {
    pub schema: String,
    pub name: String,
    pub kind: TypeKind,
    /// An enum's values, in order, or a composite type's attributes.
    pub parts: Vec<TypePart>,
    /// A range's subtype, or the system type an alias names.
    pub subtype: String,
    /// Whether an alias takes NULL.
    pub nullable: bool,
    /// A table type's constraints, as CREATE TYPE writes them.
    pub constraints: Vec<String>,
    pub comment: String,
    pub grants: Vec<crate::table::Grant>,
}

/// An operator (PostgreSQL) as its form edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OperatorDef {
    pub schema: String,
    pub name: String,
    /// Empty for a prefix operator.
    pub left: String,
    pub right: String,
    pub function: String,
    /// Empty for none.
    pub commutator: String,
    pub negator: String,
    pub restrict: String,
    pub join: String,
    pub hashes: bool,
    pub merges: bool,
    pub comment: String,
}

/// An aggregate (PostgreSQL) as its form edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AggregateDef {
    pub schema: String,
    pub name: String,
    /// What it takes, as CREATE AGGREGATE lists it: "numeric".
    pub arguments: String,
    pub state_function: String,
    pub state_type: String,
    /// Empty for none.
    pub final_function: String,
    pub initial_condition: String,
    pub combine_function: String,
    pub sort_operator: String,
    /// "SAFE", "RESTRICTED" or "UNSAFE".
    pub parallel: String,
    /// An ordered-set aggregate's "HYPOTHETICAL", else empty.
    pub hypothetical: bool,
    pub comment: String,
    pub grants: Vec<crate::table::Grant>,
}

/// A table's trigger, or its rule (PostgreSQL), as its form edits it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TriggerDef {
    pub schema: String,
    pub table: String,
    pub name: String,
    /// What follows the name in CREATE TRIGGER or CREATE RULE.
    pub body: String,
}

/// Where a new trigger's or rule's table is not known yet.
pub const TABLE_PLACEHOLDER: &str = "<table>";

/// How Check Syntax runs a form's statements without making them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SyntaxCheck {
    /// Between these two the server compiles statements without running
    /// them.
    Around(&'static str, &'static str),
    /// In a transaction that is rolled back: the server's DDL is
    /// transactional.
    RolledBack,
}

/// What a column of a type can have besides its type.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TypeModifiers {
    pub length: bool,
    pub precision: bool,
    pub scale: bool,
    pub collation: bool,
    pub identity: bool,
    pub row_guid: bool,
}

/// The types that take each of [`TypeModifiers`].
pub struct TypeLists {
    pub length: &'static [&'static str],
    pub precision: &'static [&'static str],
    pub scale: &'static [&'static str],
    pub collation: &'static [&'static str],
    pub identity: &'static [&'static str],
    pub row_guid: &'static [&'static str],
}

impl TypeLists {
    pub const NONE: Self = Self {
        length: &[],
        precision: &[],
        scale: &[],
        collation: &[],
        identity: &[],
        row_guid: &[],
    };
}

impl TypeModifiers {
    /// `data_type` (any case; MySQL's may carry `unsigned`) among the types
    /// that take each.
    pub fn of(data_type: &str, lists: &TypeLists) -> Self {
        let data_type = data_type.trim().to_lowercase();
        let takes = |types: &[&str]| {
            types.iter().any(|t| {
                data_type == *t
                    || data_type
                        .strip_prefix(t)
                        .is_some_and(|rest| rest.starts_with(' '))
            })
        };
        Self {
            length: takes(lists.length),
            precision: takes(lists.precision),
            scale: takes(lists.scale),
            collation: takes(lists.collation),
            identity: takes(lists.identity),
            row_guid: takes(lists.row_guid),
        }
    }
}

/// A setting of a dialect's own on a table's Storage page or an index's
/// Options, shown under its group. Its value is kept in the definition's
/// `options` by its key, left out for the server's default.
#[derive(Debug, Clone, Copy)]
pub struct ObjectOption {
    pub group: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: OptionKind,
    /// Alter changes it; else it is set only when the object is made.
    pub alters: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OptionKind {
    /// "1" when on.
    Check,
    /// One of these.
    Choice(&'static [&'static str]),
    /// One of the form's tablespaces.
    Tablespace,
    /// Typed; the placeholder says what an empty one means.
    Text(&'static str),
}

/// Which table fields apply.
pub struct TableFeatures {
    /// What a new column's type is.
    pub new_column_type: &'static str,
    /// Columns' collation, IDENTITY with its options, ROWGUIDCOL, bound
    /// rules and extended properties can be set (SQL Server).
    pub column_collation: bool,
    pub identity: bool,
    pub row_guid: bool,
    pub rules: bool,
    pub extended_properties: bool,
    /// What a table's storage is called: "Tablespace", "Filegroup"; `None`
    /// when it is not chosen.
    pub tablespace: Option<&'static str>,
    /// Alter can move a table to another tablespace.
    pub moves: bool,
    /// Storage parameters (`WITH (…)`) can be edited, with the parameter
    /// dialog of the dialect.
    pub storage_parameters: bool,
    pub temporary: bool,
    /// Array columns.
    pub arrays: bool,
    /// The kinds a new constraint can be.
    pub constraint_kinds: &'static [ConstraintKind],
    /// A foreign key's actions; the first is the default.
    pub actions: &'static [&'static str],
    /// A foreign key's MATCH types; the first is the default. Empty: none.
    pub match_types: &'static [&'static str],
    pub deferrable: bool,
    /// The index of a primary key or unique constraint: "CLUSTERED", ….
    /// Empty: not chosen.
    pub key_index_types: &'static [&'static str],
    /// That index goes to a tablespace of its own, not the table's.
    pub key_tablespace: bool,
    /// Tables have owners.
    pub owner: bool,
    pub constraint_comments: bool,
}

/// Which index fields apply.
pub struct IndexFeatures {
    /// What the kind of index is called: "Method", "Type".
    pub method: &'static str,
    /// What the kinds of index are for.
    pub method_hint: &'static str,
    pub default_method: &'static str,
    /// What its storage is called; `None` when it is not chosen.
    pub tablespace: Option<&'static str>,
    /// INCLUDE columns.
    pub include: bool,
    /// Index Properties shows the comment; Alter changes it.
    pub comment: bool,
    /// Partial indexes, with a WHERE condition.
    pub predicate: bool,
}

/// How a value on Database Properties shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shown {
    Text,
    /// A number of kilobytes, in the largest unit it fills.
    Kilobytes,
    /// `1` or `0`, as a checkbox.
    Check,
}

/// One page of Database Properties, filled by the read of the same index.
/// Database Properties is read only.
pub struct DatabasePage {
    pub title: &'static str,
    pub content: PageContent,
}

pub enum PageContent {
    /// The read's row, one value per column: groups of labelled values,
    /// a group's title empty for none.
    Facts(&'static [(&'static str, &'static [(&'static str, Shown)])]),
    /// The read's rows under these column titles.
    Table(&'static [(&'static str, Shown)]),
    /// The read's row, one value per option.
    Options(&'static [DatabaseOption]),
    /// The read's row, in kilobytes: each chart's parts in turn, the last
    /// of them what is left, free or other space.
    Usage(&'static [(&'static str, &'static [&'static str])]),
}

impl PageContent {
    /// How many values each row of its read has.
    pub fn columns(&self) -> usize {
        match self {
            Self::Facts(groups) => groups.iter().map(|(_, facts)| facts.len()).sum(),
            Self::Table(columns) => columns.len(),
            Self::Options(options) => options.len(),
            Self::Usage(charts) => charts.iter().map(|(_, parts)| parts.len()).sum(),
        }
    }
}

/// Database Properties: its pages and the reads that fill them.
pub struct DatabaseReads {
    pub pages: &'static [DatabasePage],
    /// The database the reads run in, but `local`.
    pub run_in: String,
    /// One per page.
    pub reads: Reads,
    /// The reads of the database's own catalogs, run in it: a database that
    /// refuses connections leaves their pages empty.
    pub local: Vec<usize>,
}

/// A database setting on the Options page; consecutive ones of a group
/// show together.
pub struct DatabaseOption {
    pub group: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub shown: Shown,
}

/// Which database fields apply.
pub struct DatabaseFeatures {
    /// The database is copied from a template.
    pub template: bool,
    /// What its storage is called; `None` when not chosen.
    pub tablespace: Option<&'static str>,
    /// A character set and a collation are chosen.
    pub charset: bool,
}

/// What Create Database makes; empty fields are left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewDatabase {
    pub name: String,
    pub template: String,
    pub tablespace: String,
    pub charset: String,
    pub collation: String,
}

/// A type of the columns of random tables.
#[derive(Debug, Clone, Copy)]
pub struct SampleType {
    pub data_type: &'static str,
    pub length: &'static str,
    pub precision: &'static str,
    pub scale: &'static str,
    /// A date or time, left out when those are not wanted.
    pub time: bool,
}

/// [`SampleType`]s without and with sizes.
pub const fn sample(data_type: &'static str) -> SampleType {
    SampleType {
        data_type,
        length: "",
        precision: "",
        scale: "",
        time: false,
    }
}

pub const fn sized(data_type: &'static str, length: &'static str) -> SampleType {
    SampleType {
        length,
        ..sample(data_type)
    }
}

pub const fn exact(
    data_type: &'static str,
    precision: &'static str,
    scale: &'static str,
) -> SampleType {
    SampleType {
        precision,
        scale,
        ..sample(data_type)
    }
}

pub const fn timed(data_type: &'static str) -> SampleType {
    SampleType {
        time: true,
        ..sample(data_type)
    }
}

pub trait Forms: Sync {
    /// Whether the forms of `kind` open: Tables, Views, Indexes, Triggers,
    /// or Schemas, which are databases' too. Drops are made either way.
    fn has_form(&self, _kind: Folder) -> bool {
        true
    }

    /// Runs first in a form's transaction: names in its statements, such as
    /// a view's source, may leave out `schema`.
    fn prelude(&self, schema: &str) -> Option<String>;

    /// Where to drop `database` from: not itself.
    fn other_database(&self, registered: &str, database: &str) -> String;
    fn database_features(&self) -> DatabaseFeatures;
    /// The dropdowns of Create Database, one read each for the features it
    /// has, in order: tablespaces; databases, for the template; character
    /// sets, collations as (collation, character set), and one row of the
    /// server's character set. No parameters.
    fn database_lists(&self) -> Reads;
    /// Database Properties of `database`; `registered` is the one the
    /// server is registered with.
    fn database_pages(&self, registered: &str, database: &str) -> DatabaseReads;
    fn create_database(&self, database: &NewDatabase, quote: Quote) -> String;
    /// What Alter Database changes; none where it has no form.
    fn database_settings(&self) -> &'static [crate::accounts::Setting] {
        &[]
    }
    /// The lists the settings pick from, by their place, then one row of
    /// `database`'s values in the settings' order.
    fn database_setting_reads(&self, _database: &str) -> Reads {
        Vec::new()
    }
    /// Each statement runs on its own, outside a transaction, in
    /// [`Self::other_database`].
    fn alter_database(
        &self,
        _database: &str,
        _old: &BTreeMap<String, String>,
        _new: &BTreeMap<String, String>,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
    fn drop_database(&self, database: &str, quote: Quote) -> String;

    fn create_schema(&self, schema: &str, quote: Quote) -> String;
    fn drop_schema(&self, schema: &str, quote: Quote) -> String;

    fn table_features(&self) -> TableFeatures;
    /// Settings of the dialect's own on a table's Storage page.
    fn table_options(&self) -> &'static [ObjectOption] {
        &[]
    }
    /// The dropdowns of the table form, in order: schemas, tablespaces,
    /// roles with whether they log in, data types of `schema`, and one row
    /// of whether NOT NULL constraints have names.
    /// Schemas, tablespaces, roles, data types and the server's facts; with
    /// [`TableFeatures::rules`], then the rules and the bound defaults as
    /// (schema, name).
    fn table_lists(&self, schema: &str) -> Reads;
    /// The collations a column can have: (name). `None` where columns are
    /// not given one.
    fn collations(&self) -> Option<&'static str> {
        None
    }
    /// What [`Self::table_def`] reads.
    fn table_reads(&self, schema: &str, name: &str) -> Reads;
    fn table_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> TableDef;
    /// (name, type) of a table's columns. Takes the schema and table.
    fn table_columns(&self) -> &'static str;
    /// A column's type as a diagram shows it: with its size, without
    /// clauses such as its collation.
    fn type_label(&self, column: &ColumnDef) -> String {
        crate::er::type_label(column)
    }
    /// The types random tables are made of, an integer first for their
    /// keys; none where random tables are not made.
    fn sample_types(&self) -> &'static [SampleType] {
        &[]
    }
    /// User-defined types: (schema, name, base type as SQL writes it,
    /// values one per line) of each domain or alias type and enumeration.
    fn user_types(&self) -> Option<&'static str> {
        None
    }
    fn type_modifiers(&self, data_type: &str) -> TypeModifiers;
    fn create_table(&self, def: &TableDef, quote: Quote) -> Vec<String>;
    fn alter_table(&self, old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String>;
    /// A column's type change fails while a key or an index uses it.
    fn keys_hold_columns(&self) -> bool {
        false
    }
    fn drop_constraint(&self, schema: &str, table: &str, name: &str, quote: Quote) -> String;

    fn index_features(&self) -> IndexFeatures;
    /// Settings of the dialect's own on an index's Options page.
    fn index_options(&self) -> &'static [ObjectOption] {
        &[]
    }
    /// The dropdowns of the index form, in order: schemas, tables of
    /// `schema`, tablespaces, methods, and one row of the default
    /// tablespace.
    fn index_lists(&self, schema: &str) -> Reads;
    /// The tables of a schema. Takes the schema.
    fn index_tables(&self) -> &'static str;
    fn index_reads(&self, schema: &str, table: &str, name: &str) -> Reads;
    fn index_def(
        &self,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
    ) -> Option<IndexDef>;
    fn create_index(&self, def: &IndexDef, quote: Quote) -> Vec<String>;
    fn alter_index(
        &self,
        old: &IndexDef,
        new: &IndexDef,
        default_tablespace: &str,
        quote: Quote,
    ) -> Vec<String>;
    fn drop_index(&self, schema: &str, table: &str, name: &str, quote: Quote) -> String;

    /// What a new view's source starts with.
    fn new_view_source(&self) -> &'static str;
    fn view_reads(&self, schema: &str, name: &str) -> Reads;
    fn view_def(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Option<ViewDef>;
    fn create_view(
        &self,
        schema: &str,
        name: &str,
        source: &str,
        comment: &str,
        materialized: bool,
        quote: Quote,
    ) -> Vec<String>;
    fn alter_view(&self, old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String>;
    fn drop_view(&self, schema: &str, name: &str, materialized: bool, quote: Quote) -> String;
    fn drop_table(&self, schema: &str, name: &str, quote: Quote) -> String;
    /// What turns an object's extended properties `before` into `after`;
    /// `kind` is what the server calls the object ("VIEW").
    fn extended_property_changes(
        &self,
        _kind: &str,
        _schema: &str,
        _name: &str,
        _before: &[(String, String)],
        _after: &[(String, String)],
    ) -> Vec<String> {
        Vec::new()
    }

    /// `None` where statements cannot be run without making them.
    fn syntax_check(&self) -> Option<SyntaxCheck> {
        None
    }

    /// Whether objects have comments, which a Comments page edits.
    fn has_comments(&self) -> bool {
        true
    }

    /// Whether procedures and functions have comments.
    fn routine_comments(&self) -> bool {
        self.has_comments()
    }

    /// Whether tables have rules.
    fn has_rules(&self) -> bool {
        false
    }
    /// What a new trigger or rule (`kind`) says after its name; without a
    /// table it names [`TABLE_PLACEHOLDER`].
    fn new_trigger_body(&self, kind: Kind, schema: &str, table: &str, quote: Quote) -> String;
    /// One row: the trigger's or rule's definition.
    fn trigger_reads(&self, kind: Kind, schema: &str, table: &str, name: &str) -> Reads;
    fn trigger_def(
        &self,
        kind: Kind,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Option<TriggerDef>;
    fn create_trigger(&self, kind: Kind, def: &TriggerDef, quote: Quote) -> String;
    fn alter_trigger(
        &self,
        kind: Kind,
        old: &TriggerDef,
        new: &TriggerDef,
        quote: Quote,
    ) -> Vec<String>;
    fn drop_trigger(
        &self,
        kind: Kind,
        schema: &str,
        table: &str,
        name: &str,
        quote: Quote,
    ) -> String;

    /// What a new procedure or function (`folder`) says after its name;
    /// `None` where the forms do not make them.
    fn new_routine_source(&self, _folder: Folder) -> Option<&'static str> {
        None
    }
    /// Whether the objects of `folder` have a specification and a body,
    /// which the routine forms make (Oracle's packages and types).
    fn has_body(&self, _folder: Folder) -> bool {
        false
    }
    /// What a new one's body says after its name; empty for none.
    fn new_body(&self, _folder: Folder) -> &'static str {
        ""
    }
    /// A new one with a body: its specification and body (`spec`, `body`)
    /// as they follow its name; an empty body makes none.
    fn create_with_body(
        &self,
        _folder: Folder,
        _schema: &str,
        _name: &str,
        _spec: &str,
        _body: &str,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
    /// What [`Self::routine_def`] reads.
    fn routine_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }
    /// `Err` says why it cannot be altered.
    fn routine_def(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        _rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Result<RoutineDef, String> {
        Err(format!(
            "{} {schema}.{name} cannot be altered.",
            folder.singular()
        ))
    }
    fn create_routine(
        &self,
        _folder: Folder,
        _schema: &str,
        _name: &str,
        _source: &str,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
    fn alter_routine(&self, _old: &RoutineDef, _new: &RoutineDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn drop_routine(&self, _folder: Folder, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }
    /// Whether the forms make sequences.
    fn has_sequences(&self) -> bool {
        false
    }
    fn sequence_features(&self) -> SequenceFeatures {
        SequenceFeatures::default()
    }
    /// What [`Self::sequence_def`] reads.
    fn sequence_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }
    fn sequence_def(&self, _schema: &str, _name: &str, _rows: &[Vec<Row>]) -> Option<SequenceDef> {
        None
    }
    fn create_sequence(&self, _def: &SequenceDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    /// `Err` says what the server cannot change.
    fn alter_sequence(
        &self,
        _old: &SequenceDef,
        _new: &SequenceDef,
        _quote: Quote,
    ) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn drop_sequence(&self, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }
    /// The parts of the name a synonym stands for, as its form labels
    /// them; none where the forms make no synonyms.
    fn synonym_parts(&self) -> &'static [&'static str] {
        &[]
    }
    /// The fields of the objects of `folder` that a form of fields makes;
    /// none where none does.
    fn fields(&self, _folder: Folder) -> &'static [crate::accounts::Setting] {
        &[]
    }
    /// Whether their statements run each on its own, outside a
    /// transaction.
    fn fields_autocommit(&self, _folder: Folder) -> bool {
        false
    }
    /// Whether Alter renames them.
    fn renames_with_fields(&self, _folder: Folder) -> bool {
        false
    }
    /// DROP of one, where the dialect has no command for it.
    fn drop_with_fields(
        &self,
        _folder: Folder,
        _schema: &str,
        _name: &str,
        _quote: Quote,
    ) -> String {
        String::new()
    }
    /// The fields set when one is made, which Alter shows as they are.
    fn fixed_fields(&self, _folder: Folder) -> &'static [&'static str] {
        &[]
    }
    /// The lists the fields pick from, by their place, then for an object
    /// (`name`) one row of its values in the fields' order; a check is "1"
    /// when on.
    fn field_reads(&self, _folder: Folder, _schema: &str, _name: Option<&str>) -> Reads {
        Vec::new()
    }
    fn create_with_fields(
        &self,
        _folder: Folder,
        _schema: &str,
        _name: &str,
        _values: &BTreeMap<String, String>,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
    #[allow(clippy::too_many_arguments)]
    fn alter_with_fields(
        &self,
        _folder: Folder,
        _schema: &str,
        _old_name: &str,
        _name: &str,
        _old: &BTreeMap<String, String>,
        _new: &BTreeMap<String, String>,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
    /// Whether the forms make scheduled events.
    fn has_events(&self) -> bool {
        false
    }
    /// What [`Self::event_def`] reads.
    fn event_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }
    fn event_def(&self, _schema: &str, _name: &str, _rows: &[Vec<Row>]) -> Option<EventDef> {
        None
    }
    fn create_event(&self, _def: &EventDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn alter_event(&self, _old: &EventDef, _new: &EventDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn drop_event(&self, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }
    /// Whether the forms make tablespaces.
    fn has_tablespace_form(&self) -> bool {
        false
    }
    /// The options a tablespace takes.
    fn tablespace_options(&self) -> &'static [&'static str] {
        &[]
    }
    /// What [`Self::tablespace_def`] reads.
    fn tablespace_reads(&self, _name: &str) -> Reads {
        Vec::new()
    }
    fn tablespace_def(&self, _name: &str, _rows: &[Vec<Row>]) -> Option<TablespaceDef> {
        None
    }
    /// The first statement runs on its own, outside a transaction; the
    /// others in one after it.
    fn create_tablespace(&self, _def: &TablespaceDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn alter_tablespace(
        &self,
        _old: &TablespaceDef,
        _new: &TablespaceDef,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
    fn drop_tablespace(&self, _name: &str, _quote: Quote) -> String {
        String::new()
    }
    /// Whether the forms make defaults and rules bound to columns (SQL
    /// Server's Defaults and Rules folders).
    fn has_bound(&self) -> bool {
        false
    }
    /// What [`Self::bound_def`] reads; `folder` is Defaults or Rules.
    fn bound_reads(&self, _folder: Folder, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }
    fn bound_def(
        &self,
        _folder: Folder,
        _schema: &str,
        _name: &str,
        _rows: &[Vec<Row>],
    ) -> Option<BoundDef> {
        None
    }
    fn create_bound(&self, _folder: Folder, _def: &BoundDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn alter_bound(
        &self,
        _folder: Folder,
        _old: &BoundDef,
        _new: &BoundDef,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
    fn drop_bound(&self, _folder: Folder, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }
    /// Whether a synonym can be public (Oracle).
    fn public_synonyms(&self) -> bool {
        false
    }
    /// What [`Self::synonym_def`] reads.
    fn synonym_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }
    fn synonym_def(&self, _schema: &str, _name: &str, _rows: &[Vec<Row>]) -> Option<SynonymDef> {
        None
    }
    fn create_synonym(&self, _def: &SynonymDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn alter_synonym(&self, _old: &SynonymDef, _new: &SynonymDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn drop_synonym(&self, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }
    /// Whether the forms make domains.
    fn has_domains(&self) -> bool {
        false
    }
    /// What [`Self::domain_def`] reads.
    fn domain_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }
    fn domain_def(&self, _schema: &str, _name: &str, _rows: &[Vec<Row>]) -> Option<DomainDef> {
        None
    }
    fn create_domain(&self, _def: &DomainDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn alter_domain(&self, _old: &DomainDef, _new: &DomainDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    fn drop_domain(&self, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }

    /// Whether the forms make operators.
    fn has_operators(&self) -> bool {
        false
    }
    /// What [`Self::operator_def`] reads; `listed` is its name with its
    /// operand types, as the tree lists it.
    fn operator_reads(&self, _schema: &str, _listed: &str) -> Reads {
        Vec::new()
    }
    fn operator_def(&self, _schema: &str, _rows: &[Vec<Row>]) -> Option<OperatorDef> {
        None
    }
    fn create_operator(&self, _def: &OperatorDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    /// `Err` says what the server cannot change.
    fn alter_operator(
        &self,
        _old: &OperatorDef,
        _new: &OperatorDef,
        _quote: Quote,
    ) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn drop_operator(&self, _def: &OperatorDef, _quote: Quote) -> String {
        String::new()
    }
    /// Whether the forms make aggregates.
    fn has_aggregates(&self) -> bool {
        false
    }
    /// What [`Self::aggregate_def`] reads; `listed` is its name with its
    /// arguments, as the tree lists it.
    fn aggregate_reads(&self, _schema: &str, _listed: &str) -> Reads {
        Vec::new()
    }
    fn aggregate_def(&self, _schema: &str, _rows: &[Vec<Row>]) -> Option<AggregateDef> {
        None
    }
    fn create_aggregate(&self, _def: &AggregateDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    /// `Err` says what the server cannot change.
    fn alter_aggregate(
        &self,
        _old: &AggregateDef,
        _new: &AggregateDef,
        _quote: Quote,
    ) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn drop_aggregate(&self, _def: &AggregateDef, _quote: Quote) -> String {
        String::new()
    }

    /// Whether the forms make types.
    fn has_datatypes(&self) -> bool {
        false
    }
    /// The kinds of types the forms make.
    fn datatype_kinds(&self) -> &'static [TypeKind] {
        &[TypeKind::Enum, TypeKind::Composite, TypeKind::Range]
    }
    /// What [`Self::datatype_def`] reads.
    fn datatype_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }
    fn datatype_def(&self, _schema: &str, _name: &str, _rows: &[Vec<Row>]) -> Option<TypeDef> {
        None
    }
    fn create_datatype(&self, _def: &TypeDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }
    /// `Err` says what the server cannot change.
    fn alter_datatype(
        &self,
        _old: &TypeDef,
        _new: &TypeDef,
        _quote: Quote,
    ) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn drop_datatype(&self, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }

    /// Whether Alter works on the system's functions too.
    fn alters_system_functions(&self) -> bool {
        false
    }
    /// What the server calls a procedure or function, for its extended
    /// properties.
    fn routine_kind(&self, folder: Folder) -> &'static str {
        match folder {
            Folder::Functions => "FUNCTION",
            Folder::Packages => "PACKAGE",
            Folder::Datatypes => "TYPE",
            _ => "PROCEDURE",
        }
    }

    /// What can be granted on an object of `folder`.
    fn privileges(&self, folder: Folder) -> &'static [Privilege];
    /// What can be granted on columns.
    fn column_privileges(&self) -> &'static [Privilege];
    /// (column, privilege, grantable) of one grantee. Takes the schema,
    /// table and grantee.
    fn column_grants(&self) -> &'static str;
    fn column_grant_list(&self, rows: &[Row]) -> Vec<ColumnGrant>;
    fn alter_column_grants(
        &self,
        schema: &str,
        table: &str,
        grantee: &str,
        old: &[ColumnGrant],
        new: &[ColumnGrant],
        quote: Quote,
    ) -> Vec<String>;
    /// (column, grantee, privilege, grantable) of every grantee. Takes the
    /// schema and table; `None` where columns have no privileges.
    fn all_column_grants(&self) -> Option<&'static str> {
        None
    }
    fn all_column_grant_list(&self, rows: &[Row]) -> Vec<ColumnPrivilege> {
        rows.iter().filter_map(ColumnPrivilege::from_row).collect()
    }
}

/// GRANTs and REVOKEs that turn `old` into `new` on `object` (`TABLE
/// HYDRO.T`); `revoke_suffix` ends each REVOKE. A grant option taken away goes with its privilege, which is
/// granted again.
pub(crate) fn alter_grants(
    object: &str,
    old: &[Grant],
    new: &[Grant],
    name: impl Fn(&str) -> String,
    revoke_suffix: &str,
) -> Vec<String> {
    let mut statements = Vec::new();
    let grantees: std::collections::BTreeSet<&str> =
        old.iter().chain(new).map(|g| g.grantee.as_str()).collect();
    for grantee in grantees {
        let find = |list: &[Grant]| {
            list.iter()
                .find(|g| g.grantee == grantee)
                .map(|g| g.privileges.clone())
                .unwrap_or_default()
        };
        let (before, after) = (find(old), find(new));
        let who = match grantee {
            "PUBLIC" => grantee.to_owned(),
            _ => name(grantee),
        };
        let keyword = |p: &Privilege| p.keyword().to_owned();
        let revoked: Vec<String> = before
            .iter()
            .filter(|(p, option)| after.get(p).is_none_or(|kept| **option && !kept))
            .map(|(p, _)| keyword(p))
            .collect();
        if !revoked.is_empty() {
            statements.push(format!(
                "REVOKE {} ON {object} FROM {who}{revoke_suffix}",
                revoked.join(", "),
            ));
        }
        for option in [false, true] {
            let granted: Vec<String> = after
                .iter()
                .filter(|(p, o)| {
                    **o == option
                        && (revoked.contains(&keyword(p))
                            || before.get(p).is_none_or(|was| !was && option))
                })
                .map(|(p, _)| keyword(p))
                .collect();
            if !granted.is_empty() {
                let with = if option { " WITH GRANT OPTION" } else { "" };
                statements.push(format!(
                    "GRANT {} ON {object} TO {who}{with}",
                    granted.join(", ")
                ));
            }
        }
    }
    statements
}

/// `statement` with the name after its first `word` (VIEW, TRIGGER) as
/// `name`.
pub(crate) fn named_after(statement: &str, word: &str, name: &str) -> String {
    match name_after(statement, word) {
        Some((start, end)) => format!("{}{name}{}", &statement[..start], &statement[end..]),
        None => statement.to_owned(),
    }
}

/// Where the name after the first `word` of `statement` is.
pub(crate) fn name_after(statement: &str, word: &str) -> Option<(usize, usize)> {
    let upper = statement.to_ascii_uppercase();
    let at = upper
        .match_indices(word)
        .find(|(at, _)| {
            let before = upper[..*at].chars().next_back();
            let after = upper[at + word.len()..].chars().next();
            before.is_none_or(char::is_whitespace) && after.is_some_and(char::is_whitespace)
        })?
        .0;
    let start = at + word.len();
    let start = start + statement[start..].len() - statement[start..].trim_start().len();
    let mut end = start;
    let mut quoted = false;
    for (ix, c) in statement[start..].char_indices() {
        match c {
            '"' => quoted = !quoted,
            c if !quoted && (c.is_whitespace() || c == '(') => break,
            _ => {}
        }
        end = start + ix + c.len_utf8();
    }
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::TypeModifiers;

    #[test]
    fn types_take_their_modifiers() {
        let lists = super::TypeLists {
            length: &["varchar"],
            precision: &["decimal", "time"],
            scale: &["decimal"],
            ..super::TypeLists::NONE
        };
        let of = |t: &str| TypeModifiers::of(t, &lists);
        assert!(of("VARCHAR").length);
        assert!(of("decimal unsigned").scale);
        assert!(of("time").precision);
        assert_eq!(of("timestamp"), TypeModifiers::default());
        assert_eq!(of("hydro.level_cm"), TypeModifiers::default());
    }
}

#[cfg(test)]
mod named_after_tests {
    #[test]
    fn a_quoted_name_is_replaced_whole() {
        assert_eq!(
            super::named_after(
                r#"CREATE OR REPLACE VIEW "HYDRO"."My View" AS SELECT 1"#,
                "VIEW",
                "HYDRO.B"
            ),
            "CREATE OR REPLACE VIEW HYDRO.B AS SELECT 1"
        );
    }
}
