//! The database object catalog behind the server tree: what each node stands
//! for, what its children are, the queries that list them, and the
//! statements that create and drop objects. One module per database family.
//! It holds no connections: [`Expand::Query`] says which database a query
//! must run in, and the caller runs it there.

pub mod accounts;
pub mod admin;
pub mod completion;
pub mod data_compare;
pub mod data_export;
pub mod data_import;
pub mod db2;
pub mod debugger;
pub mod describe;
mod dialect;
pub mod er;
pub mod folding;
pub mod format;
pub mod forms;
pub mod index;
pub mod masking;
pub mod mssql;
pub mod mysql;
pub mod oracle;
pub mod parameters;
pub mod plan;
pub mod postgres;
pub mod query_builder;
pub mod random_data;
pub mod schema_script;
pub mod schema_sync;
pub mod scripts;
pub mod server_script;
pub mod sql_edit;
pub mod sqlite;
pub mod table;
pub mod table_data;
pub mod tree;

pub use dialect::{Dialect, ServerOutput};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quote {
    /// Only names that would not read back unchanged.
    Needed,
    Always,
}

/// Each statement is followed by the separator line; without a separator,
/// statements end with `;`.
pub fn script(statements: &[String], separator: &str) -> String {
    statements
        .iter()
        .map(|statement| match separator {
            "" => format!("{statement};\n"),
            separator => format!("{statement}\n{separator}\n"),
        })
        .collect()
}

/// The batches of a script: the text between lines that hold only the
/// separator (any case). Blank batches are dropped.
pub fn batches(script: &str, separator: &str) -> Vec<String> {
    let mut batches = vec![String::new()];
    for line in script.lines() {
        if !separator.is_empty() && line.trim().eq_ignore_ascii_case(separator) {
            batches.push(String::new());
        } else {
            let batch = batches.last_mut().expect("never empty");
            batch.push_str(line);
            batch.push('\n');
        }
    }
    batches
        .into_iter()
        .map(|batch| batch.trim().to_owned())
        .filter(|batch| !batch.is_empty())
        .collect()
}

/// A node in a server's object tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    /// A registered server.
    Server,
    /// The server's databases.
    Databases,
    Database {
        db: String,
    },
    Schema {
        db: String,
        schema: String,
    },
    /// One kind of object, as listed under a schema.
    Folder {
        db: String,
        schema: String,
        folder: Folder,
    },
    /// `schema` is the object's own schema. System objects are listed under
    /// every schema, so it can differ from the schema node above.
    Object {
        db: String,
        schema: String,
        folder: Folder,
        name: String,
        /// The table of an index or constraint; empty for other objects.
        table: String,
    },
    /// Login roles ("Users") or roles without login ("Roles"), under a
    /// database or, without one, under the server's Security node.
    Roles {
        db: Option<String>,
        logins: bool,
    },
    Role {
        name: String,
        login: bool,
        /// The database that lists it.
        db: Option<String>,
    },
    /// The roles (`roles`) or users a role is granted to.
    Members {
        role: String,
        roles: bool,
    },
    Storage,
    Tablespaces,
    Tablespace {
        name: String,
    },
    Management,
    CurrentActivity,
    ProcessInfo,
    /// A server process; `label` reads "pid - user".
    Process {
        pid: String,
        label: String,
    },
    Security,
    /// Columns, Constraints, … of a table.
    TablePart {
        db: String,
        schema: String,
        table: String,
        part: TablePart,
    },
    /// Something listed under a table: a column, a constraint, a dependency,
    /// …. Dependencies other than indexes and functions have their own
    /// schema and name in `schema` and `table`; see [`Node::as_object`].
    Item {
        db: String,
        schema: String,
        table: String,
        kind: Kind,
        name: String,
        label: String,
    },
    /// The objects that depend on a table.
    ReferencedBy {
        db: String,
        schema: String,
        table: String,
    },
    /// The columns of a constraint or index (`owner`) of a table.
    KeyColumns {
        db: String,
        schema: String,
        table: String,
        owner_kind: Kind,
        owner: String,
    },
    /// A function or procedure of a package; `overload` tells apart those
    /// of the same name, empty when there is one.
    Member {
        db: String,
        schema: String,
        package: String,
        name: String,
        overload: String,
        function: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TablePart {
    Columns,
    Constraints,
    Dependencies,
    Indexes,
    Rules,
    Triggers,
    Partitions,
}

impl TablePart {
    pub fn label(self) -> &'static str {
        match self {
            TablePart::Columns => "Columns",
            TablePart::Constraints => "Constraints",
            TablePart::Dependencies => "Dependencies",
            TablePart::Indexes => "Indexes",
            TablePart::Rules => "Rules",
            TablePart::Triggers => "Triggers",
            TablePart::Partitions => "Partitions",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Column,
    KeyColumn,
    Constraint,
    Index,
    Rule,
    Trigger,
    Table,
    View,
    MaterializedView,
    Sequence,
    Type,
    Domain,
    Function,
    Procedure,
    Synonym,
    /// Of a procedure or function; `table` holds the routine.
    Parameter,
    Partition,
    /// A line of a log; `table` holds the log.
    Entry,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Column => "Column",
            Kind::KeyColumn => "Key Column",
            Kind::Constraint => "Constraint",
            Kind::Index => "Index",
            Kind::Rule => "Rule",
            Kind::Trigger => "Trigger",
            Kind::Table => "Table",
            Kind::View => "View",
            Kind::MaterializedView => "Materialized View",
            Kind::Sequence => "Sequence",
            Kind::Type => "Type",
            Kind::Domain => "Domain",
            Kind::Function => "Function",
            Kind::Procedure => "Procedure",
            Kind::Synonym => "Synonym",
            Kind::Parameter => "Parameter",
            Kind::Partition => "Partition",
            Kind::Entry => "Entry",
            Kind::Other => "Other",
        }
    }

    /// From the kind names the catalog queries return.
    pub fn parse(name: &str) -> Kind {
        match name {
            "table" => Kind::Table,
            "view" => Kind::View,
            "materialized view" => Kind::MaterializedView,
            "index" => Kind::Index,
            "sequence" => Kind::Sequence,
            "type" => Kind::Type,
            "domain" => Kind::Domain,
            "function" => Kind::Function,
            "procedure" => Kind::Procedure,
            "synonym" => Kind::Synonym,
            "trigger" => Kind::Trigger,
            _ => Kind::Other,
        }
    }
}

impl Node {
    /// The database the node belongs to, for nodes inside one.
    pub fn database(&self) -> Option<&str> {
        match self {
            Node::Database { db }
            | Node::Schema { db, .. }
            | Node::Folder { db, .. }
            | Node::Object { db, .. }
            | Node::TablePart { db, .. }
            | Node::Item { db, .. }
            | Node::ReferencedBy { db, .. }
            | Node::KeyColumns { db, .. }
            | Node::Member { db, .. } => Some(db),
            Node::Roles { db, .. } => db.as_deref(),
            _ => None,
        }
    }

    pub fn schema(&self) -> Option<&str> {
        match self {
            Node::Schema { schema, .. }
            | Node::Folder { schema, .. }
            | Node::Object { schema, .. }
            | Node::TablePart { schema, .. }
            | Node::Item { schema, .. }
            | Node::ReferencedBy { schema, .. }
            | Node::KeyColumns { schema, .. }
            | Node::Member { schema, .. } => Some(schema),
            _ => None,
        }
    }

    /// A dependency as the object it is, as listed in its schema's folder.
    pub fn as_object(&self) -> Option<Node> {
        let Node::Item {
            db,
            schema,
            table,
            kind,
            ..
        } = self
        else {
            return None;
        };
        let folder = match kind {
            Kind::Table => Folder::Tables,
            Kind::View => Folder::Views,
            Kind::MaterializedView => Folder::MaterializedViews,
            Kind::Sequence => Folder::Sequences,
            Kind::Domain => Folder::Domains,
            Kind::Type => Folder::Datatypes,
            Kind::Procedure => Folder::Procedures,
            Kind::Synonym => Folder::Synonyms,
            _ => return None,
        };
        Some(Node::Object {
            db: db.clone(),
            schema: schema.clone(),
            folder,
            name: table.clone(),
            table: String::new(),
        })
    }

    /// The text shown in the tree. A [`Node::Server`] shows its registration name instead.
    pub fn label(&self) -> String {
        match self {
            Node::Server => "Server".into(),
            Node::Databases => "Databases".into(),
            Node::Database { db } => db.clone(),
            Node::Schema { schema, .. } => schema.clone(),
            Node::Folder { folder, .. } => folder.label().into(),
            Node::Object {
                schema,
                folder,
                name,
                table,
                ..
            } => {
                if !table.is_empty() {
                    format!("{name} [{schema}.{table}]")
                } else if folder.qualifies_names() {
                    format!("{schema}.{name}")
                } else {
                    name.clone()
                }
            }
            Node::Roles { logins: true, .. } => "Users".into(),
            Node::Roles { logins: false, .. } => "Roles".into(),
            Node::Members { roles: true, .. } => "Role Members".into(),
            Node::Members { roles: false, .. } => "User Members".into(),
            Node::Role { name, .. } | Node::Tablespace { name } => name.clone(),
            Node::Storage => "Storage".into(),
            Node::Tablespaces => "Tablespaces".into(),
            Node::Management => "Management".into(),
            Node::CurrentActivity => "Current Activity".into(),
            Node::ProcessInfo => "Process Info".into(),
            Node::Process { label, .. } => label.clone(),
            Node::Security => "Security".into(),
            Node::TablePart { part, .. } => part.label().into(),
            Node::Item { label, .. } => label.clone(),
            Node::ReferencedBy { .. } => "Referenced By".into(),
            Node::KeyColumns { .. } => "Columns".into(),
            Node::Member { name, overload, .. } if overload.is_empty() => name.clone(),
            Node::Member { name, overload, .. } => format!("{name} ({overload})"),
        }
    }

    /// Whether the node never has children.
    pub fn is_leaf(&self) -> bool {
        match self {
            Node::Object { folder, table, .. } => {
                !matches!(
                    folder,
                    Folder::Tables | Folder::Views | Folder::MaterializedViews | Folder::Nicknames
                ) && !(matches!(folder, Folder::Indexes | Folder::Constraints) && !table.is_empty())
            }
            Node::Item { kind, .. } => !matches!(
                kind,
                Kind::Constraint | Kind::Index | Kind::Table | Kind::View | Kind::MaterializedView
            ),
            Node::Role { .. } | Node::Tablespace { .. } | Node::Process { .. } => true,
            _ => false,
        }
    }

    /// A key unique among the node's siblings and stable across reloads.
    pub fn key(&self) -> String {
        match self {
            Node::Server => "server".into(),
            Node::Databases => "databases".into(),
            Node::Database { db } => format!("db:{db}"),
            Node::Schema { schema, .. } => format!("schema:{schema}"),
            Node::Folder { folder, .. } => format!("folder:{folder:?}"),
            // Constraint names are unique per table only.
            Node::Object {
                schema,
                name,
                table,
                ..
            } => format!("object:{schema}.{table}.{name}"),
            Node::Roles { logins, .. } => format!("roles:{logins}"),
            Node::Role { name, .. } => format!("role:{name}"),
            Node::Members { roles, .. } => format!("members:{roles}"),
            Node::Storage => "storage".into(),
            Node::Tablespaces => "tablespaces".into(),
            Node::Tablespace { name } => format!("tablespace:{name}"),
            Node::Management => "management".into(),
            Node::CurrentActivity => "activity".into(),
            Node::ProcessInfo => "processes".into(),
            Node::Process { pid, .. } => format!("process:{pid}"),
            Node::Security => "security".into(),
            Node::TablePart { part, .. } => format!("part:{part:?}"),
            Node::Item { kind, name, .. } => format!("item:{kind:?}:{name}"),
            Node::ReferencedBy { .. } => "referenced-by".into(),
            Node::KeyColumns { .. } => "key-columns".into(),
            Node::Member { name, overload, .. } => format!("member:{name}:{overload}"),
        }
    }
}

/// A kind of object listed under a schema; each dialect has its own list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Folder {
    Tables,
    SystemTables,
    MaterializedViews,
    Views,
    SystemViews,
    Synonyms,
    Sequences,
    Constraints,
    Indexes,
    SystemIndexes,
    Triggers,
    DatabaseTriggers,
    Procedures,
    SystemProcedures,
    Functions,
    SystemFunctions,
    Languages,
    Aggregates,
    SystemAggregates,
    Operators,
    SystemOperators,
    Rules,
    Defaults,
    Domains,
    Datatypes,
    Packages,
    Events,
    DatabaseLinks,
    /// Db2's: remote tables of a federated server, its modules (packages
    /// of routines, types and variables) and global variables.
    Nicknames,
    Modules,
    Variables,
    /// Not listed under a schema: what Script Object scripts of the
    /// server's tablespaces and sessions.
    Tablespaces,
    Processes,
    /// More of the server's, under Storage, Management and Security
    /// (Oracle's).
    Datafiles,
    Directories,
    RedoLogs,
    Profiles,
    Jobs,
    Locks,
    /// A database's users and roles, and its schemas, where they sit among
    /// the folders (SQL Server).
    Users,
    Roles,
    Schemas,
    /// The schemas that come with the server (Oracle's).
    SystemSchemas,
    Assemblies,
    XmlSchemaCollections,
    AsymmetricKeys,
    Certificates,
    SymmetricKeys,
    AuditSpecifications,
    /// The server's, under itself, Management and Security (SQL Server's).
    Snapshots,
    BackupDevices,
    ServerTriggers,
    AgentLogs,
    ServerLogs,
    /// SQL Server Agent: its alerts, jobs and operators.
    Agent,
    AgentAlerts,
    AgentOperators,
    LinkedServers,
    RemoteServers,
    ServerAudits,
    ServerAuditSpecifications,
    /// The server's databases, as the Server Script Generator scripts them.
    Databases,
    /// Db2's, under Storage, Management and Security.
    BufferPools,
    Wrappers,
    Groups,
}

impl Folder {
    pub fn label(self) -> &'static str {
        match self {
            Folder::Tables => "Tables",
            Folder::SystemTables => "System Tables",
            Folder::MaterializedViews => "Materialized Views",
            Folder::Views => "Views",
            Folder::SystemViews => "System Views",
            Folder::Synonyms => "Synonyms",
            Folder::Sequences => "Sequences",
            Folder::Constraints => "Constraints",
            Folder::Indexes => "Indexes",
            Folder::SystemIndexes => "System Indexes",
            Folder::Triggers => "Triggers",
            Folder::DatabaseTriggers => "Database Triggers",
            Folder::Procedures => "Procedures",
            Folder::SystemProcedures => "System Procedures",
            Folder::Functions => "Functions",
            Folder::SystemFunctions => "System Functions",
            Folder::Languages => "Languages",
            Folder::Aggregates => "Aggregates",
            Folder::SystemAggregates => "System Aggregates",
            Folder::Operators => "Operators",
            Folder::SystemOperators => "System Operators",
            Folder::Rules => "Rules",
            Folder::Defaults => "Defaults",
            Folder::Domains => "Domains",
            Folder::Datatypes => "Datatypes",
            Folder::Packages => "Packages",
            Folder::Events => "Events",
            Folder::Tablespaces => "Tablespaces",
            Folder::Processes => "Processes",
            Folder::Users => "Users",
            Folder::Roles => "Roles",
            Folder::Schemas => "Schemas",
            Folder::Databases => "Databases",
            Folder::SystemSchemas => "System Schemas",
            Folder::Datafiles => "Datafiles",
            Folder::Directories => "Directories",
            Folder::RedoLogs => "Redo Log Groups",
            Folder::Profiles => "Profiles",
            Folder::Jobs => "Jobs",
            Folder::Locks => "Locks",
            Folder::DatabaseLinks => "Database Links",
            Folder::Nicknames => "Nicknames",
            Folder::Modules => "Modules",
            Folder::Variables => "Global Variables",
            Folder::BufferPools => "Buffer Pools",
            Folder::Wrappers => "Wrappers",
            Folder::Groups => "Groups",
            Folder::Assemblies => "Assemblies",
            Folder::XmlSchemaCollections => "XML Schema Collections",
            Folder::AsymmetricKeys => "Asymmetric Keys",
            Folder::Certificates => "Certificates",
            Folder::SymmetricKeys => "Symmetric Keys",
            Folder::AuditSpecifications => "Database Audit Specifications",
            Folder::Snapshots => "Snapshots",
            Folder::BackupDevices => "Backup Devices",
            Folder::ServerTriggers => "Server Triggers",
            Folder::AgentLogs => "SQL Server Agent Logs",
            Folder::ServerLogs => "SQL Server Logs",
            Folder::Agent => "SQL Server Agent",
            Folder::AgentAlerts => "Alerts",
            Folder::AgentOperators => "Operators",
            Folder::LinkedServers => "Linked Servers",
            Folder::RemoteServers => "Remote Servers",
            Folder::ServerAudits => "Server Audits",
            Folder::ServerAuditSpecifications => "Server Audit Specifications",
        }
    }

    /// What one object of the folder is called: "Table", "Materialized View".
    pub fn singular(self) -> &'static str {
        match self {
            Folder::Tables => "Table",
            Folder::SystemTables => "System Table",
            Folder::MaterializedViews => "Materialized View",
            Folder::Views => "View",
            Folder::SystemViews => "System View",
            Folder::Synonyms => "Synonym",
            Folder::Sequences => "Sequence",
            Folder::Constraints => "Constraint",
            Folder::Indexes => "Index",
            Folder::SystemIndexes => "System Index",
            Folder::Triggers => "Trigger",
            Folder::DatabaseTriggers => "Database Trigger",
            Folder::Procedures => "Procedure",
            Folder::SystemProcedures => "System Procedure",
            Folder::Functions => "Function",
            Folder::SystemFunctions => "System Function",
            Folder::Languages => "Language",
            Folder::Aggregates => "Aggregate",
            Folder::SystemAggregates => "System Aggregate",
            Folder::Operators => "Operator",
            Folder::SystemOperators => "System Operator",
            Folder::Rules => "Rule",
            Folder::Defaults => "Default",
            Folder::Domains => "Domain",
            Folder::Datatypes => "Datatype",
            Folder::Packages => "Package",
            Folder::Events => "Event",
            Folder::Tablespaces => "Tablespace",
            Folder::Processes => "Process",
            Folder::Users => "User",
            Folder::Roles => "Role",
            Folder::Schemas => "Schema",
            Folder::Databases => "Database",
            Folder::SystemSchemas => "System Schema",
            Folder::Datafiles => "Datafile",
            Folder::Directories => "Directory",
            Folder::RedoLogs => "Redo Log Group",
            Folder::Profiles => "Profile",
            Folder::Jobs => "Job",
            Folder::Locks => "Lock",
            Folder::DatabaseLinks => "Database Link",
            Folder::Nicknames => "Nickname",
            Folder::Modules => "Module",
            Folder::Variables => "Global Variable",
            Folder::BufferPools => "Buffer Pool",
            Folder::Wrappers => "Wrapper",
            Folder::Groups => "Group",
            Folder::Assemblies => "Assembly",
            Folder::XmlSchemaCollections => "XML Schema Collection",
            Folder::AsymmetricKeys => "Asymmetric Key",
            Folder::Certificates => "Certificate",
            Folder::SymmetricKeys => "Symmetric Key",
            Folder::AuditSpecifications => "Database Audit Specification",
            Folder::Snapshots => "Snapshot",
            Folder::BackupDevices => "Backup Device",
            Folder::ServerTriggers => "Trigger",
            Folder::AgentLogs | Folder::ServerLogs => "Log",
            Folder::Agent => "Agent",
            Folder::AgentAlerts => "Alert",
            Folder::AgentOperators => "Operator",
            Folder::LinkedServers => "Linked Server",
            Folder::RemoteServers => "Remote Server",
            Folder::ServerAudits => "Server Audit",
            Folder::ServerAuditSpecifications => "Server Audit Specification",
        }
    }

    /// Folders of objects that come with the database, which are not
    /// created, altered or dropped by hand.
    pub fn is_system(self) -> bool {
        matches!(
            self,
            Folder::SystemTables
                | Folder::SystemViews
                | Folder::SystemIndexes
                | Folder::SystemProcedures
                | Folder::SystemFunctions
                | Folder::SystemAggregates
                | Folder::SystemOperators
                | Folder::SystemSchemas
        )
    }

    /// Folders listed only to be looked at: the system's objects, and
    /// languages, which come with the server or an extension.
    pub fn is_read_only(self) -> bool {
        self.is_system()
            || matches!(
                self,
                Folder::Languages
                    | Folder::Datafiles
                    | Folder::RedoLogs
                    | Folder::Locks
                    | Folder::Jobs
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
            )
    }

    /// Folders of the server's, not a database's: their objects are listed
    /// with their schema, if they have one.
    pub fn is_server_level(self) -> bool {
        matches!(
            self,
            Folder::Tablespaces
                | Folder::Processes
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
                | Folder::BufferPools
                | Folder::Wrappers
                | Folder::Groups
        )
    }

    /// Folders whose object names show their schema.
    pub fn qualifies_names(self) -> bool {
        matches!(
            self,
            Folder::Tables | Folder::SystemTables | Folder::SystemViews | Folder::Domains
        )
    }
}

/// A child node, and whether it is known to have no children itself (a
/// leaf, a database that accepts no connections): such nodes show no
/// expander.
#[derive(Debug, Clone, PartialEq)]
pub struct Child {
    pub node: Node,
    pub empty: bool,
    /// Shown after its name: a database's state, such as Offline.
    pub note: Option<String>,
}

impl Child {
    /// A child that is empty only if it is a leaf.
    pub fn new(node: Node) -> Self {
        Self {
            empty: node.is_leaf(),
            node,
            note: None,
        }
    }
}

/// How to get a node's children.
#[derive(Debug, Clone)]
pub enum Expand {
    /// Known without asking the server.
    Fixed(Vec<Child>),
    /// Listed by a query.
    Query(Query),
}

/// A result row: one optional string per column.
pub type Row = Vec<Option<String>>;

/// A query listing a node's children.
#[derive(Debug, Clone)]
pub struct Query {
    /// Database to run it in; `None` means the server's registered database.
    pub database: Option<String>,
    pub sql: &'static str,
    /// Values for the `?` placeholders, in order.
    pub params: Vec<String>,
    /// Builds the children from the rows, given the parent node.
    pub children: tree::Lister,
}

#[cfg(test)]
mod tests {
    #[test]
    fn scripts_split_into_batches() {
        let script = "SELECT 1;\n go \n\nSELECT 2;\nGO\n";
        assert_eq!(super::batches(script, "GO"), ["SELECT 1;", "SELECT 2;"]);
        assert_eq!(
            super::batches(script, ""),
            ["SELECT 1;\n go \n\nSELECT 2;\nGO"]
        );
        assert!(super::batches("GO\n\n", "GO").is_empty());
    }

    #[test]
    fn scripts_separate_statements_with_go() {
        let statements = ["CREATE SCHEMA a".to_owned(), "DROP SCHEMA b".to_owned()];
        assert_eq!(
            super::script(&statements, "GO"),
            "CREATE SCHEMA a\nGO\nDROP SCHEMA b\nGO\n"
        );
        assert_eq!(
            super::script(&statements, ""),
            "CREATE SCHEMA a;\nDROP SCHEMA b;\n"
        );
    }
}
