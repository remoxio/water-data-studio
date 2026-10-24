//! IBM Db2 for Linux, UNIX and Windows: the object tree and its catalog
//! queries, read from the SYSCAT views.
//!
//! A connection reaches one database, so the server lists its schemas, the
//! system's (SYS*, NULLID, SQLJ) in System Schemas, then Storage (table
//! spaces and buffer pools), Management (wrappers, connections) and
//! Security (groups, roles, users). The catalog's tables, views and
//! routines are under each schema's System Tables, System Views and the
//! like. Db2 keeps names in upper case.

use crate::tree::{Catalog, Layout, Parts};
use crate::{Folder, Node, TablePart};

/// The schemas that come with the database.
macro_rules! system_schema {
    ($column:literal) => {
        concat!(
            "(",
            $column,
            " like 'SYS%' or ",
            $column,
            " in ('NULLID', 'SQLJ'))"
        )
    };
}

/// A function's signature: "NAME(DECIMAL, HYDRO.LEVEL_CM)", the lengths
/// left out but DECFLOAT's, which tell two types.
macro_rules! signature {
    () => {
        "r.routinename || '(' || coalesce((select listagg(case
        when p.typename = 'DECFLOAT' then 'DECFLOAT(' || case p.length when 8 then '16' else '34' end || ')'
        when p.typeschema = 'SYSIBM' then p.typename
        else rtrim(p.typeschema) || '.' || p.typename end, ', ')
    within group (order by p.ordinal) from syscat.routineparms p
    where p.routineschema = r.routineschema and p.specificname = r.specificname
      and p.rowtype in ('B', 'O', 'P')), '') || ')'"
    };
}

mod accounts;
pub mod completion;
pub mod ddl;
mod forms;
pub(crate) mod plan;
mod scripting;
mod table;

pub struct Db2;

const FOLDERS: [Folder; 15] = [
    Folder::Tables,
    Folder::Views,
    Folder::MaterializedViews,
    Folder::Synonyms,
    Folder::Nicknames,
    Folder::Sequences,
    Folder::Constraints,
    Folder::Indexes,
    Folder::Triggers,
    Folder::Procedures,
    Folder::Functions,
    Folder::Datatypes,
    Folder::Modules,
    Folder::Variables,
    Folder::Packages,
];

const TABLE_PARTS: [TablePart; 6] = [
    TablePart::Columns,
    TablePart::Constraints,
    TablePart::Dependencies,
    TablePart::Indexes,
    TablePart::Partitions,
    TablePart::Triggers,
];

const DEPENDENCY_PARTS: [TablePart; 4] = [
    TablePart::Columns,
    TablePart::Constraints,
    TablePart::Indexes,
    TablePart::Triggers,
];

const VIEW_PARTS: [TablePart; 3] = [
    TablePart::Columns,
    TablePart::Dependencies,
    TablePart::Triggers,
];

const DEPENDENCY_VIEW_PARTS: [TablePart; 2] = [TablePart::Columns, TablePart::Triggers];

const MATERIALIZED_VIEW_PARTS: [TablePart; 3] = [
    TablePart::Columns,
    TablePart::Dependencies,
    TablePart::Indexes,
];

const DEPENDENCY_MATERIALIZED_VIEW_PARTS: [TablePart; 2] = [TablePart::Columns, TablePart::Indexes];

impl Catalog for Db2 {
    /// After the schemas.
    fn server_nodes(&self) -> Vec<Node> {
        vec![Node::Storage, Node::Management, Node::Security]
    }

    fn databases(&self) -> &'static str {
        DATABASES
    }

    fn layout(&self) -> Layout {
        Layout::Service
    }

    fn schemas(&self) -> &'static str {
        SCHEMAS
    }

    fn folder_label(&self, folder: Folder) -> &'static str {
        match folder {
            Folder::Synonyms => "Aliases",
            Folder::Datatypes => "Types",
            Folder::Procedures => "Stored Procedures",
            Folder::MaterializedViews => "Materialized Query Tables",
            _ => folder.label(),
        }
    }

    fn system_folder(&self, folder: Folder) -> Option<Folder> {
        match folder {
            Folder::Schemas => Some(Folder::SystemSchemas),
            Folder::Tables => Some(Folder::SystemTables),
            Folder::Views => Some(Folder::SystemViews),
            Folder::Procedures => Some(Folder::SystemProcedures),
            Folder::Functions => Some(Folder::SystemFunctions),
            _ => None,
        }
    }

    fn qualifies_labels(&self) -> bool {
        false
    }

    /// Users and roles belong to the database.
    fn roles(&self, _: bool, logins: bool) -> &'static str {
        if logins { USERS } else { ROLES }
    }

    fn roles_label(&self, _in_database: bool, logins: bool) -> &'static str {
        if logins { "Users" } else { "Roles" }
    }

    fn role_members(&self, roles: bool) -> Option<&'static str> {
        Some(if roles { ROLE_ROLES } else { ROLE_USERS })
    }

    fn tablespaces(&self) -> &'static str {
        TABLESPACES
    }

    fn processes(&self) -> &'static str {
        CONNECTIONS
    }

    fn activity_nodes(&self) -> Vec<Node> {
        vec![Node::ProcessInfo, server_folder(Folder::Locks)]
    }

    fn storage_nodes(&self) -> Vec<Node> {
        vec![server_folder(Folder::BufferPools), Node::Tablespaces]
    }

    fn management_nodes(&self) -> Vec<Node> {
        vec![
            server_folder(Folder::Wrappers),
            server_folder(Folder::RemoteServers),
            Node::CurrentActivity,
        ]
    }

    fn security_nodes(&self) -> Vec<Node> {
        let mut nodes = vec![server_folder(Folder::Groups)];
        nodes.extend([false, true].map(|logins| Node::Roles { db: None, logins }));
        nodes
    }

    fn folders(&self) -> &'static [Folder] {
        &FOLDERS
    }

    fn folder_query(&self, folder: Folder) -> (&'static str, bool) {
        match folder {
            Folder::Schemas => (SCHEMAS, false),
            Folder::SystemSchemas => (SYSTEM_SCHEMAS, false),
            Folder::Tables => (TABLES, true),
            Folder::SystemTables => (SYSTEM_TABLES, false),
            Folder::Views => (VIEWS, true),
            Folder::SystemViews => (SYSTEM_VIEWS, false),
            Folder::MaterializedViews => (MATERIALIZED_VIEWS, true),
            Folder::Synonyms => (ALIASES, true),
            Folder::Nicknames => (NICKNAMES, true),
            Folder::Sequences => (SEQUENCES, true),
            Folder::Constraints => (CONSTRAINTS, true),
            Folder::Indexes => (INDEXES, true),
            Folder::Triggers => (TRIGGERS, true),
            Folder::Procedures => (PROCEDURES, true),
            Folder::SystemProcedures => (SYSTEM_PROCEDURES, false),
            Folder::Functions => (FUNCTIONS, true),
            Folder::SystemFunctions => (SYSTEM_FUNCTIONS, false),
            Folder::Datatypes => (TYPES, true),
            Folder::Modules => (MODULES, true),
            Folder::Variables => (VARIABLES, true),
            Folder::Packages => (PACKAGES, true),
            Folder::BufferPools => (BUFFER_POOLS, false),
            Folder::Wrappers => (WRAPPERS, false),
            Folder::RemoteServers => (REMOTE_SERVERS, false),
            Folder::Groups => (GROUPS, false),
            Folder::Locks => (LOCKS, false),
            _ => (NONE, false),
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
            TablePart::Triggers => Some(TABLE_TRIGGERS),
            TablePart::Partitions => Some(TABLE_PARTITIONS),
            TablePart::Rules => Some(NONE),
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

    fn routine_parameters(&self) -> Option<&'static str> {
        Some(ROUTINE_PARAMETERS)
    }

    fn constants_from(&self) -> &'static str {
        " from sysibm.sysdummy1"
    }
}

/// A folder of the database's own, not a schema's.
fn server_folder(folder: Folder) -> Node {
    Node::Folder {
        db: String::new(),
        schema: String::new(),
        folder,
    }
}

/// Nothing; for folders Db2 does not have.
const NONE: &str = "select '', '' from sysibm.sysdummy1 where 1 = 0";

/// One row: the server's description of itself. No parameters.
pub const VERSION: &str = "select service_level from sysibmadm.env_inst_info";

/// The database the connection reaches, by the name it was reached with.
const DATABASES: &str = "select current server, '1' from sysibm.sysdummy1";

const SCHEMAS: &str = concat!(
    "select rtrim(schemaname) from syscat.schemata where not ",
    system_schema!("schemaname"),
    " order by 1"
);

const SYSTEM_SCHEMAS: &str = concat!(
    "select rtrim(schemaname) from syscat.schemata where ",
    system_schema!("schemaname"),
    " order by 1"
);

/// Who has authorities on the database or privileges on its objects.
const USERS: &str = "\
select rtrim(grantee) from syscat.dbauth where granteetype = 'U'
union select rtrim(grantee) from syscat.tabauth where granteetype = 'U'
union select rtrim(grantee) from syscat.roleauth where granteetype = 'U'
order by 1";

const ROLES: &str = "select rtrim(rolename) from syscat.roles order by 1";

const GROUPS: &str = "\
select null, rtrim(grantee) from syscat.dbauth where granteetype = 'G'
union select null, rtrim(grantee) from syscat.tabauth where granteetype = 'G'
union select null, rtrim(grantee) from syscat.roleauth where granteetype = 'G'
order by 2";

/// The roles, or users and groups, a role is granted to. Takes the role.
const ROLE_ROLES: &str = "\
select rtrim(grantee) from syscat.roleauth where rolename = ? and granteetype = 'R' order by 1";

const ROLE_USERS: &str = "\
select rtrim(grantee) from syscat.roleauth where rolename = ? and granteetype in ('U', 'G') order by 1";

const TABLESPACES: &str = "select tbspace from syscat.tablespaces order by 1";

const BUFFER_POOLS: &str = "select null, bpname from syscat.bufferpools order by 2";

const WRAPPERS: &str = "select null, wrapname from syscat.wrappers order by 2";

/// The federated servers nicknames reach.
const REMOTE_SERVERS: &str = "select null, servername from syscat.servers order by 2";

/// The connections, as "handle - user (application)", by their handle as
/// FORCE APPLICATION takes it.
const CONNECTIONS: &str = "\
select varchar(application_handle), application_handle || ' - ' || coalesce(session_auth_id, '')
  || ' (' || coalesce(application_name, '') || ')'
from table(mon_get_connection(null, -2))
order by application_handle";

/// The tables connections hold locks on, as "handle - user: table (mode)".
const LOCKS: &str = "\
select null, varchar(l.application_handle) || ' - ' || coalesce(c.session_auth_id, '') || ': '
  || rtrim(t.tabschema) || '.' || t.tabname || ' (' || case rtrim(l.lock_mode)
    when 'IN' then 'Intent None' when 'IS' then 'Intent Share' when 'IX' then 'Intent Exclusive'
    when 'S' then 'Share' when 'SIX' then 'Share with Intent Exclusive' when 'U' then 'Update'
    when 'X' then 'Exclusive' when 'Z' then 'Super Exclusive' else rtrim(l.lock_mode) end || ')'
from table(mon_get_locks(null, -2)) l
join syscat.tables t on t.tbspaceid = l.tbsp_id and t.tableid = l.tab_file_id
left join table(mon_get_connection(null, -2)) c on c.application_handle = l.application_handle
where l.lock_object_type = 'TABLE'
order by l.application_handle, t.tabschema, t.tabname";

/// A schema's tables: regular, typed, created temporary ones; not the
/// hierarchy tables Db2 keeps typed tables in.
const TABLES: &str = "\
select rtrim(tabschema), tabname from syscat.tables
where tabschema = ? and type in ('T', 'U', 'G', 'L')
order by 2";

/// The catalog's tables.
const SYSTEM_TABLES: &str = concat!(
    "select rtrim(tabschema), tabname from syscat.tables where type = 'T' and ",
    system_schema!("tabschema"),
    " order by 1, 2"
);

const VIEWS: &str = "\
select rtrim(tabschema), tabname from syscat.tables
where tabschema = ? and type in ('V', 'W')
order by 2";

/// The catalog's views: SYSCAT's, SYSSTAT's, SYSIBMADM's.
const SYSTEM_VIEWS: &str = concat!(
    "select rtrim(tabschema), tabname from syscat.tables where type in ('V', 'W') and ",
    system_schema!("tabschema"),
    " order by 1, 2"
);

/// Materialized query tables, and staging tables of theirs.
const MATERIALIZED_VIEWS: &str = "\
select rtrim(tabschema), tabname from syscat.tables
where tabschema = ? and type = 'S'
order by 2";

/// Aliases of tables and views, of sequences and of modules.
const ALIASES: &str = "\
with p(s) as (values (cast(? as varchar(128))))
select rtrim(tabschema), tabname from syscat.tables, p where tabschema = p.s and type = 'A'
union
select rtrim(seqschema), seqname from syscat.sequences, p where seqschema = p.s and seqtype = 'A'
union
select rtrim(moduleschema), modulename from syscat.modules, p where moduleschema = p.s and moduletype = 'A'
order by 2";

const NICKNAMES: &str = "\
select rtrim(tabschema), tabname from syscat.tables
where tabschema = ? and type = 'N'
order by 2";

/// Identity columns' sequences are their tables'.
const SEQUENCES: &str = "\
select rtrim(seqschema), seqname from syscat.sequences
where seqschema = ? and seqtype = 'S'
order by 2";

/// Keys, checks and functional dependencies; the NOT NULL a column has is
/// the column's. Not the checks Db2 makes for a generated column or a
/// business-time period.
macro_rules! own_constraint {
    () => {
        "k.type in ('P', 'U', 'F', 'K', 'I')
  and k.constname not like 'DB2\\_GENERATED\\_%' escape '\\'
  and not exists (select 1 from syscat.checks c where c.tabschema = k.tabschema
    and c.tabname = k.tabname and c.constname = k.constname and c.type = 'S')"
    };
}

const CONSTRAINTS: &str = concat!(
    "select rtrim(k.tabschema), k.constname, k.tabname from syscat.tabconst k
where k.tabschema = ? and ",
    own_constraint!(),
    "
order by 2, 3"
);

/// An index's schema is its own, whatever its table's.
const INDEXES: &str = "\
select rtrim(indschema), indname, tabname from syscat.indexes
where indschema = ?
order by 2, 3";

const TRIGGERS: &str = "\
select rtrim(trigschema), trigname, tabname from syscat.triggers
where trigschema = ?
order by 2";

/// Procedures; overloaded ones by their number of parameters.
const PROCEDURES: &str = "\
select rtrim(routineschema), routinename from syscat.routines
where routineschema = ? and routinetype = 'P' and routinemodulename is null
order by 2";

const SYSTEM_PROCEDURES: &str = concat!(
    "select distinct rtrim(routineschema), routinename from syscat.routines
where routinetype = 'P' and routinemodulename is null and ",
    system_schema!("routineschema"),
    " order by 1, 2"
);

/// The functions written by hand: SQL, external and sourced ones; not
/// those Db2 makes for types.
const FUNCTIONS: &str = concat!(
    "select rtrim(r.routineschema), ",
    signature!(),
    "
from syscat.routines r
where r.routineschema = ? and r.routinetype = 'F' and r.origin in ('E', 'Q', 'U', 'R')
  and r.routinemodulename is null
order by 2"
);

const SYSTEM_FUNCTIONS: &str = concat!(
    "select rtrim(r.routineschema), ",
    signature!(),
    "
from syscat.routines r
where r.routinetype = 'F' and r.routinemodulename is null and ",
    system_schema!("r.routineschema"),
    " order by 1, 2"
);

/// Distinct, structured, array, row and cursor types.
const TYPES: &str = "\
select rtrim(typeschema), typename from syscat.datatypes
where typeschema = ? and metatype in ('T', 'R', 'A', 'L', 'F', 'C') and typemodulename is null
order by 2";

const MODULES: &str = "\
select rtrim(moduleschema), modulename from syscat.modules
where moduleschema = ? and moduletype = 'M'
order by 2";

const VARIABLES: &str = "\
select rtrim(varschema), varname from syscat.variables
where varschema = ? and varmodulename is null
order by 2";

/// The bound packages: those of SQL routines too.
const PACKAGES: &str = "\
select rtrim(pkgschema), pkgname from syscat.packages
where pkgschema = ?
order by 2";

/// A column as "NAME (TYPE)", with its length, or precision and scale.
const TABLE_COLUMNS: &str = "\
select colname, colname || ' (' || typename ||
  case when typename in ('VARCHAR', 'CHARACTER', 'VARGRAPHIC', 'GRAPHIC', 'BINARY', 'VARBINARY',
      'CLOB', 'BLOB', 'DBCLOB') then '(' || length || ')'
    when typename = 'DECIMAL' then '(' || length || ',' || scale || ')'
    else '' end || ')'
from syscat.columns
where tabschema = ? and tabname = ?
order by colno";

const TABLE_CONSTRAINTS: &str = concat!(
    "select k.constname, k.constname from syscat.tabconst k
where k.tabschema = ? and k.tabname = ? and ",
    own_constraint!(),
    "
order by 1"
);

const TABLE_INDEXES: &str = "\
select indname, indname from syscat.indexes
where tabschema = ? and tabname = ?
order by 1";

const TABLE_TRIGGERS: &str = "\
select trigname, trigname from syscat.triggers
where tabschema = ? and tabname = ?
order by 1";

/// A range-partitioned table's partitions, in order; none for others.
const TABLE_PARTITIONS: &str = "\
select d.datapartitionname, d.datapartitionname from syscat.datapartitions d
where d.tabschema = ? and d.tabname = ?
  and exists (select 1 from syscat.datapartitionexpression e
    where e.tabschema = d.tabschema and e.tabname = d.tabname)
order by d.seqno";

/// Takes the schema, table and constraint: a key's columns, or a check's.
const CONSTRAINT_COLUMNS: &str = "\
with p(s, t, c) as (values (cast(? as varchar(128)), cast(? as varchar(128)), cast(? as varchar(128))))
select k.colname, k.colname from syscat.keycoluse k, p
where k.tabschema = p.s and k.tabname = p.t and k.constname = p.c
union all
select u.colname, u.colname from syscat.colchecks u, p
where u.tabschema = p.s and u.tabname = p.t and u.constname = p.c";

/// Takes the schema, table and index: its key columns, then those it
/// includes.
const INDEX_COLUMNS: &str = "\
select varchar(u.colseq), u.colname || ' (' ||
  case u.colorder when 'D' then 'DESC' when 'I' then 'INCLUDE' when 'R' then 'RANDOM' else 'ASC' end || ')'
from syscat.indexcoluse u
join syscat.indexes i on i.indschema = u.indschema and i.indname = u.indname
where i.tabschema = ? and i.tabname = ? and i.indname = ?
order by u.colseq";

/// A procedure's or function's parameters as "NAME (TYPE)", OUT and INOUT
/// ones with their mode; a function's result as RETURN. Takes the schema
/// and the routine as the tree names it.
const ROUTINE_PARAMETERS: &str = concat!(
    "with p(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(2000))))
select coalesce(m.parmname, 'RETURN'), coalesce(m.parmname, 'RETURN') || ' (' ||
  case m.rowtype when 'O' then 'OUT ' when 'B' then 'INOUT ' else '' end || m.typename || ')'
from syscat.routines r
join p on r.routineschema = p.s and (r.routinename = p.n or ",
    signature!(),
    " = p.n)
join syscat.routineparms m on m.routineschema = r.routineschema and m.specificname = r.specificname
where r.routinemodulename is null
order by case when m.rowtype in ('C', 'R') then 1 else 0 end, m.ordinal"
);

/// What the table or view uses: other tables through foreign keys, and the
/// tables, views and routines a view, MQT or trigger is made of.
/// (kind, label, schema, name).
const DEPENDS_ON: &str = "\
with t(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(128))))
select kind, label, schema_name, name from (
  select 'table' kind, case when r.reftabschema = t.s then r.reftabname
      else rtrim(r.reftabschema) || '.' || r.reftabname end label,
    rtrim(r.reftabschema) schema_name, r.reftabname name
  from syscat.references r, t
  where r.tabschema = t.s and r.tabname = t.n and not (r.reftabschema = t.s and r.reftabname = t.n)
  union
  select case d.btype when 'V' then 'view' when 'S' then 'materialized view' when 'F' then 'function'
      when 'A' then 'alias' when 'N' then 'nickname' when 'W' then 'view' else 'table' end,
    case when d.bschema = t.s then d.bname else rtrim(d.bschema) || '.' || d.bname end,
    rtrim(d.bschema), d.bname
  from syscat.tabdep d, t
  where d.tabschema = t.s and d.tabname = t.n and d.btype in ('T', 'V', 'S', 'A', 'N', 'U', 'W', 'G')
    and not (d.bschema = t.s and d.bname = t.n)
) x
order by label";

/// What uses the table or view: its indexes and triggers, other tables'
/// foreign keys, and the views, MQTs and routines made of it. Labelled as
/// [`DEPENDS_ON`] labels them; indexes and triggers by their name.
const REFERENCED_BY: &str = "\
with t(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(128))))
select kind, label, schema_name, name from (
  select 'index' kind, i.indname label, rtrim(i.indschema) schema_name, i.indname name
  from syscat.indexes i, t where i.tabschema = t.s and i.tabname = t.n
  union
  select 'trigger', g.trigname, rtrim(g.trigschema), g.trigname
  from syscat.triggers g, t where g.tabschema = t.s and g.tabname = t.n
  union
  select 'table', case when r.tabschema = t.s then r.tabname else rtrim(r.tabschema) || '.' || r.tabname end,
    rtrim(r.tabschema), r.tabname
  from syscat.references r, t
  where r.reftabschema = t.s and r.reftabname = t.n and not (r.tabschema = t.s and r.tabname = t.n)
  union
  select case d.dtype when 'V' then 'view' when 'S' then 'materialized view' when 'A' then 'alias'
      when 'W' then 'view' else 'table' end,
    case when d.tabschema = t.s then d.tabname else rtrim(d.tabschema) || '.' || d.tabname end,
    rtrim(d.tabschema), d.tabname
  from syscat.tabdep d, t
  where d.bschema = t.s and d.bname = t.n and d.dtype in ('V', 'S', 'A', 'W')
    and not (d.tabschema = t.s and d.tabname = t.n)
  union
  select case r.routinetype when 'P' then 'procedure' else 'function' end,
    case when r.routineschema = t.s then r.routinename
      else rtrim(r.routineschema) || '.' || r.routinename end,
    rtrim(r.routineschema), r.routinename
  from syscat.routinedep d
  join syscat.routines r on r.routineschema = d.routineschema and r.specificname = d.specificname, t
  where d.bschema = t.s and d.bname = t.n and d.btype in ('T', 'V', 'S')
) x
order by case kind when 'index' then 0 else 1 end, label";

/// Data Compare's tables and views: (schema, name). No parameters.
pub const DATA_TABLES: &str = concat!(
    "select rtrim(tabschema), tabname from syscat.tables where type in ('T', 'U', 'G', 'S', 'V', 'W', 'N')
and not ",
    system_schema!("tabschema"),
    " order by 1, 2"
);

/// A table's columns for Data Compare: (name, type, its place in the primary
/// key, '1' when generated always, '1' when read as hexadecimal). Takes the
/// schema and the table.
pub const DATA_COLUMNS: &str = "\
select colname, typename, keyseq,
  case when generated = 'A' then '1' else '0' end,
  case when typename in ('BLOB', 'BINARY', 'VARBINARY') or (codepage = 0
    and typename in ('CHARACTER', 'VARCHAR', 'LONG VARCHAR')) then '1' else '0' end
from syscat.columns
where tabschema = ? and tabname = ? and hidden <> 'I'
order by colno";
