//! PostgreSQL (and Apache Cloudberry): the object tree and its catalog queries.
//!
//! Server: Databases, Storage (tablespaces), Management (server processes)
//! and Security (roles). PostgreSQL connects to one database at a time, so
//! everything below a database is queried in that database.
//!
//! Under each schema, the folders list the schema's own objects, and are
//! empty for the system schemas. Tables, Views, Functions, Aggregates and
//! Operators each start with a System folder listing the database's system
//! objects (`pg_catalog`, `information_schema`). Functions, aggregates and
//! operators show their arguments, as overloaded ones share a name.

use crate::tree::{Catalog, Parts};
use crate::{Folder, Node, TablePart};

pub(crate) use crate::tree::text;

/// An operator as the tree lists it: its name with its operand types.
macro_rules! operator_listed {
    () => {
        concat!(
            "o.oprname || '(' || case when o.oprleft = 0 then 'NONE' ",
            "else pg_catalog.format_type(o.oprleft, null) end || ', ' || ",
            "pg_catalog.format_type(o.oprright, null) || ')'"
        )
    };
}

// Names by oid for scripts, schema-qualified unless the system's: they
// read the same whatever the search path.

/// A function's name, or '' for none.
macro_rules! function_name {
    ($oid:literal) => {
        concat!(
            "coalesce((select case when fn.nspname = 'pg_catalog' then pg_catalog.quote_ident(f.proname)\n",
            "  else pg_catalog.quote_ident(fn.nspname) || '.' || pg_catalog.quote_ident(f.proname) end\n",
            "  from pg_catalog.pg_proc f\n",
            "  join pg_catalog.pg_namespace fn on fn.oid = f.pronamespace\n",
            "  where f.oid = ",
            $oid,
            "), '')"
        )
    };
}

/// A type's name, an array's as its element's with "[]", or '' for none.
macro_rules! type_name {
    ($oid:literal) => {
        concat!(
            "coalesce((select case when tn.nspname = 'pg_catalog' then pg_catalog.format_type(t.oid, null)\n",
            "    else pg_catalog.quote_ident(tn.nspname) || '.' || pg_catalog.quote_ident(t.typname) end\n",
            "  || case when x.oid = t.oid then '' else '[]' end\n",
            "  from pg_catalog.pg_type x\n",
            "  join pg_catalog.pg_type t on t.oid = case when x.typcategory = 'A' and x.typelem <> 0\n",
            "    then x.typelem else x.oid end\n",
            "  join pg_catalog.pg_namespace tn on tn.oid = t.typnamespace\n",
            "  where x.oid = ",
            $oid,
            "), '')"
        )
    };
}

/// An operator's name, as OPERATOR(schema.name) unless the system's, or ''.
macro_rules! operator_name {
    ($oid:literal) => {
        concat!(
            "coalesce((select case when cn.nspname = 'pg_catalog' then c.oprname\n",
            "  else 'OPERATOR(' || pg_catalog.quote_ident(cn.nspname) || '.' || c.oprname || ')' end\n",
            "  from pg_catalog.pg_operator c\n",
            "  join pg_catalog.pg_namespace cn on cn.oid = c.oprnamespace\n",
            "  where c.oid = ",
            $oid,
            "), '')"
        )
    };
}

mod accounts;
mod admin;
mod aggregate;
pub mod completion;
mod database;
mod datatype;
pub mod ddl;
mod debug;
mod domain;
mod forms;
pub mod index;
mod operator;
pub(crate) mod plan;
mod routine;
pub mod script;
mod scripting;
mod sequence;
pub mod table;
mod tablespace;
mod trigger;
pub mod view;

/// The folders under a schema, in display order.
const FOLDERS: [Folder; 15] = [
    Folder::Tables,
    Folder::MaterializedViews,
    Folder::Views,
    Folder::Sequences,
    Folder::Constraints,
    Folder::Indexes,
    Folder::Triggers,
    Folder::Procedures,
    Folder::Functions,
    Folder::Languages,
    Folder::Aggregates,
    Folder::Operators,
    Folder::Rules,
    Folder::Domains,
    Folder::Datatypes,
];

const TABLE_PARTS: [TablePart; 6] = [
    TablePart::Columns,
    TablePart::Constraints,
    TablePart::Dependencies,
    TablePart::Indexes,
    TablePart::Rules,
    TablePart::Triggers,
];

/// A table listed as a dependency: all but its own dependencies.
const DEPENDENCY_PARTS: [TablePart; 5] = [
    TablePart::Columns,
    TablePart::Constraints,
    TablePart::Indexes,
    TablePart::Rules,
    TablePart::Triggers,
];

const VIEW_PARTS: [TablePart; 3] = [
    TablePart::Columns,
    TablePart::Dependencies,
    TablePart::Rules,
];

const DEPENDENCY_VIEW_PARTS: [TablePart; 2] = [TablePart::Columns, TablePart::Rules];

const MATERIALIZED_VIEW_PARTS: [TablePart; 3] = [
    TablePart::Columns,
    TablePart::Dependencies,
    TablePart::Indexes,
];

const DEPENDENCY_MATERIALIZED_VIEW_PARTS: [TablePart; 2] = [TablePart::Columns, TablePart::Indexes];

pub struct Postgres;

impl Catalog for Postgres {
    fn server_nodes(&self) -> Vec<Node> {
        vec![
            Node::Databases,
            Node::Storage,
            Node::Management,
            Node::Security,
        ]
    }

    fn databases(&self) -> &'static str {
        DATABASES
    }

    fn schemas(&self) -> &'static str {
        SCHEMAS
    }

    fn system_schemas(&self) -> &'static [&'static str] {
        &["information_schema", "pg_catalog"]
    }

    fn system_folder(&self, folder: Folder) -> Option<Folder> {
        match folder {
            Folder::Tables => Some(Folder::SystemTables),
            Folder::Views => Some(Folder::SystemViews),
            Folder::Functions => Some(Folder::SystemFunctions),
            Folder::Aggregates => Some(Folder::SystemAggregates),
            Folder::Operators => Some(Folder::SystemOperators),
            _ => None,
        }
    }

    /// Roles belong to the server; a database lists them too.
    fn roles(&self, _: bool, logins: bool) -> &'static str {
        if logins { USERS } else { GROUPS }
    }

    fn tablespaces(&self) -> &'static str {
        TABLESPACES
    }

    fn processes(&self) -> &'static str {
        PROCESSES
    }

    fn folders(&self) -> &'static [Folder] {
        &FOLDERS
    }

    fn folder_query(&self, folder: Folder) -> (&'static str, bool) {
        match folder {
            Folder::Tables => (TABLES, true),
            Folder::SystemTables => (SYSTEM_TABLES, false),
            Folder::MaterializedViews => (MATERIALIZED_VIEWS, true),
            Folder::Views => (VIEWS, true),
            Folder::SystemViews => (SYSTEM_VIEWS, false),
            Folder::Sequences => (SEQUENCES, true),
            Folder::Constraints => (CONSTRAINTS, true),
            Folder::Indexes => (INDEXES, true),
            Folder::Triggers => (TRIGGERS, true),
            Folder::Procedures => (PROCEDURES, true),
            Folder::Functions => (FUNCTIONS, true),
            Folder::SystemFunctions => (SYSTEM_FUNCTIONS, false),
            Folder::Languages => (LANGUAGES, false),
            Folder::Aggregates => (AGGREGATES, true),
            Folder::SystemAggregates => (SYSTEM_AGGREGATES, false),
            Folder::Operators => (OPERATORS, true),
            Folder::SystemOperators => (SYSTEM_OPERATORS, false),
            Folder::Rules => (RULES, true),
            Folder::Domains => (DOMAINS, true),
            Folder::Datatypes => (DATATYPES, true),
            Folder::Synonyms
            | Folder::SystemProcedures
            | Folder::Defaults
            | Folder::Packages
            | Folder::Events
            | Folder::Tablespaces
            | Folder::Processes
            | Folder::Users
            | Folder::Roles
            | Folder::Databases
            | Folder::Schemas
            | Folder::SystemSchemas
            | Folder::DatabaseLinks
            | Folder::Nicknames
            | Folder::Modules
            | Folder::Variables
            | Folder::BufferPools
            | Folder::Wrappers
            | Folder::Groups
            | Folder::Datafiles
            | Folder::Directories
            | Folder::RedoLogs
            | Folder::Profiles
            | Folder::Jobs
            | Folder::Locks
            | Folder::Snapshots
            | Folder::BackupDevices
            | Folder::ServerTriggers
            | Folder::AgentLogs
            | Folder::ServerLogs
            | Folder::Agent
            | Folder::AgentAlerts
            | Folder::AgentOperators
            | Folder::LinkedServers
            | Folder::RemoteServers
            | Folder::ServerAudits
            | Folder::ServerAuditSpecifications
            | Folder::Assemblies
            | Folder::XmlSchemaCollections
            | Folder::AsymmetricKeys
            | Folder::Certificates
            | Folder::SymmetricKeys
            | Folder::AuditSpecifications
            | Folder::SystemIndexes
            | Folder::DatabaseTriggers => (NONE, false),
        }
    }

    fn parts(&self, of: Parts) -> &'static [TablePart] {
        match of {
            Parts::Table => &TABLE_PARTS,
            Parts::DependencyTable => &DEPENDENCY_PARTS,
            Parts::View => &VIEW_PARTS,
            Parts::DependencyView => &DEPENDENCY_VIEW_PARTS,
            Parts::MaterializedView => &MATERIALIZED_VIEW_PARTS,
            Parts::DependencyMaterializedView => &DEPENDENCY_MATERIALIZED_VIEW_PARTS,
        }
    }

    fn part_query(&self, part: TablePart) -> Option<&'static str> {
        match part {
            TablePart::Columns => Some(TABLE_COLUMNS),
            TablePart::Constraints => Some(TABLE_CONSTRAINTS),
            TablePart::Dependencies => None,
            TablePart::Indexes => Some(TABLE_INDEXES),
            TablePart::Rules => Some(TABLE_RULES),
            TablePart::Triggers => Some(TABLE_TRIGGERS),
            TablePart::Partitions => Some(NONE),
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
        CONSTRAINT_COLUMNS
    }
}

/// Nothing; for folders PostgreSQL does not have.
const NONE: &str = "select '', '' where false";

/// One row: the server's description of itself. No parameters.
pub const VERSION: &str = "select pg_catalog.version()";

/// Data Compare's tables and views: (schema, name). No parameters.
pub const DATA_TABLES: &str = "\
select n.nspname, c.relname from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where c.relkind in ('r', 'p', 'v', 'm', 'f')
and n.nspname not in ('pg_catalog', 'information_schema') and n.nspname not like 'pg\\_toast%'
order by 1, 2";

/// A table's columns for Data Compare: (name, type, its place in the primary
/// key, '1' when generated, '1' when read through hex()). Takes the schema and
/// the table.
pub const DATA_COLUMNS: &str = "\
select a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod),
(select array_position(i.indkey::int2[], a.attnum) from pg_catalog.pg_index i
where i.indrelid = c.oid and i.indisprimary),
case when a.attgenerated <> '' then '1' else '0' end, '0'
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
join pg_catalog.pg_attribute a on a.attrelid = c.oid and a.attnum > 0 and not a.attisdropped
where n.nspname = ? and c.relname = ?
order by a.attnum";

/// Every database's name, for picking a template. No parameters.
pub const DATABASE_NAMES: &str = "select datname from pg_catalog.pg_database order by 1";

/// (name, '1' when it takes connections, 'Offline' when it refuses them
/// though no template).
const DATABASES: &str = "\
select datname, case when datallowconn then '1' else '0' end,
case when not datallowconn and not datistemplate then 'Offline' end
from pg_catalog.pg_database
order by 1";

/// Hides TOAST and per-session temporary schemas.
const SCHEMAS: &str = "\
select nspname from pg_catalog.pg_namespace
where nspname !~ '^pg_(toast|temp_)'
order by 1";

const GROUPS: &str = "\
select rolname from pg_catalog.pg_roles where not rolcanlogin order by 1";

const USERS: &str = "\
select rolname from pg_catalog.pg_roles where rolcanlogin order by 1";

const TABLESPACES: &str = "\
select spcname from pg_catalog.pg_tablespace order by 1";

/// Server processes as "pid - user"; background processes have no user,
/// so they show their kind.
const PROCESSES: &str = "\
select a.pid::text, a.pid || ' - ' || coalesce(a.usename, nullif(a.backend_type, ''), '?')
from pg_catalog.pg_stat_activity a
order by a.pid";

/// The schema's own relations of the given kinds; none for system schemas.
macro_rules! own_relations {
    ($kinds:literal) => {
        concat!(
            "select n.nspname, c.relname from pg_catalog.pg_class c\n",
            "join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
            "where n.nspname = ? and c.relkind in (",
            $kinds,
            ")\n",
            "and n.nspname not in ('pg_catalog', 'information_schema')\n",
            "order by 2"
        )
    };
}

/// The database's system relations of the given kinds.
macro_rules! system_relations {
    ($kinds:literal) => {
        concat!(
            "select n.nspname, c.relname from pg_catalog.pg_class c\n",
            "join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
            "where c.relkind in (",
            $kinds,
            ")\n",
            "and n.nspname in ('pg_catalog', 'information_schema')\n",
            "order by 1, 2"
        )
    };
}

const TABLES: &str = own_relations!("'r', 'p'");
const SYSTEM_TABLES: &str = system_relations!("'r', 'p'");
const MATERIALIZED_VIEWS: &str = own_relations!("'m'");
const VIEWS: &str = own_relations!("'v'");
const SYSTEM_VIEWS: &str = system_relations!("'v'");
const SEQUENCES: &str = own_relations!("'S'");
const INDEXES: &str = "\
select n.nspname, c.relname, t.relname from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
join pg_catalog.pg_index x on x.indexrelid = c.oid
join pg_catalog.pg_class t on t.oid = x.indrelid
where n.nspname = ? and c.relkind in ('i', 'I')
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2, 3";

/// Table constraints, with the NOT NULL ones PostgreSQL 18 names. Domain
/// checks belong to their domain.
const CONSTRAINTS: &str = "\
select n.nspname, con.conname, t.relname from pg_catalog.pg_constraint con
join pg_catalog.pg_namespace n on n.oid = con.connamespace
join pg_catalog.pg_class t on t.oid = con.conrelid
where n.nspname = ? and con.contype in ('c', 'f', 'n', 'p', 'u', 'x')
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2, 3";

const TRIGGERS: &str = "\
select n.nspname, t.tgname, c.relname from pg_catalog.pg_trigger t
join pg_catalog.pg_class c on c.oid = t.tgrelid
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = ? and not t.tgisinternal
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2";

/// The schema's own routines of the given kinds, named with their argument
/// types because overloads share a name. Leaves out `internal` ones, such
/// as the constructors PostgreSQL generates for each range type.
macro_rules! own_routines {
    ($kinds:literal) => {
        concat!(
            "select n.nspname, p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')'\n",
            "from pg_catalog.pg_proc p\n",
            "join pg_catalog.pg_namespace n on n.oid = p.pronamespace\n",
            "join pg_catalog.pg_language l on l.oid = p.prolang\n",
            "where n.nspname = ? and p.prokind in (",
            $kinds,
            ") and l.lanname <> 'internal'\n",
            "and n.nspname not in ('pg_catalog', 'information_schema')\n",
            "order by 2"
        )
    };
}

const PROCEDURES: &str = own_routines!("'p'");
const FUNCTIONS: &str = own_routines!("'f', 'w'");

/// System functions written in SQL or PL/pgSQL, leaving out the thousands
/// of built-in C and internal ones.
const SYSTEM_FUNCTIONS: &str = "\
select n.nspname, p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')'
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
join pg_catalog.pg_language l on l.oid = p.prolang
where p.prokind in ('f', 'w') and l.lanname not in ('internal', 'c')
and n.nspname in ('pg_catalog', 'information_schema')
order by 2";

const LANGUAGES: &str = "\
select '', lanname from pg_catalog.pg_language order by 2";

/// The schema's aggregates, each with its arguments: "spread(numeric)".
const AGGREGATES: &str = "\
select n.nspname, p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')'
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
where p.prokind = 'a' and n.nspname = ?
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2";

const SYSTEM_AGGREGATES: &str = "\
select n.nspname, p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')'
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
where p.prokind = 'a' and n.nspname in ('pg_catalog', 'information_schema')
order by 2";

/// The schema's operators, each with its operand types:
/// "<->(hydro.geo_point, hydro.geo_point)", "~(NONE, bigint)".
const OPERATORS: &str = concat!(
    "select n.nspname, ",
    operator_listed!(),
    "\nfrom pg_catalog.pg_operator o\n",
    "join pg_catalog.pg_namespace n on n.oid = o.oprnamespace\n",
    "where n.nspname = ? and n.nspname not in ('pg_catalog', 'information_schema')\n",
    "order by 2"
);

const SYSTEM_OPERATORS: &str = concat!(
    "select n.nspname, ",
    operator_listed!(),
    "\nfrom pg_catalog.pg_operator o\n",
    "join pg_catalog.pg_namespace n on n.oid = o.oprnamespace\n",
    "where n.nspname in ('pg_catalog', 'information_schema')\n",
    "order by 2"
);

/// Rewrite rules, without the implicit `_RETURN` rule behind every view.
const RULES: &str = "\
select n.nspname, r.rulename, c.relname from pg_catalog.pg_rewrite r
join pg_catalog.pg_class c on c.oid = r.ev_class
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = ? and r.rulename <> '_RETURN'
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2";

const DOMAINS: &str = "\
select n.nspname, t.typname from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
where n.nspname = ? and t.typtype = 'd'
order by 2";

/// The schema's own base, composite, enum, range and multirange types;
/// leaves out array types and the row types every table gets.
const DATATYPES: &str = "\
select n.nspname, t.typname from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
left join pg_catalog.pg_class c on c.oid = t.typrelid
where n.nspname = ? and t.typtype in ('b', 'c', 'e', 'r', 'm')
and t.typcategory <> 'A' and (t.typrelid = 0 or c.relkind = 'c')
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2";

/// The table named by the two parameters, schema and table.
macro_rules! table_oid {
    () => {
        "pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))"
    };
}

/// Types read like `\d`: without the schema.
const TABLE_COLUMNS: &str = concat!(
    "select a.attname, a.attname || ' (' || pg_catalog.regexp_replace(",
    "pg_catalog.format_type(a.atttypid, a.atttypmod), '^[^.()\"]+[.]', '') || ')'\n",
    "from pg_catalog.pg_attribute a\n",
    "where a.attrelid = ",
    table_oid!(),
    " and a.attnum > 0 and not a.attisdropped\n",
    "order by a.attnum"
);

/// With the NOT NULL constraints PostgreSQL 18 names.
const TABLE_CONSTRAINTS: &str = concat!(
    "select con.conname, con.conname from pg_catalog.pg_constraint con\n",
    "where con.conrelid = ",
    table_oid!(),
    "\norder by 1"
);

const TABLE_INDEXES: &str = concat!(
    "select i.relname, i.relname from pg_catalog.pg_index x\n",
    "join pg_catalog.pg_class i on i.oid = x.indexrelid\n",
    "where x.indrelid = ",
    table_oid!(),
    "\norder by 1"
);

const TABLE_RULES: &str = concat!(
    "select r.rulename, r.rulename from pg_catalog.pg_rewrite r\n",
    "where r.ev_class = ",
    table_oid!(),
    " and r.rulename <> '_RETURN'\n",
    "order by 1"
);

const TABLE_TRIGGERS: &str = concat!(
    "select t.tgname, t.tgname from pg_catalog.pg_trigger t\n",
    "where t.tgrelid = ",
    table_oid!(),
    " and not t.tgisinternal\n",
    "order by 1"
);

/// Takes the schema, table and constraint name.
const CONSTRAINT_COLUMNS: &str = concat!(
    "select a.attname, a.attname from pg_catalog.pg_constraint con\n",
    "cross join lateral pg_catalog.unnest(con.conkey) with ordinality as k(attnum, ord)\n",
    "join pg_catalog.pg_attribute a on a.attrelid = con.conrelid and a.attnum = k.attnum\n",
    "where con.conrelid = ",
    table_oid!(),
    " and con.conname = ?\n",
    "order by k.ord"
);

/// Takes the schema, table and index name. Expressions show their
/// definition.
const INDEX_COLUMNS: &str = "\
with p(schema_name, table_name, index_name) as (select ?, ?, ?)
select k.ord::text, coalesce(a.attname, pg_catalog.pg_get_indexdef(x.indexrelid, k.ord::int, true))
  || case when (x.indoption[(k.ord - 1)::int] & 1) = 1 then ' (DESC)' else ' (ASC)' end
from p, pg_catalog.pg_index x
cross join lateral pg_catalog.unnest(x.indkey::pg_catalog.int2[]) with ordinality as k(attnum, ord)
left join pg_catalog.pg_attribute a
  on a.attrelid = x.indrelid and a.attnum = k.attnum and k.attnum > 0
where x.indexrelid = pg_catalog.to_regclass(
    pg_catalog.quote_ident(p.schema_name) || '.' || pg_catalog.quote_ident(p.index_name))
  and k.ord <= x.indnkeyatts
order by k.ord";

/// What the table, its defaults and its constraints depend on, or what a
/// view's query reads, through its rules: (kind, label, schema, name).
const DEPENDS_ON: &str = concat!(
    "with t as (select ",
    table_oid!(),
    " as oid),\n",
    "own as (\n",
    "  select 'pg_catalog.pg_class'::pg_catalog.regclass as classid, t.oid as objid from t\n",
    "  union all select 'pg_catalog.pg_attrdef'::pg_catalog.regclass, d.oid\n",
    "    from pg_catalog.pg_attrdef d, t where d.adrelid = t.oid\n",
    "  union all select 'pg_catalog.pg_constraint'::pg_catalog.regclass, c.oid\n",
    "    from pg_catalog.pg_constraint c, t where c.conrelid = t.oid\n",
    "  union all select 'pg_catalog.pg_rewrite'::pg_catalog.regclass, r.oid\n",
    "    from pg_catalog.pg_rewrite r, t where r.ev_class = t.oid\n",
    "),\n",
    "refs as (\n",
    "  select distinct d.refclassid, d.refobjid from pg_catalog.pg_depend d\n",
    "  join own o on o.classid = d.classid and o.objid = d.objid\n",
    "  where d.deptype in ('n', 'a')\n",
    ")\n",
    "select kind, label, schema, name from (\n",
    "  select case c.relkind when 'v' then 'view' when 'm' then 'materialized view'\n",
    "    when 'S' then 'sequence' else 'table' end as kind,\n",
    "    n.nspname || '.' || c.relname as label, n.nspname as schema, c.relname as name\n",
    "  from refs r\n",
    "  join pg_catalog.pg_class c\n",
    "    on r.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass and c.oid = r.refobjid\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.oid <> (select oid from t) and c.relkind not in ('i', 'I')\n",
    "  union\n",
    "  select case ty.typtype when 'd' then 'domain' else 'type' end, n.nspname || '.' || ty.typname,\n",
    "    n.nspname, ty.typname\n",
    "  from refs r\n",
    "  join pg_catalog.pg_type ty\n",
    "    on r.refclassid = 'pg_catalog.pg_type'::pg_catalog.regclass and ty.oid = r.refobjid\n",
    "  join pg_catalog.pg_namespace n on n.oid = ty.typnamespace\n",
    "  union\n",
    "  select 'function', n.nspname || '.' || p.proname, n.nspname, p.proname\n",
    "  from refs r\n",
    "  join pg_catalog.pg_proc p\n",
    "    on r.refclassid = 'pg_catalog.pg_proc'::pg_catalog.regclass and p.oid = r.refobjid\n",
    "  join pg_catalog.pg_namespace n on n.oid = p.pronamespace\n",
    ") x\n",
    "order by 2"
);

/// What depends on the table: indexes, owned sequences (identity ones are
/// internal dependencies), views, other tables' foreign keys; not its TOAST
/// table. (kind, label, schema, name); indexes are not qualified.
pub const REFERENCED_BY: &str = concat!(
    "with t as (select ",
    table_oid!(),
    " as oid),\n",
    "deps as (\n",
    "  select d.classid, d.objid from pg_catalog.pg_depend d, t\n",
    "  where d.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass\n",
    "    and d.refobjid = t.oid and d.deptype in ('n', 'a', 'i')\n",
    ")\n",
    "select kind, label, schema, name from (\n",
    "  select case c.relkind when 'i' then 'index' when 'I' then 'index' when 'S' then 'sequence'\n",
    "    when 'v' then 'view' when 'm' then 'materialized view' else 'table' end as kind,\n",
    "    case when c.relkind in ('i', 'I') then c.relname else n.nspname || '.' || c.relname end as label,\n",
    "    n.nspname as schema, c.relname as name\n",
    "  from deps d\n",
    "  join pg_catalog.pg_class c\n",
    "    on d.classid = 'pg_catalog.pg_class'::pg_catalog.regclass and c.oid = d.objid\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.relkind <> 't'\n",
    "  union\n",
    "  select case c.relkind when 'm' then 'materialized view' else 'view' end,\n",
    "    n.nspname || '.' || c.relname, n.nspname, c.relname\n",
    "  from deps d\n",
    "  join pg_catalog.pg_rewrite r\n",
    "    on d.classid = 'pg_catalog.pg_rewrite'::pg_catalog.regclass and r.oid = d.objid\n",
    "  join pg_catalog.pg_class c on c.oid = r.ev_class\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.oid <> (select oid from t)\n",
    "  union\n",
    "  select 'table', n.nspname || '.' || c.relname, n.nspname, c.relname\n",
    "  from deps d\n",
    "  join pg_catalog.pg_constraint con\n",
    "    on d.classid = 'pg_catalog.pg_constraint'::pg_catalog.regclass and con.oid = d.objid\n",
    "  join pg_catalog.pg_class c on c.oid = con.conrelid\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.oid <> (select oid from t)\n",
    ") x\n",
    "order by 2"
);

#[cfg(test)]
mod tests {
    use crate::{Dialect, Expand, Folder, Node};

    #[test]
    fn server_has_the_four_top_nodes() {
        let Expand::Fixed(children) = Dialect::Postgres.expand(&Node::Server) else {
            panic!("server children are fixed");
        };
        let labels: Vec<_> = children.iter().map(|c| c.node.label()).collect();
        assert_eq!(labels, ["Databases", "Storage", "Management", "Security"]);
    }

    #[test]
    fn system_objects_carry_their_schema() {
        let object = Node::Object {
            db: "postgres".into(),
            schema: "pg_catalog".into(),
            folder: Folder::SystemTables,
            name: "pg_class".into(),
            table: String::new(),
        };
        assert_eq!(object.label(), "pg_catalog.pg_class");
        let index = Node::Object {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder: Folder::Indexes,
            name: "alerts_open".into(),
            table: "alerts".into(),
        };
        assert_eq!(index.label(), "alerts_open [hydro.alerts]");
    }
}
