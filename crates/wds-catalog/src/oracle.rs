//! Oracle: the object tree and its catalog queries.
//!
//! Server: Schemas, Storage (tablespaces), Management (sessions) and
//! Security (users and roles). A connection reaches one database, by its
//! service name, so the server lists its schemas, which are its users; the
//! system's are in System Schemas. What Oracle makes for its own features,
//! such as queues' and vector indexes' tables, is in System Tables and
//! System Views. Oracle keeps names in upper case.

use crate::tree::{Catalog, Layout, Parts};
use crate::{Folder, Node, TablePart};

mod accounts;
mod admin;
pub mod completion;
pub mod ddl;
mod debug;
mod fields;
mod forms;
pub(crate) mod plan;
mod routine;
mod scripting;
mod sequence;
mod synonym;
mod table;

pub struct Oracle;

const FOLDERS: [Folder; 15] = [
    Folder::Tables,
    Folder::Views,
    Folder::MaterializedViews,
    Folder::Synonyms,
    Folder::Sequences,
    Folder::Constraints,
    Folder::Indexes,
    Folder::Triggers,
    Folder::Packages,
    Folder::Procedures,
    Folder::Functions,
    Folder::Datatypes,
    Folder::Domains,
    Folder::Operators,
    Folder::DatabaseLinks,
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

impl Catalog for Oracle {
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
            Folder::Datatypes => "Types",
            _ => folder.label(),
        }
    }

    fn system_folder(&self, folder: Folder) -> Option<Folder> {
        match folder {
            Folder::Schemas => Some(Folder::SystemSchemas),
            Folder::Tables => Some(Folder::SystemTables),
            Folder::Views => Some(Folder::SystemViews),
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

    fn tablespaces(&self) -> &'static str {
        TABLESPACES
    }

    fn processes(&self) -> &'static str {
        SESSIONS
    }

    fn storage_nodes(&self) -> Vec<Node> {
        let mut nodes = vec![Node::Tablespaces];
        nodes.extend([Folder::Datafiles, Folder::Directories, Folder::RedoLogs].map(server_folder));
        nodes
    }

    fn management_nodes(&self) -> Vec<Node> {
        vec![server_folder(Folder::Jobs), Node::CurrentActivity]
    }

    fn activity_nodes(&self) -> Vec<Node> {
        vec![Node::ProcessInfo, server_folder(Folder::Locks)]
    }

    fn security_nodes(&self) -> Vec<Node> {
        let mut nodes: Vec<Node> = [false, true]
            .map(|logins| Node::Roles { db: None, logins })
            .into();
        nodes.push(server_folder(Folder::Profiles));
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
            Folder::SystemTables => (SYSTEM_TABLES, true),
            Folder::Views => (VIEWS, true),
            Folder::SystemViews => (SYSTEM_VIEWS, true),
            Folder::DatabaseLinks => (DATABASE_LINKS, true),
            Folder::Datafiles => (DATAFILES, false),
            Folder::Directories => (DIRECTORIES, false),
            Folder::RedoLogs => (REDO_LOGS, false),
            Folder::Profiles => (PROFILES, false),
            Folder::Jobs => (JOBS, false),
            Folder::Locks => (LOCKS, false),
            Folder::MaterializedViews => (MATERIALIZED_VIEWS, true),
            Folder::Indexes => (INDEXES, true),
            Folder::Constraints => (CONSTRAINTS, true),
            Folder::Triggers => (TRIGGERS, true),
            Folder::Sequences => (SEQUENCES, true),
            Folder::Synonyms => (SYNONYMS, true),
            Folder::Procedures => (PROCEDURES, true),
            Folder::Functions => (FUNCTIONS, true),
            Folder::Packages => (PACKAGES, true),
            Folder::Datatypes => (TYPES, true),
            Folder::Domains => (DOMAINS, true),
            Folder::Operators => (OPERATORS, true),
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
            TablePart::Rules => Some(NONE),
            TablePart::Partitions => Some(TABLE_PARTITIONS),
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

    fn role_members(&self, roles: bool) -> Option<&'static str> {
        Some(if roles { ROLE_ROLES } else { ROLE_USERS })
    }

    fn routine_parameters(&self) -> Option<&'static str> {
        Some(ROUTINE_PARAMETERS)
    }

    fn package_members(&self) -> Option<&'static str> {
        Some(PACKAGE_MEMBERS)
    }

    fn member_parameters(&self) -> Option<&'static str> {
        Some(MEMBER_PARAMETERS)
    }

    fn constants_from(&self) -> &'static str {
        " from dual"
    }
}

/// A folder of the server's: it runs in the registered database.
fn server_folder(folder: Folder) -> Node {
    Node::Folder {
        db: String::new(),
        schema: String::new(),
        folder,
    }
}

/// The database's data and temporary files.
const DATAFILES: &str = "\
select null, file_name from dba_data_files
union all
select null, file_name from dba_temp_files
order by 2";

const DIRECTORIES: &str = "select null, directory_name from all_directories order by 2";

/// One per group: its number, size and state.
const REDO_LOGS: &str = "\
select null, 'Group ' || group# || ' (' || round(bytes / 1048576) || ' MB, ' || status || ')'
from v$log
order by group#";

const PROFILES: &str = "select distinct null, profile from dba_profiles order by 2";

/// The scheduler's jobs, with their owner.
const JOBS: &str = "select owner, job_name from all_scheduler_jobs order by 1, 2";

/// The objects sessions lock: "sid - user: object (mode)".
const LOCKS: &str = "\
select null, s.sid || ' - ' || nvl(s.username, s.program) || ': ' || o.owner || '.' || o.object_name
  || ' (' || decode(l.locked_mode, 1, 'Null', 2, 'Row Share', 3, 'Row Exclusive', 4, 'Share',
    5, 'Share Row Exclusive', 6, 'Exclusive', 'None') || ')'
from v$locked_object l
join all_objects o on o.object_id = l.object_id
join v$session s on s.sid = l.session_id
order by s.sid, o.owner, o.object_name";

/// Nothing; for folders Oracle does not have.
const NONE: &str = "select '', '' from dual where 1 = 0";

/// One row: the server's description of itself. No parameters.
pub const VERSION: &str = "select banner_full from v$version";

/// DBMS_OUTPUT's buffer, without a limit.
pub const SERVER_OUTPUT_ON: &str = "begin dbms_output.enable(null); end;";
pub const SERVER_OUTPUT_OFF: &str = "begin dbms_output.disable; end;";

/// One row: the lines DBMS_OUTPUT holds, taken from it; NULL for none.
pub const SERVER_OUTPUT: &str = "\
with function server_output return clob is
  line varchar2(32767);
  status integer;
  lines clob;
begin
  loop
    dbms_output.get_line(line, status);
    exit when status <> 0;
    lines := lines || line || chr(10);
  end loop;
  return rtrim(lines, chr(10));
end;
select server_output() from dual";

/// Data Compare's tables and views: (schema, name). No parameters.
pub const DATA_TABLES: &str = "\
select distinct o.owner, o.object_name from all_objects o
join all_users u on u.username = o.owner
where u.oracle_maintained = 'N' and o.object_type in ('TABLE', 'VIEW', 'MATERIALIZED VIEW')
and o.object_name not like 'BIN$%'
order by 1, 2";

/// A table's columns for Data Compare: (name, type, its place in the primary
/// key, '1' when virtual or an identity always generated, '1' when read as
/// hexadecimal). Takes the schema and the table.
pub const DATA_COLUMNS: &str = "\
select c.column_name, c.data_type,
  (select cc.position from all_cons_columns cc
   join all_constraints k on k.owner = cc.owner and k.constraint_name = cc.constraint_name
   where k.constraint_type = 'P' and k.owner = c.owner and k.table_name = c.table_name
     and cc.column_name = c.column_name),
  case when c.virtual_column = 'YES' or exists (select 1 from all_tab_identity_cols i
    where i.owner = c.owner and i.table_name = c.table_name and i.column_name = c.column_name
      and i.generation_type = 'ALWAYS') then '1' else '0' end,
  case when c.data_type in ('RAW', 'LONG RAW') then '1' else '0' end
from all_tab_cols c
where c.owner = ? and c.table_name = ? and c.hidden_column = 'NO'
order by c.column_id";

/// The database the connection reaches, by its service name.
const DATABASES: &str = "select sys_context('USERENV', 'SERVICE_NAME'), '1' from dual";

const SCHEMAS: &str = "select username from all_users where oracle_maintained = 'N' order by 1";

const SYSTEM_SCHEMAS: &str = "\
select username from all_users where oracle_maintained = 'Y' order by 1";

const USERS: &str = "select username from all_users order by 1";

const ROLES: &str = "select role from dba_roles order by 1";

/// The roles, or users, a role is granted to. Takes the role.
const ROLE_ROLES: &str = "\
select grantee from dba_role_privs
where granted_role = ? and grantee in (select role from dba_roles)
order by 1";

const ROLE_USERS: &str = "\
select grantee from dba_role_privs
where granted_role = ? and grantee in (select username from dba_users)
order by 1";

const TABLESPACES: &str = "select tablespace_name from user_tablespaces order by 1";

/// Sessions as "sid - user", by "sid,serial#" as ALTER SYSTEM KILL SESSION
/// takes them; background ones show their program.
const SESSIONS: &str = "\
select s.sid || ',' || s.serial#, s.sid || ' - ' || nvl(s.username, s.program)
from v$session s
order by s.sid";

/// Whether the table or view named by the two columns is one Oracle makes
/// for a feature of its own: queues, data mining models, materialized view
/// logs, vector and text indexes, SQL assertions; nested tables' storage.
macro_rules! internal {
    ($owner:literal, $name:literal) => {
        concat!(
            "(",
            $name,
            " like 'AQ$%' or ",
            $name,
            " like 'DM$%' or ",
            $name,
            " like 'MLOG$%' or ",
            $name,
            " like 'RUPD$%' or ",
            $name,
            " like 'VECTOR$%' or ",
            $name,
            " like 'ORA$%' or ",
            $name,
            " like 'DR$%' or ",
            $name,
            " like 'SYS_IOT_OVER%' or exists (select 1 from all_queue_tables q where q.owner = ",
            $owner,
            " and q.queue_table = ",
            $name,
            ") or exists (select 1 from all_nested_tables n where n.owner = ",
            $owner,
            " and n.table_name = ",
            $name,
            "))"
        )
    };
}

/// A schema's tables but materialized views' own, which are listed as
/// those, nested tables' storage, which is read through its column, and
/// the dropped ones in the recycle bin.
macro_rules! tables {
    ($internal:literal) => {
        concat!(
            "select t.owner, t.table_name from all_tables t
where t.owner = ? and t.secondary = 'N' and t.dropped = 'NO' and t.nested = 'NO'
and (t.iot_type is null or t.iot_type = 'IOT')
and not exists (select 1 from all_mviews m where m.owner = t.owner and m.mview_name = t.table_name)
and ", $internal, " ", internal!("t.owner", "t.table_name"), "
order by 2"
        )
    };
}

const TABLES: &str = tables!("not");
const SYSTEM_TABLES: &str = tables!("");

const VIEWS: &str = concat!(
    "select v.owner, v.view_name from all_views v where v.owner = ? and not ",
    internal!("v.owner", "v.view_name"),
    "\norder by 2"
);

const SYSTEM_VIEWS: &str = concat!(
    "select v.owner, v.view_name from all_views v where v.owner = ? and ",
    internal!("v.owner", "v.view_name"),
    "\norder by 2"
);

const MATERIALIZED_VIEWS: &str = "\
select owner, mview_name from all_mviews where owner = ? order by 2";

/// Those of the system's tables are theirs.
const INDEXES: &str = concat!(
    "select i.owner, i.index_name, i.table_name from all_indexes i
where i.owner = ? and i.index_type <> 'LOB' and i.index_name not like 'BIN$%' and not ",
    internal!("i.table_owner", "i.table_name"),
    "\norder by 2, 3"
);

/// The NOT NULL checks are left out: the columns tell them.
const CONSTRAINTS: &str = concat!(
    "select c.owner, c.constraint_name, c.table_name from all_constraints c
where c.owner = ? and c.constraint_type in ('P', 'U', 'R', 'C') and c.table_name not like 'BIN$%'
and not (c.constraint_type = 'C' and c.search_condition_vc like '% IS NOT NULL') and not ",
    internal!("c.owner", "c.table_name"),
    "\norder by 2, 3"
);

/// A schema's or the database's triggers have no table.
const TRIGGERS: &str = "\
select owner, trigger_name, table_name from all_triggers
where owner = ? and trigger_name not like 'BIN$%'
order by 2";

/// Identity columns' sequences are their tables'.
const SEQUENCES: &str = "\
select sequence_owner, sequence_name from all_sequences
where sequence_owner = ? and sequence_name not like 'ISEQ$$\\_%' escape '\\'
order by 2";

const SYNONYMS: &str = "\
select owner, synonym_name from all_synonyms where owner = ? order by 2";

macro_rules! objects {
    ($kind:literal) => {
        concat!(
            "select owner, object_name from all_objects\n",
            "where owner = ? and object_type = '",
            $kind,
            "'\norder by 2"
        )
    };
}

const PROCEDURES: &str = objects!("PROCEDURE");
const FUNCTIONS: &str = objects!("FUNCTION");
const PACKAGES: &str = objects!("PACKAGE");
const OPERATORS: &str = objects!("OPERATOR");

/// Domains of other schemas show only with privileges on them; one's own
/// always.
const DOMAINS: &str = "\
with function dba_domains_of(o varchar2) return clob is
  r clob;
begin
  execute immediate 'select json_arrayagg(name order by name returning clob)
    from dba_domains where owner = :o' into r using o;
  return r;
exception
  when others then return null;
end;
s as (select ? owner from dual)
select s.owner, j.name from s,
  json_table(dba_domains_of(s.owner), '$[*]' columns (name varchar2(128) path '$')) j
union
select o.owner, o.object_name from (
  select owner, object_name, object_type from all_objects
  union
  select user, object_name, object_type from user_objects
) o, s
where o.owner = s.owner and o.object_type = 'DOMAIN'
order by 2";

/// The links a schema owns, or PUBLIC.
const DATABASE_LINKS: &str = "\
select owner, db_link from all_db_links where owner = ? order by 2";

const TYPES: &str = "\
select owner, type_name from all_types where owner = ? order by 2";

/// A column as "NAME (TYPE)", with its length, or precision and scale.
const TABLE_COLUMNS: &str = "\
select c.column_name, c.column_name || ' (' || c.data_type ||
  case when c.data_type in ('VARCHAR2', 'NVARCHAR2', 'CHAR', 'NCHAR') then '(' || c.char_length || ')'
    when c.data_type = 'RAW' then '(' || c.data_length || ')'
    when c.data_type = 'NUMBER' and c.data_precision is not null then
      '(' || c.data_precision || case when c.data_scale > 0 then ',' || c.data_scale end || ')'
  end || ')'
from all_tab_columns c
where c.owner = ? and c.table_name = ?
order by c.column_id";

const TABLE_CONSTRAINTS: &str = "\
select constraint_name, constraint_name from all_constraints
where owner = ? and table_name = ? and constraint_type in ('P', 'U', 'R', 'C')
and not (constraint_type = 'C' and search_condition_vc like '% IS NOT NULL')
order by 1";

const TABLE_INDEXES: &str = "\
select index_name, index_name from all_indexes
where table_owner = ? and table_name = ? and index_type <> 'LOB'
order by 1";

const TABLE_TRIGGERS: &str = "\
select trigger_name, trigger_name from all_triggers
where table_owner = ? and table_name = ?
order by 1";

/// A parameter as "NAME (TYPE)", OUT and IN OUT ones with their mode; a
/// function's result as RETURN.
macro_rules! parameters {
    ($routine:literal) => {
        concat!(
            "select nvl(argument_name, 'RETURN'), nvl(argument_name, 'RETURN') || ' (' ||
  case when argument_name is null or in_out = 'IN' then '' when in_out = 'OUT' then 'OUT '
    else 'IN OUT ' end || nvl(type_name, data_type) || ')'
from all_arguments
where owner = ? and ",
            $routine,
            " and data_level = 0 and data_type is not null
order by position"
        )
    };
}

/// Takes the schema and the routine.
const ROUTINE_PARAMETERS: &str = parameters!("object_name = ? and package_name is null");

/// Takes the schema, the package, the member and its overload, empty for
/// none.
const MEMBER_PARAMETERS: &str =
    parameters!("package_name = ? and object_name = ? and nvl(overload, ' ') = nvl(?, ' ')");

/// What a package's specification declares: (name, overload, "1" for a
/// function, which has a result). Takes the schema and the package.
const PACKAGE_MEMBERS: &str = "\
select p.procedure_name, p.overload,
  case when exists (select 1 from all_arguments a
    where a.owner = p.owner and a.package_name = p.object_name and a.object_name = p.procedure_name
      and nvl(a.overload, ' ') = nvl(p.overload, ' ') and a.position = 0 and a.data_level = 0)
  then '1' else '0' end
from all_procedures p
where p.owner = ? and p.object_name = ? and p.procedure_name is not null
order by p.procedure_name, p.overload";

/// A table's partitions in order, with how many subpartitions each has.
const TABLE_PARTITIONS: &str = "\
select partition_name, partition_name ||
  case when subpartition_count > 0 then ' (' || subpartition_count || ' subpartitions)' end
from all_tab_partitions
where table_owner = ? and table_name = ?
order by partition_position";

/// Takes the schema, table and constraint name.
const CONSTRAINT_COLUMNS: &str = "\
select column_name, column_name from all_cons_columns
where owner = ? and table_name = ? and constraint_name = ?
order by position";

/// Takes the schema, table and index name. An expression shows the name
/// Oracle gives its column.
const INDEX_COLUMNS: &str = "\
select to_char(column_position), column_name || ' (' || descend || ')'
from all_ind_columns
where index_owner = ? and table_name = ? and index_name = ?
order by column_position";

/// What the table or view uses: other tables through foreign keys, and
/// whatever Oracle records it depending on but its own system's objects.
/// (kind, label, schema, name).
const DEPENDS_ON: &str = "\
with t as (select ? s, ? n from dual)
select kind, label, schema_name, name from (
  select 'table' kind, case when r.owner = t.s then r.table_name else r.owner || '.' || r.table_name end label,
    r.owner schema_name, r.table_name name
  from all_constraints c
  join all_constraints r on r.owner = c.r_owner and r.constraint_name = c.r_constraint_name
  join t on c.owner = t.s and c.table_name = t.n
  where c.constraint_type = 'R' and not (r.owner = t.s and r.table_name = t.n)
  union
  select lower(d.referenced_type),
    case when d.referenced_owner = t.s then d.referenced_name
      else d.referenced_owner || '.' || d.referenced_name end,
    d.referenced_owner, d.referenced_name
  from all_dependencies d
  join t on d.owner = t.s and d.name = t.n
  where d.referenced_owner not in ('SYS', 'PUBLIC') and d.referenced_type <> 'NON-EXISTENT'
    and not (d.referenced_owner = t.s and d.referenced_name = t.n)
)
order by label";

/// What uses the table or view: its indexes and triggers, other tables'
/// foreign keys, and what Oracle records depending on it. Labelled as
/// [`DEPENDS_ON`] labels them; indexes and triggers by their name.
const REFERENCED_BY: &str = "\
with t as (select ? s, ? n from dual)
select kind, label, schema_name, name from (
  select 'index' kind, i.index_name label, i.owner schema_name, i.index_name name
  from all_indexes i join t on i.table_owner = t.s and i.table_name = t.n
  where i.index_type <> 'LOB'
  union
  select 'trigger', g.trigger_name, g.owner, g.trigger_name
  from all_triggers g join t on g.table_owner = t.s and g.table_name = t.n
  union
  select 'table', case when c.owner = t.s then c.table_name else c.owner || '.' || c.table_name end,
    c.owner, c.table_name
  from all_constraints c
  join all_constraints p on p.owner = c.r_owner and p.constraint_name = c.r_constraint_name
  join t on p.owner = t.s and p.table_name = t.n
  where c.constraint_type = 'R' and not (c.owner = t.s and c.table_name = t.n)
  union
  select lower(d.type), case when d.owner = t.s then d.name else d.owner || '.' || d.name end,
    d.owner, d.name
  from all_dependencies d
  join t on d.referenced_owner = t.s and d.referenced_name = t.n
  where d.type not in ('TRIGGER') and not (d.owner = t.s and d.name = t.n)
)
order by case kind when 'index' then 0 else 1 end, label";
