//! SQLite: the object tree and its catalog queries.
//!
//! A server is a database file: its connection's databases are `main` and
//! the files it attaches, each with Tables, Views, Indexes and Triggers. The
//! tables SQLite keeps for itself and those behind virtual tables (FTS5's,
//! R*Tree's) are in System Tables.

use crate::tree::{Catalog, Layout, Parts};
use crate::{Folder, Node, TablePart};

mod admin;
pub mod completion;
mod database;
pub mod ddl;
mod forms;
pub(crate) mod plan;
mod scripting;
mod table;

pub struct Sqlite;

const FOLDERS: [Folder; 4] = [
    Folder::Tables,
    Folder::Views,
    Folder::Indexes,
    Folder::Triggers,
];

const TABLE_PARTS: [TablePart; 4] = [
    TablePart::Columns,
    TablePart::Indexes,
    TablePart::Triggers,
    TablePart::Dependencies,
];

/// A view's INSTEAD OF triggers.
const VIEW_PARTS: [TablePart; 3] = [
    TablePart::Columns,
    TablePart::Triggers,
    TablePart::Dependencies,
];

/// A table or view listed as a dependency has none of its own.
const DEPENDENCY_TABLE_PARTS: [TablePart; 3] =
    [TablePart::Columns, TablePart::Indexes, TablePart::Triggers];

const DEPENDENCY_VIEW_PARTS: [TablePart; 2] = [TablePart::Columns, TablePart::Triggers];

impl Catalog for Sqlite {
    /// The file's own database; others attach to a connection of their own.
    fn server_nodes(&self) -> Vec<Node> {
        vec![Node::Database { db: "main".into() }]
    }

    fn databases(&self) -> &'static str {
        DATABASES
    }

    fn layout(&self) -> Layout {
        Layout::DatabaseIsSchema
    }

    fn schemas(&self) -> &'static str {
        NONE
    }

    fn system_folder(&self, folder: Folder) -> Option<Folder> {
        (folder == Folder::Tables).then_some(Folder::SystemTables)
    }

    fn qualifies_labels(&self) -> bool {
        false
    }

    fn roles(&self, _: bool, _: bool) -> &'static str {
        NONE
    }

    fn tablespaces(&self) -> &'static str {
        NONE
    }

    fn processes(&self) -> &'static str {
        NONE
    }

    fn folders(&self) -> &'static [Folder] {
        &FOLDERS
    }

    fn folder_query(&self, folder: Folder) -> (&'static str, bool) {
        match folder {
            Folder::Tables => (TABLES, true),
            Folder::SystemTables => (SYSTEM_TABLES, true),
            Folder::Views => (VIEWS, true),
            Folder::Indexes => (INDEXES, true),
            Folder::Triggers => (TRIGGERS, true),
            _ => (NONE, false),
        }
    }

    fn parts(&self, of: Parts) -> &'static [TablePart] {
        match of {
            Parts::Table => &TABLE_PARTS,
            Parts::DependencyTable => &DEPENDENCY_TABLE_PARTS,
            Parts::View | Parts::MaterializedView => &VIEW_PARTS,
            Parts::DependencyView | Parts::DependencyMaterializedView => &DEPENDENCY_VIEW_PARTS,
        }
    }

    fn part_query(&self, part: TablePart) -> Option<&'static str> {
        match part {
            TablePart::Columns => Some(TABLE_COLUMNS),
            TablePart::Indexes => Some(TABLE_INDEXES),
            TablePart::Triggers => Some(TABLE_TRIGGERS),
            TablePart::Dependencies => None,
            _ => Some(NONE),
        }
    }

    fn depends_on(&self) -> &'static str {
        DEPENDS_ON
    }

    fn referenced_by(&self) -> &'static str {
        REFERENCED_BY
    }

    fn index_columns(&self) -> &'static str {
        INDEX_COLUMNS
    }

    fn constraint_columns(&self) -> &'static str {
        NONE
    }
}

/// Nothing; for what SQLite does not have.
const NONE: &str = "select '', '' where 1 = 0";

/// The connection's databases but its temporary one.
const DATABASES: &str = "\
select name, '1' from pragma_database_list where name <> 'temp' order by seq";

/// One row: the library's version. No parameters.
pub const VERSION: &str = "select 'SQLite ' || sqlite_version()";

/// A database's tables and virtual tables, not SQLite's own nor what a
/// virtual table keeps its data in. Takes the database.
const TABLES: &str = "\
select schema, name from pragma_table_list
where schema = ? and type in ('table', 'virtual') and name not like 'sqlite\\_%' escape '\\'
order by name";

const SYSTEM_TABLES: &str = "\
select schema, name from pragma_table_list
where schema = ? and (type = 'shadow' or name like 'sqlite\\_%' escape '\\')
order by name";

const VIEWS: &str = "\
select schema, name from pragma_table_list where schema = ? and type = 'view' order by name";

/// With their tables, those SQLite makes for keys as well.
const INDEXES: &str = "\
select t.schema, i.name, t.name from pragma_table_list t
join pragma_index_list(t.name, t.schema) i
where t.schema = ? and t.type = 'table'
order by i.name";

/// The schema table of an attached database has a name of its own, which a
/// query cannot take: only `main`'s are listed.
const TRIGGERS: &str = "\
select 'main', name, tbl_name from sqlite_schema where type = 'trigger' and ? = 'main'
order by name";

/// A column as "name (type)"; a virtual table's hidden ones are left out.
/// Takes the database and the table.
const TABLE_COLUMNS: &str = "\
select name, name || ' (' || coalesce(nullif(type, ''), 'any') || ')'
from pragma_table_xinfo(?2, ?1)
where hidden <> 1
order by cid";

const TABLE_INDEXES: &str = "select name, name from pragma_index_list(?2, ?1) order by name";

const TABLE_TRIGGERS: &str = "\
select name, name from sqlite_schema
where type = 'trigger' and tbl_name = ?2 and ?1 = 'main'
order by name";

/// A view names what it reads only in its text: a name there with no
/// other letter, digit or underscore either side.
macro_rules! names {
    ($sql:literal, $name:literal) => {
        concat!(
            "(lower(",
            $sql,
            ") || ' ') glob ('*[^a-z0-9_]' || lower(",
            $name,
            ") || '[^a-z0-9_]*')"
        )
    };
}

/// The tables the table's foreign keys reference, or what a view reads:
/// (kind, label, database, name). Takes the database and the table.
const DEPENDS_ON: &str = concat!(
    "select kind, label, schema_name, name from (
  select 'table' as kind, f.\"table\" as label, ?1 as schema_name, f.\"table\" as name
  from pragma_foreign_key_list(?2, ?1) f
  union
  select t.type, t.name, t.schema, t.name from pragma_table_list t, sqlite_schema v
  where v.type = 'view' and v.name = ?2 and ?1 = 'main' and t.schema = 'main'
    and t.type in ('table', 'view') and t.name <> ?2
    and t.name not like 'sqlite\\_%' escape '\\' and ",
    names!("v.sql", "t.name"),
    "
)
order by label"
);

/// For the Schema Script Generator: what views read, and the foreign keys.
/// Only `main`'s views are listed; no parameters.
pub(crate) const DEPENDENCIES: &str = concat!(
    "select 'main', v.name, 'main', t.name, '' from sqlite_schema v, pragma_table_list t
where v.type = 'view' and t.schema = 'main' and t.type in ('table', 'view')
  and t.name <> v.name and ",
    names!("v.sql", "t.name"),
    "
union all
select t.schema, t.name, t.schema, f.\"table\", ''
from pragma_table_list t join pragma_foreign_key_list(t.name, t.schema) f
where t.schema = 'main'"
);

/// What uses the table: its indexes and triggers, other tables' foreign
/// keys and the views that name it, as [`DEPENDS_ON`] lists them.
const REFERENCED_BY: &str = concat!(
    "select kind, label, schema_name, name from (
  select 'index' as kind, i.name as label, '' as schema_name, i.name as name
  from pragma_index_list(?2, ?1) i
  union
  select 'trigger', name, '', name from sqlite_schema
  where type = 'trigger' and tbl_name = ?2 and ?1 = 'main'
  union
  select 'table', t.name, t.schema, t.name
  from pragma_table_list t join pragma_foreign_key_list(t.name, t.schema) f
  where t.schema = ?1 and f.\"table\" = ?2 and t.name <> ?2
  union
  select 'view', v.name, 'main', v.name from sqlite_schema v
  where v.type = 'view' and ?1 = 'main' and ",
    names!("v.sql", "?2"),
    "
)
order by kind <> 'index', label"
);

/// An index's columns, an expression's as such, descending ones so marked.
/// Takes the database, the table and the index.
const INDEX_COLUMNS: &str = "\
select coalesce(name, '<expression>'), coalesce(name, '<expression>') || case when desc then ' DESC' else '' end
from pragma_index_xinfo(?3, ?1)
where key = 1 and ?2 is not null
order by seqno";

/// Data Compare's tables and views: (database, name). No parameters.
pub const DATA_TABLES: &str = "\
select schema, name from pragma_table_list
where schema <> 'temp' and type in ('table', 'view') and name not like 'sqlite\\_%' escape '\\'
order by 1, 2";

/// A table's columns for Data Compare: (name, type, its place in the primary
/// key, '1' when generated, '1' when read as hexadecimal). Takes the
/// database and the table.
pub const DATA_COLUMNS: &str = "\
select name, type, nullif(pk, 0), case when hidden in (2, 3) then '1' else '0' end,
  case when upper(type) like '%BLOB%' then '1' else '0' end
from pragma_table_xinfo(?2, ?1)
where hidden <> 1
order by cid";
