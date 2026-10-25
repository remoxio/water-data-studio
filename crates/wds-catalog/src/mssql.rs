//! SQL Server: the object tree and its catalog queries. The server has
//! Databases, Management and Security (logins and server roles); a database
//! has its folders, each listing the objects of every schema, its users,
//! roles and schemas among them.

use crate::tree::{Catalog, Layout, Parts};
use crate::{Folder, Node, TablePart};

mod accounts;
mod admin;
mod alter;
mod bound;
pub use accounts::DATABASE_ACCOUNTS;
pub mod completion;
mod database;
mod datatype;
pub mod ddl;
mod debug;
mod fields;
mod forms;
pub(crate) mod plan;
mod routine;
pub mod script;
mod scripting;
mod sequence;
mod server;
mod synonym;
pub mod table;
mod trigger;

const FOLDERS: [Folder; 21] = [
    Folder::Tables,
    Folder::Views,
    Folder::Synonyms,
    Folder::Sequences,
    Folder::Constraints,
    Folder::Indexes,
    Folder::Triggers,
    Folder::Procedures,
    Folder::Functions,
    Folder::Datatypes,
    Folder::Assemblies,
    Folder::XmlSchemaCollections,
    Folder::Defaults,
    Folder::Rules,
    Folder::Users,
    Folder::Roles,
    Folder::Schemas,
    Folder::AsymmetricKeys,
    Folder::Certificates,
    Folder::SymmetricKeys,
    Folder::AuditSpecifications,
];

const TABLE_PARTS: [TablePart; 5] = [
    TablePart::Columns,
    TablePart::Constraints,
    TablePart::Dependencies,
    TablePart::Indexes,
    TablePart::Triggers,
];

const DEPENDENCY_PARTS: [TablePart; 4] = [
    TablePart::Columns,
    TablePart::Constraints,
    TablePart::Indexes,
    TablePart::Triggers,
];

const VIEW_PARTS: [TablePart; 4] = [
    TablePart::Columns,
    TablePart::Dependencies,
    TablePart::Indexes,
    TablePart::Triggers,
];

const DEPENDENCY_VIEW_PARTS: [TablePart; 3] =
    [TablePart::Columns, TablePart::Indexes, TablePart::Triggers];

pub struct SqlServer;

/// A folder of the server's, read in the registered database.
fn server_folder(folder: Folder) -> Node {
    Node::Folder {
        db: String::new(),
        schema: String::new(),
        folder,
    }
}

impl Catalog for SqlServer {
    fn server_nodes(&self) -> Vec<Node> {
        vec![
            Node::Databases,
            server_folder(Folder::Snapshots),
            Node::Management,
            Node::Security,
        ]
    }

    fn management_nodes(&self) -> Vec<Node> {
        vec![
            server_folder(Folder::BackupDevices),
            server_folder(Folder::ServerTriggers),
            server_folder(Folder::AgentLogs),
            server_folder(Folder::ServerLogs),
            Node::CurrentActivity,
            server_folder(Folder::Agent),
        ]
    }

    fn security_nodes(&self) -> Vec<Node> {
        vec![
            server_folder(Folder::LinkedServers),
            Node::Roles {
                db: None,
                logins: true,
            },
            server_folder(Folder::RemoteServers),
            server_folder(Folder::ServerAudits),
            Node::Roles {
                db: None,
                logins: false,
            },
        ]
    }

    fn subfolders(&self, folder: Folder) -> &'static [Folder] {
        match folder {
            Folder::Agent => &[Folder::AgentAlerts, Folder::Jobs, Folder::AgentOperators],
            _ => &[],
        }
    }

    fn object_entries(&self, folder: Folder) -> Option<&'static str> {
        match folder {
            Folder::ServerLogs => Some(SERVER_LOG),
            Folder::AgentLogs => Some(AGENT_LOG),
            _ => None,
        }
    }

    fn databases(&self) -> &'static str {
        DATABASES
    }

    fn layout(&self) -> Layout {
        Layout::Folders
    }

    fn schemas(&self) -> &'static str {
        SCHEMAS
    }

    fn system_schemas(&self) -> &'static [&'static str] {
        &["INFORMATION_SCHEMA", "sys"]
    }

    fn folder_label(&self, folder: Folder) -> &'static str {
        match folder {
            Folder::Procedures => "Stored Procedures",
            Folder::Functions => "User Defined Functions",
            Folder::Datatypes => "User Defined Data Types",
            Folder::SystemProcedures => "System Stored Procedures",
            folder => folder.label(),
        }
    }

    fn system_folder(&self, folder: Folder) -> Option<Folder> {
        match folder {
            Folder::Tables => Some(Folder::SystemTables),
            Folder::Views => Some(Folder::SystemViews),
            Folder::Indexes => Some(Folder::SystemIndexes),
            Folder::Triggers => Some(Folder::DatabaseTriggers),
            Folder::Procedures => Some(Folder::SystemProcedures),
            Folder::Functions => Some(Folder::SystemFunctions),
            Folder::ServerAudits => Some(Folder::ServerAuditSpecifications),
            _ => None,
        }
    }

    fn roles_label(&self, in_database: bool, logins: bool) -> &'static str {
        match (in_database, logins) {
            (true, true) => "Users",
            (true, false) => "Roles",
            (false, true) => "Logins",
            (false, false) => "Server Roles",
        }
    }

    fn roles(&self, in_database: bool, logins: bool) -> &'static str {
        match (in_database, logins) {
            (true, true) => USERS,
            (true, false) => ROLES,
            (false, true) => LOGINS,
            (false, false) => SERVER_ROLES,
        }
    }

    fn tablespaces(&self) -> &'static str {
        NONE
    }

    fn processes(&self) -> &'static str {
        PROCESSES
    }

    fn folders(&self) -> &'static [Folder] {
        &FOLDERS
    }

    fn folder_query(&self, folder: Folder) -> (&'static str, bool) {
        let sql = match folder {
            Folder::Tables => TABLES,
            Folder::SystemTables => SYSTEM_TABLES,
            Folder::Views => VIEWS,
            Folder::SystemViews => SYSTEM_VIEWS,
            Folder::Synonyms => SYNONYMS,
            Folder::Sequences => SEQUENCES,
            Folder::Constraints => CONSTRAINTS,
            Folder::Indexes => INDEXES,
            Folder::SystemIndexes => SYSTEM_INDEXES,
            Folder::Triggers => TRIGGERS,
            Folder::DatabaseTriggers => DATABASE_TRIGGERS,
            Folder::Procedures => PROCEDURES,
            Folder::SystemProcedures => SYSTEM_PROCEDURES,
            Folder::Functions => FUNCTIONS,
            Folder::SystemFunctions => SYSTEM_FUNCTIONS,
            Folder::Datatypes => DATATYPES,
            Folder::Assemblies => ASSEMBLIES,
            Folder::XmlSchemaCollections => XML_SCHEMA_COLLECTIONS,
            Folder::Defaults => DEFAULTS,
            Folder::Rules => RULES,
            Folder::Users => USERS,
            Folder::Roles => ROLES,
            Folder::Schemas => SCHEMAS,
            Folder::AsymmetricKeys => ASYMMETRIC_KEYS,
            Folder::Certificates => CERTIFICATES,
            Folder::SymmetricKeys => SYMMETRIC_KEYS,
            Folder::AuditSpecifications => AUDIT_SPECIFICATIONS,
            Folder::Snapshots => SNAPSHOTS,
            Folder::BackupDevices => BACKUP_DEVICES,
            Folder::ServerTriggers => SERVER_TRIGGERS,
            Folder::ServerLogs => SERVER_LOGS,
            Folder::AgentLogs => AGENT_LOGS,
            Folder::AgentAlerts => AGENT_ALERTS,
            Folder::Jobs => JOBS,
            Folder::AgentOperators => AGENT_OPERATORS,
            Folder::LinkedServers => LINKED_SERVERS,
            Folder::RemoteServers => REMOTE_SERVERS,
            Folder::ServerAudits => SERVER_AUDITS,
            Folder::ServerAuditSpecifications => SERVER_AUDIT_SPECIFICATIONS,
            _ => NONE,
        };
        (sql, false)
    }

    fn parts(&self, of: Parts) -> &'static [TablePart] {
        match of {
            Parts::Table => &TABLE_PARTS,
            Parts::DependencyTable => &DEPENDENCY_PARTS,
            Parts::View | Parts::MaterializedView => &VIEW_PARTS,
            Parts::DependencyView | Parts::DependencyMaterializedView => &DEPENDENCY_VIEW_PARTS,
        }
    }

    fn part_query(&self, part: TablePart) -> Option<&'static str> {
        match part {
            TablePart::Columns => Some(TABLE_COLUMNS),
            TablePart::Constraints => Some(TABLE_CONSTRAINTS),
            TablePart::Dependencies => None,
            TablePart::Indexes => Some(TABLE_INDEXES),
            TablePart::Rules | TablePart::Partitions => Some(NONE),
            TablePart::Triggers => Some(TABLE_TRIGGERS),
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

pub const VERSION: &str = "select @@version";

/// Data Compare's tables and views: (schema, name). No parameters.
pub const DATA_TABLES: &str = "\
select s.name, o.name from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
where o.type in ('U', 'V') and o.is_ms_shipped = 0
order by 1, 2";

/// A table's columns for Data Compare: (name, type, its place in the primary
/// key, '1' when generated, '1' when read through hex()). Takes the schema and
/// the table.
/// The driver reads geography and geometry as hexadecimal itself.
pub const DATA_COLUMNS: &str = "\
select c.name, type_name(c.user_type_id),
(select ic.key_ordinal from sys.indexes i
join sys.index_columns ic on ic.object_id = i.object_id and ic.index_id = i.index_id
where i.object_id = c.object_id and i.is_primary_key = 1 and ic.column_id = c.column_id),
case when c.is_computed = 1 or c.generated_always_type <> 0 or left(c.name, 1) = '$'
or type_name(c.system_type_id) = 'timestamp' then '1' else '0' end, '0'
from sys.columns c
where c.object_id = object_id(quotename(?) + '.' + quotename(?)) and c.is_hidden = 0
order by c.column_id";

/// Nothing; for folders SQL Server does not have.
const NONE: &str = "select '' as s, '' as n where 1 = 0";

// The server's objects, read in the registered database: ('', name).

const SNAPSHOTS: &str =
    "select '' as s, name from sys.databases where source_database_id is not null order by 2";
const BACKUP_DEVICES: &str = "select '' as s, name from sys.backup_devices order by 2";
const SERVER_TRIGGERS: &str = "select '' as s, name from sys.server_triggers order by 2";
const AGENT_ALERTS: &str = "select '' as s, name from msdb.dbo.sysalerts order by 2";
const JOBS: &str = "select '' as s, name from msdb.dbo.sysjobs order by 2";
const AGENT_OPERATORS: &str = "select '' as s, name from msdb.dbo.sysoperators order by 2";
const LINKED_SERVERS: &str = "select '' as s, name from sys.servers where is_linked = 1 order by 2";
const REMOTE_SERVERS: &str = "select '' as s, name from sys.servers where is_linked = 0 order by 2";
const SERVER_AUDITS: &str = "select '' as s, name from sys.server_audits order by 2";
const SERVER_AUDIT_SPECIFICATIONS: &str =
    "select '' as s, name from sys.server_audit_specifications order by 2";

/// The error log's files, the current one first: ('', "Archive #0 - date
/// (size)", archive number).
macro_rules! error_logs {
    ($kind:literal) => {
        concat!(
            "set nocount on;\n",
            "declare @logs table (archive int, logged varchar(40), size bigint);\n",
            "insert into @logs exec sys.xp_enumerrorlogs ",
            $kind,
            ";\n",
            "select '' as s, 'Archive #' + cast(archive as varchar(10)) + ' - ' + logged\n",
            "  + ' (' + cast(size as varchar(20)) + ' Byte(s))' as n, cast(archive as varchar(10)) as t\n",
            "from @logs order by archive"
        )
    };
}

const SERVER_LOGS: &str = error_logs!("1");
const AGENT_LOGS: &str = error_logs!("2");

/// The lines of an error log file: (line number, "time - process - text").
/// Takes the archive number.
const SERVER_LOG: &str = "\
set nocount on;
declare @archive int = ?;
declare @lines table (n int identity, logged datetime, process nvarchar(100), line nvarchar(max));
insert into @lines (logged, process, line) exec sys.xp_readerrorlog @archive, 1;
select cast(n as varchar(10)), convert(varchar(23), logged, 121) + ' - ' + process + ' - ' + line
from @lines order by n";

/// The Agent's: (line number, "time - level - text").
const AGENT_LOG: &str = "\
set nocount on;
declare @archive int = ?;
declare @lines table (n int identity, logged datetime, level int, line nvarchar(max));
insert into @lines (logged, level, line) exec sys.xp_readerrorlog @archive, 2;
select cast(n as varchar(10)), convert(varchar(23), logged, 121) + ' - ' + cast(level as varchar(10)) + ' - ' + line
from @lines order by n";

/// Offline databases and those the login cannot use are not browsed.
/// (name, '1' when it can be opened, its state when not the usual one).
const DATABASES: &str = "\
select name, case when state = 0 and has_dbaccess(name) = 1 then '1' else '0' end,
case state_desc
  when 'ONLINE' then case user_access_desc when 'SINGLE_USER' then 'Single User'
    when 'RESTRICTED_USER' then 'Restricted User' end
  when 'RECOVERY_PENDING' then 'Recovery Pending'
  else upper(left(state_desc, 1)) + lower(substring(state_desc, 2, 60)) end
from sys.databases
order by name";

/// Leaves out the schemas of the fixed database roles.
const SCHEMAS: &str = "\
select name from sys.schemas
where schema_id < 16384 or schema_id > 16399
order by name";

const ROLES: &str = "\
select name from sys.database_principals where type = 'R'
order by name";

const USERS: &str = "\
select name from sys.database_principals
where type in ('S', 'U', 'G', 'E', 'X', 'C', 'K')
order by name";

const SERVER_ROLES: &str = "\
select name from sys.server_principals where type = 'R' and name not like '##%'
order by name";

/// Leaves out the internal logins (`##…##`).
const LOGINS: &str = "\
select name from sys.server_principals
where type in ('S', 'U', 'G', 'E', 'X', 'C', 'K') and name not like '##%'
order by name";

const PROCESSES: &str = "\
select cast(session_id as varchar(10)),
  cast(session_id as varchar(10)) + ' - ' + coalesce(nullif(login_name, ''), program_name, '?')
from sys.dm_exec_sessions
order by session_id";

/// The own objects of the given types, of every schema.
macro_rules! own_objects {
    ($types:literal) => {
        concat!(
            "select s.name as schema_name, o.name as object_name from sys.objects o\n",
            "join sys.schemas s on s.schema_id = o.schema_id\n",
            "where o.type in (",
            $types,
            ") and o.is_ms_shipped = 0\n",
            "order by s.name, o.name"
        )
    };
}

/// The `sys` and `INFORMATION_SCHEMA` objects of the given types.
macro_rules! system_objects {
    ($types:literal) => {
        concat!(
            "select s.name as schema_name, o.name as object_name from sys.system_objects o\n",
            "join sys.schemas s on s.schema_id = o.schema_id\n",
            "where o.type in (",
            $types,
            ")\n",
            "order by s.name, o.name"
        )
    };
}

const TABLES: &str = own_objects!("'U'");
/// System base tables, readable only over the dedicated admin connection.
const SYSTEM_TABLES: &str = "\
select s.name as schema_name, o.name as object_name from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
where o.type = 'S'
order by s.name, o.name";
const VIEWS: &str = own_objects!("'V'");
const SYSTEM_VIEWS: &str = system_objects!("'V'");
const SYNONYMS: &str = own_objects!("'SN'");
const SEQUENCES: &str = own_objects!("'SO'");
const PROCEDURES: &str = own_objects!("'P', 'PC', 'X', 'RF'");
const SYSTEM_PROCEDURES: &str = system_objects!("'P', 'PC', 'X', 'RF'");
const FUNCTIONS: &str = own_objects!("'FN', 'IF', 'TF', 'FS', 'FT'");
const SYSTEM_FUNCTIONS: &str = system_objects!("'FN', 'IF', 'TF', 'FS', 'FT'");
const RULES: &str = own_objects!("'R'");

/// Bound defaults (CREATE DEFAULT), not the default constraints of columns.
const DEFAULTS: &str = "\
select s.name as schema_name, o.name as object_name from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
where o.type = 'D' and o.parent_object_id = 0
order by s.name, o.name";

/// Constraints of the tables, defaults included.
const CONSTRAINTS: &str = "\
select s.name as schema_name, o.name as object_name, t.name as table_name from sys.objects o
join sys.objects t on t.object_id = o.parent_object_id
join sys.schemas s on s.schema_id = o.schema_id
where o.type in ('PK', 'UQ', 'F', 'C', 'D', 'EC') and t.is_ms_shipped = 0
order by o.name, s.name, t.name";

/// Indexes of the tables and views; heaps have none.
const INDEXES: &str = "\
select s.name as schema_name, i.name as object_name, t.name as table_name from sys.indexes i
join sys.objects t on t.object_id = i.object_id
join sys.schemas s on s.schema_id = t.schema_id
where i.type > 0 and i.is_hypothetical = 0
and t.type in ('U', 'V') and t.is_ms_shipped = 0
order by i.name, s.name, t.name";

/// Indexes of the system and internal tables.
const SYSTEM_INDEXES: &str = "\
select s.name as schema_name, i.name as object_name, t.name as table_name from sys.indexes i
join sys.objects t on t.object_id = i.object_id
join sys.schemas s on s.schema_id = t.schema_id
where i.type > 0 and t.type in ('S', 'IT')
order by i.name, s.name, t.name";

/// DML triggers, of tables and views.
const TRIGGERS: &str = "\
select s.name as schema_name, o.name as object_name, t.name as table_name from sys.triggers tr
join sys.objects o on o.object_id = tr.object_id
join sys.objects t on t.object_id = tr.parent_id
join sys.schemas s on s.schema_id = o.schema_id
where tr.parent_class = 1 and tr.is_ms_shipped = 0
order by o.name, s.name, t.name";

/// DDL triggers of the database; they have no schema.
const DATABASE_TRIGGERS: &str = "\
select '' as schema_name, name as object_name from sys.triggers
where parent_class = 0 and is_ms_shipped = 0
order by name";

/// Alias and table types.
const DATATYPES: &str = "\
select s.name as schema_name, t.name as object_name from sys.types t
join sys.schemas s on s.schema_id = t.schema_id
where t.is_user_defined = 1
order by s.name, t.name";

const ASSEMBLIES: &str = "\
select '' as schema_name, name as object_name from sys.assemblies
where is_user_defined = 1
order by name";

/// The built-in collection of the `sys` schema is left out.
const XML_SCHEMA_COLLECTIONS: &str = "\
select s.name as schema_name, x.name as object_name from sys.xml_schema_collections x
join sys.schemas s on s.schema_id = x.schema_id
where x.xml_collection_id > 1
order by s.name, x.name";

const ASYMMETRIC_KEYS: &str = "\
select '' as schema_name, name as object_name from sys.asymmetric_keys
order by name";

/// Keys and certificates named `##…##` are the server's own.
const CERTIFICATES: &str = "\
select '' as schema_name, name as object_name from sys.certificates
where name not like '##%'
order by name";

const SYMMETRIC_KEYS: &str = "\
select '' as schema_name, name as object_name from sys.symmetric_keys
where name not like '##%'
order by name";

const AUDIT_SPECIFICATIONS: &str = "\
select '' as schema_name, name as object_name from sys.database_audit_specifications
order by name";

/// The object named by the two parameters, schema and name.
macro_rules! object_id {
    () => {
        "object_id(quotename(?) + '.' + quotename(?))"
    };
}

/// A column's type as written in a column list: the alias type's name, or
/// the system type with its length, precision or scale.
macro_rules! column_type {
    () => {
        concat!(
            "case\n",
            "  when ty.is_user_defined = 1 then ty.name\n",
            "  when ty.name in ('varchar', 'char', 'varbinary', 'binary')\n",
            "    then ty.name + '(' + case when c.max_length = -1 then 'max'\n",
            "      else cast(c.max_length as varchar(10)) end + ')'\n",
            "  when ty.name in ('nvarchar', 'nchar')\n",
            "    then ty.name + '(' + case when c.max_length = -1 then 'max'\n",
            "      else cast(c.max_length / 2 as varchar(10)) end + ')'\n",
            "  when ty.name in ('decimal', 'numeric')\n",
            "    then ty.name + '(' + cast(c.precision as varchar(10)) + ', '\n",
            "      + cast(c.scale as varchar(10)) + ')'\n",
            "  when ty.name in ('datetime2', 'time', 'datetimeoffset')\n",
            "    then ty.name + '(' + cast(c.scale as varchar(10)) + ')'\n",
            "  else ty.name\n",
            "end"
        )
    };
}

const TABLE_COLUMNS: &str = concat!(
    "select c.name as item, c.name + ' (' + ",
    column_type!(),
    " + ')' as label\n",
    "from sys.columns c\n",
    "join sys.types ty on ty.user_type_id = c.user_type_id\n",
    "where c.object_id = ",
    object_id!(),
    " and c.is_hidden = 0\n",
    "order by c.column_id"
);

const TABLE_CONSTRAINTS: &str = concat!(
    "select o.name as item, o.name as label from sys.objects o\n",
    "where o.parent_object_id = ",
    object_id!(),
    " and o.type in ('PK', 'UQ', 'F', 'C', 'D', 'EC')\n",
    "order by o.name"
);

const TABLE_INDEXES: &str = concat!(
    "select i.name as item, i.name as label from sys.indexes i\n",
    "where i.object_id = ",
    object_id!(),
    " and i.type > 0 and i.is_hypothetical = 0\n",
    "order by i.name"
);

const TABLE_TRIGGERS: &str = concat!(
    "select o.name as item, o.name as label from sys.triggers tr\n",
    "join sys.objects o on o.object_id = tr.object_id\n",
    "where tr.parent_id = ",
    object_id!(),
    "\norder by o.name"
);

/// Takes the schema, table and constraint name: the key columns of a
/// primary key or unique constraint, the referencing columns of a foreign
/// key, the column of a column check or default.
const CONSTRAINT_COLUMNS: &str = concat!(
    "with t as (select ",
    object_id!(),
    " as id, cast(? as sysname) as name)\n",
    "select name, name from (\n",
    "  select c.name, ic.key_ordinal as ord from sys.key_constraints k\n",
    "  join t on k.parent_object_id = t.id and k.name = t.name\n",
    "  join sys.index_columns ic on ic.object_id = k.parent_object_id and ic.index_id = k.unique_index_id\n",
    "  join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "  where ic.is_included_column = 0\n",
    "  union all\n",
    "  select c.name, fc.constraint_column_id from sys.foreign_keys f\n",
    "  join t on f.parent_object_id = t.id and f.name = t.name\n",
    "  join sys.foreign_key_columns fc on fc.constraint_object_id = f.object_id\n",
    "  join sys.columns c on c.object_id = fc.parent_object_id and c.column_id = fc.parent_column_id\n",
    "  union all\n",
    "  select c.name, 1 from sys.check_constraints k\n",
    "  join t on k.parent_object_id = t.id and k.name = t.name\n",
    "  join sys.columns c on c.object_id = k.parent_object_id and c.column_id = k.parent_column_id\n",
    "  union all\n",
    "  select c.name, 1 from sys.default_constraints k\n",
    "  join t on k.parent_object_id = t.id and k.name = t.name\n",
    "  join sys.columns c on c.object_id = k.parent_object_id and c.column_id = k.parent_column_id\n",
    ") x\n",
    "order by ord"
);

/// Takes the schema, table and index name. Columnstore indexes have no key
/// order; their columns follow the index.
const INDEX_COLUMNS: &str = concat!(
    "select cast(ic.index_column_id as varchar(10)), c.name\n",
    "  + case when ic.is_descending_key = 1 then ' (DESC)' else ' (ASC)' end\n",
    "from sys.indexes i\n",
    "join sys.index_columns ic on ic.object_id = i.object_id and ic.index_id = i.index_id\n",
    "join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "where i.object_id = ",
    object_id!(),
    " and i.name = ? and (ic.is_included_column = 0 or i.type in (5, 6))\n",
    "order by case when ic.key_ordinal = 0 then ic.index_column_id else ic.key_ordinal end"
);

/// The kind names [`Kind::parse`] reads, by `sys.objects` type.
macro_rules! object_kind {
    ($o:literal) => {
        concat!(
            "case ",
            $o,
            ".type when 'U' then 'table' when 'V' then 'view' when 'SO' then 'sequence'\n",
            "    when 'SN' then 'synonym' when 'TR' then 'trigger'\n",
            "    when 'P' then 'procedure' when 'PC' then 'procedure'\n",
            "    when 'FN' then 'function' when 'IF' then 'function' when 'TF' then 'function'\n",
            "    when 'FS' then 'function' when 'FT' then 'function' else 'other' end"
        )
    };
}

/// What the table, its computed columns and its constraints use: tables
/// its foreign keys reference, functions, sequences and alias types.
/// (kind, label, schema, name)
const DEPENDS_ON: &str = concat!(
    "with t as (select ",
    object_id!(),
    " as id),\n",
    "own as (select id from t union all select o.object_id from sys.objects o, t where o.parent_object_id = t.id)\n",
    "select kind, label, schema_name, name from (\n",
    "  select ",
    object_kind!("o"),
    " as kind,\n",
    "    s.name + '.' + o.name as label, s.name as schema_name, o.name as name\n",
    "  from sys.sql_expression_dependencies d\n",
    "  join own on own.id = d.referencing_id\n",
    "  join sys.objects o on o.object_id = d.referenced_id\n",
    "  join sys.schemas s on s.schema_id = o.schema_id\n",
    "  where o.object_id <> (select id from t)\n",
    "  union\n",
    "  select 'table', s.name + '.' + o.name, s.name, o.name from sys.foreign_keys f\n",
    "  join t on f.parent_object_id = t.id\n",
    "  join sys.objects o on o.object_id = f.referenced_object_id\n",
    "  join sys.schemas s on s.schema_id = o.schema_id\n",
    "  where o.object_id <> t.id\n",
    "  union\n",
    "  select 'type', s.name + '.' + ty.name, s.name, ty.name from sys.columns c\n",
    "  join t on c.object_id = t.id\n",
    "  join sys.types ty on ty.user_type_id = c.user_type_id\n",
    "  join sys.schemas s on s.schema_id = ty.schema_id\n",
    "  where ty.is_user_defined = 1\n",
    ") x\n",
    "order by label"
);

/// What uses the table: its indexes, the views, routines and triggers that
/// name it, synonyms for it and other tables' foreign keys. (kind, label,
/// schema, name); indexes are not qualified.
pub const REFERENCED_BY: &str = concat!(
    "with t as (select ",
    object_id!(),
    " as id)\n",
    "select kind, label, schema_name, name from (\n",
    "  select 'index' as kind, i.name as label, '' as schema_name, i.name as name\n",
    "  from sys.indexes i join t on i.object_id = t.id\n",
    "  where i.type > 0 and i.is_hypothetical = 0\n",
    "  union\n",
    "  select ",
    object_kind!("o"),
    ",\n",
    "    s.name + '.' + o.name, s.name, o.name\n",
    "  from sys.sql_expression_dependencies d\n",
    "  join t on d.referenced_id = t.id\n",
    "  join sys.objects o on o.object_id = d.referencing_id\n",
    "  join sys.schemas s on s.schema_id = o.schema_id\n",
    "  where o.parent_object_id <> t.id and o.object_id <> t.id\n",
    "  union\n",
    "  select 'synonym', s.name + '.' + o.name, s.name, o.name from sys.synonyms o\n",
    "  join sys.schemas s on s.schema_id = o.schema_id, t\n",
    "  where object_id(o.base_object_name) = t.id\n",
    "  union\n",
    "  select 'table', s.name + '.' + o.name, s.name, o.name from sys.foreign_keys f\n",
    "  join t on f.referenced_object_id = t.id\n",
    "  join sys.objects o on o.object_id = f.parent_object_id\n",
    "  join sys.schemas s on s.schema_id = o.schema_id\n",
    "  where o.object_id <> t.id\n",
    ") x\n",
    "order by label"
);

#[cfg(test)]
mod tests {
    use crate::{Dialect, Expand, Node};

    #[test]
    fn server_nodes() {
        let Expand::Fixed(children) = Dialect::SqlServer.expand(&Node::Server) else {
            panic!("server children are fixed");
        };
        let labels: Vec<_> = children.iter().map(|c| c.node.label()).collect();
        assert_eq!(labels, ["Databases", "Snapshots", "Management", "Security"]);
    }
}
