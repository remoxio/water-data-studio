//! MySQL and MariaDB: the object tree and its catalog queries. A database
//! is a schema, so its folders sit right under it. The server has
//! Databases, Storage (MySQL's general tablespaces), Management and Security
//! (accounts and roles).

use crate::server_script::ServerKind;
use crate::tree::{Catalog, Layout, Parts};
use crate::{Folder, Node, TablePart};

mod accounts;
mod admin;
mod alter;
pub mod completion;
mod database;
pub mod ddl;
mod debug;
mod event;
mod forms;
pub mod legacy;
pub(crate) mod plan;
mod routine;
pub mod script;
mod scripting;
mod sequence;
pub(crate) use scripting::process_id;
pub mod table;
mod trigger;

pub struct MySql {
    pub(crate) maria: bool,
    /// MySQL 4.x: no information_schema, its catalog read through [`legacy`].
    pub(crate) legacy: bool,
}

pub static MYSQL: MySql = MySql {
    maria: false,
    legacy: false,
};
pub static MARIADB: MySql = MySql {
    maria: true,
    legacy: false,
};
pub static MYSQL4: MySql = MySql {
    maria: false,
    legacy: true,
};

const LEGACY_PARTS: [TablePart; 3] = [
    TablePart::Columns,
    TablePart::Constraints,
    TablePart::Indexes,
];

const MYSQL_FOLDERS: [Folder; 8] = [
    Folder::Tables,
    Folder::Views,
    Folder::Constraints,
    Folder::Indexes,
    Folder::Triggers,
    Folder::Procedures,
    Folder::Functions,
    Folder::Events,
];

const MARIADB_FOLDERS: [Folder; 10] = [
    Folder::Tables,
    Folder::Views,
    Folder::Sequences,
    Folder::Constraints,
    Folder::Indexes,
    Folder::Triggers,
    Folder::Procedures,
    Folder::Functions,
    Folder::Packages,
    Folder::Events,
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

const VIEW_PARTS: [TablePart; 2] = [TablePart::Columns, TablePart::Dependencies];

const DEPENDENCY_VIEW_PARTS: [TablePart; 1] = [TablePart::Columns];

impl Catalog for MySql {
    fn server_nodes(&self) -> Vec<Node> {
        if self.maria || self.legacy {
            vec![Node::Databases, Node::Management, Node::Security]
        } else {
            vec![
                Node::Databases,
                Node::Storage,
                Node::Management,
                Node::Security,
            ]
        }
    }

    fn databases(&self) -> &'static str {
        if self.legacy {
            legacy::DATABASES
        } else {
            DATABASES
        }
    }

    fn layout(&self) -> Layout {
        Layout::DatabaseIsSchema
    }

    fn schemas(&self) -> &'static str {
        self.none()
    }

    fn roles(&self, _in_database: bool, logins: bool) -> &'static str {
        if self.legacy {
            return if logins { LEGACY_USERS } else { legacy::NONE };
        }
        match (self.maria, logins) {
            (false, true) => MYSQL_USERS,
            (false, false) => MYSQL_ROLES,
            (true, true) => MARIADB_USERS,
            (true, false) => MARIADB_ROLES,
        }
    }

    fn tablespaces(&self) -> &'static str {
        if self.maria || self.legacy {
            self.none()
        } else {
            TABLESPACES
        }
    }

    fn role_members(&self, roles: bool) -> Option<&'static str> {
        if self.legacy {
            return None;
        }
        Some(match (self.maria, roles) {
            (false, true) => MYSQL_ROLE_MEMBERS,
            (false, false) => MYSQL_USER_MEMBERS,
            (true, true) => MARIADB_ROLE_MEMBERS,
            (true, false) => MARIADB_USER_MEMBERS,
        })
    }

    fn processes(&self) -> &'static str {
        if self.legacy {
            legacy::PROCESSES
        } else if self.maria {
            MARIADB_PROCESSES
        } else {
            MYSQL_PROCESSES
        }
    }

    fn security_nodes(&self) -> Vec<Node> {
        let logins: &[bool] = if self.legacy { &[true] } else { &[false, true] };
        logins
            .iter()
            .map(|logins| Node::Roles {
                db: None,
                logins: *logins,
            })
            .collect()
    }

    fn folders(&self) -> &'static [Folder] {
        if self.legacy {
            &[Folder::Tables]
        } else if self.maria {
            &MARIADB_FOLDERS
        } else {
            &MYSQL_FOLDERS
        }
    }

    fn folder_query(&self, folder: Folder) -> (&'static str, bool) {
        if self.legacy {
            return match folder {
                Folder::Tables => (legacy::TABLES, true),
                _ => (legacy::NONE, false),
            };
        }
        match folder {
            Folder::Tables => (TABLES, true),
            Folder::Views => (VIEWS, true),
            Folder::Sequences => (SEQUENCES, true),
            Folder::Constraints => (CONSTRAINTS, true),
            Folder::Indexes => (INDEXES, true),
            Folder::Triggers => (TRIGGERS, true),
            Folder::Procedures => (PROCEDURES, true),
            Folder::Functions => (FUNCTIONS, true),
            Folder::Packages => (PACKAGES, true),
            Folder::Events => (EVENTS, true),
            _ => (NONE, false),
        }
    }

    fn parts(&self, of: Parts) -> &'static [TablePart] {
        if self.legacy {
            return &LEGACY_PARTS;
        }
        match of {
            Parts::Table => &TABLE_PARTS,
            Parts::DependencyTable => &DEPENDENCY_PARTS,
            Parts::View | Parts::MaterializedView => &VIEW_PARTS,
            Parts::DependencyView | Parts::DependencyMaterializedView => &DEPENDENCY_VIEW_PARTS,
        }
    }

    fn part_query(&self, part: TablePart) -> Option<&'static str> {
        if self.legacy {
            return match part {
                TablePart::Columns => Some(legacy::TABLE_COLUMNS),
                TablePart::Constraints => Some(legacy::TABLE_CONSTRAINTS),
                TablePart::Indexes => Some(legacy::TABLE_INDEXES),
                TablePart::Dependencies => None,
                _ => Some(legacy::NONE),
            };
        }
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
        if self.legacy {
            legacy::NONE
        } else if self.maria {
            MARIADB_DEPENDS_ON
        } else {
            MYSQL_DEPENDS_ON
        }
    }

    fn referenced_by(&self) -> &'static str {
        if self.legacy {
            legacy::NONE
        } else if self.maria {
            MARIADB_REFERENCED_BY
        } else {
            MYSQL_REFERENCED_BY
        }
    }

    fn index_columns(&self) -> &'static str {
        if self.legacy {
            legacy::INDEX_COLUMNS
        } else if self.maria {
            MARIADB_INDEX_COLUMNS
        } else {
            MYSQL_INDEX_COLUMNS
        }
    }

    fn constraint_columns(&self) -> &'static str {
        if self.legacy {
            legacy::CONSTRAINT_COLUMNS
        } else {
            CONSTRAINT_COLUMNS
        }
    }
}

impl MySql {
    fn none(&self) -> &'static str {
        if self.legacy { legacy::NONE } else { NONE }
    }
}

pub const VERSION: &str = "select version()";

/// Data Compare's tables and views: (database, name), in the database
/// connected to. No parameters.
pub const DATA_TABLES: &str = "\
select table_schema, table_name from information_schema.tables
where table_schema = database()
order by 2";

/// A table's columns for Data Compare: (name, type, its place in the primary
/// key, '1' when generated, '1' when read through hex()). Takes the schema and
/// the table.
pub const DATA_COLUMNS: &str = "\
select c.column_name, c.column_type, k.ordinal_position,
case when c.extra like '%VIRTUAL GENERATED%' or c.extra like '%STORED GENERATED%'
or c.extra like '%PERSISTENT GENERATED%' then '1' else '0' end,
case when c.data_type in ('binary', 'varbinary', 'tinyblob', 'blob', 'mediumblob', 'longblob',
'geometry', 'point', 'linestring', 'polygon', 'multipoint', 'multilinestring', 'multipolygon',
'geometrycollection', 'geomcollection') then '1' else '0' end
from information_schema.columns c
left join information_schema.key_column_usage k on k.table_schema = c.table_schema
and k.table_name = c.table_name and k.column_name = c.column_name and k.constraint_name = 'PRIMARY'
where c.table_schema = ? and c.table_name = ?
order by c.ordinal_position";

/// Nothing; for folders the server does not have.
const NONE: &str = "select '' as s, '' as n from dual where 1 = 0";

const DATABASES: &str = "\
select schema_name, '1' from information_schema.schemata
order by schema_name";

const LEGACY_USERS: &str = "select concat(User, '@', Host) from mysql.user order by User, Host";

/// MySQL marks a role by locking it with an expired, empty password; one
/// granted to someone is a role in any case.
macro_rules! is_role {
    ($u:literal) => {
        concat!(
            "((",
            $u,
            ".account_locked = 'Y' and ",
            $u,
            ".password_expired = 'Y' and ",
            $u,
            ".authentication_string = '')\n",
            "  or exists (select 1 from mysql.role_edges x where x.from_user = ",
            $u,
            ".user and x.from_host = ",
            $u,
            ".host))"
        )
    };
}

const MYSQL_ROLES: &str = concat!(
    "select concat(u.user, '@', u.host) from mysql.user u\nwhere ",
    is_role!("u"),
    "\norder by u.user, u.host"
);

const MYSQL_USERS: &str = concat!(
    "select concat(u.user, '@', u.host) from mysql.user u\nwhere not ",
    is_role!("u"),
    "\norder by u.user, u.host"
);

/// The accounts a role is granted to. Takes the role.
macro_rules! mysql_members {
    ($roles:literal) => {
        concat!(
            "select concat(r.to_user, '@', r.to_host) from mysql.role_edges r\n",
            "join mysql.user u on u.user = r.to_user and u.host = r.to_host\n",
            "where concat(r.from_user, '@', r.from_host) = ? and ",
            $roles,
            is_role!("u"),
            "\norder by 1"
        )
    };
}

const MYSQL_ROLE_MEMBERS: &str = mysql_members!("");
const MYSQL_USER_MEMBERS: &str = mysql_members!("not ");

const MARIADB_ROLES: &str = "\
select user from mysql.user where is_role = 'Y' order by user";

const MARIADB_USERS: &str = "\
select concat(user, '@', host) from mysql.user
where is_role = 'N'
order by user, host";

/// Roles are granted to roles without a host.
const MARIADB_ROLE_MEMBERS: &str = "\
select user from mysql.roles_mapping where role = ? and host = '' order by 1";

const MARIADB_USER_MEMBERS: &str = "\
select concat(user, '@', host) from mysql.roles_mapping where role = ? and host <> ''
order by 1";

const TABLESPACES: &str = "\
select name from information_schema.innodb_tablespaces
where space_type = 'General' and name <> 'mysql'
order by name";

/// (id, "id - user (host) - command").
macro_rules! processes {
    ($table:literal) => {
        concat!(
            "select cast(id as char), concat(id, ' - ', coalesce(user, '?'),\n",
            "  case when coalesce(host, '') = '' then '' else concat(' (', host, ')') end,\n",
            "  ' - ', coalesce(command, ''))\n",
            "from ",
            $table,
            "\norder by id"
        )
    };
}

const MYSQL_PROCESSES: &str = processes!("performance_schema.processlist");
const MARIADB_PROCESSES: &str = processes!("information_schema.processlist");

/// The tables of a database of the given types.
macro_rules! tables {
    ($types:literal) => {
        concat!(
            "select table_schema as schema_name, table_name as object_name\n",
            "from information_schema.tables\n",
            "where table_schema = ? and table_type in (",
            $types,
            ")\n",
            "order by table_name"
        )
    };
}

/// MariaDB lists system-versioned tables apart.
const TABLES: &str = tables!("'BASE TABLE', 'SYSTEM VERSIONED'");
/// `information_schema` holds system views.
const VIEWS: &str = tables!("'VIEW', 'SYSTEM VIEW'");
const SEQUENCES: &str = tables!("'SEQUENCE'");

const CONSTRAINTS: &str = "\
select constraint_schema as schema_name, constraint_name as object_name, table_name
from information_schema.table_constraints
where constraint_schema = ?
order by constraint_name, table_name";

const INDEXES: &str = "\
select distinct index_schema as schema_name, index_name as object_name, table_name
from information_schema.statistics
where table_schema = ?
order by index_name, table_name";

const TRIGGERS: &str = "\
select trigger_schema as schema_name, trigger_name as object_name,
  event_object_table as table_name
from information_schema.triggers
where trigger_schema = ?
order by trigger_name";

macro_rules! routines {
    ($type:literal) => {
        concat!(
            "select routine_schema as schema_name, routine_name as object_name\n",
            "from information_schema.routines\n",
            "where routine_schema = ? and routine_type = '",
            $type,
            "'\n",
            "order by routine_name"
        )
    };
}

const PROCEDURES: &str = routines!("PROCEDURE");
const FUNCTIONS: &str = routines!("FUNCTION");
/// The specification; its body has the same name.
const PACKAGES: &str = routines!("PACKAGE");

const EVENTS: &str = "\
select event_schema as schema_name, event_name as object_name
from information_schema.events
where event_schema = ?
order by event_name";

/// ENUM and SET columns show their type without the values.
const TABLE_COLUMNS: &str = "\
select column_name as item, concat(column_name, ' (',
  case when data_type in ('enum', 'set') then data_type else column_type end, ')') as label
from information_schema.columns
where table_schema = ? and table_name = ?
order by ordinal_position";

const TABLE_CONSTRAINTS: &str = "\
select constraint_name as item, constraint_name as label
from information_schema.table_constraints
where table_schema = ? and table_name = ?
order by constraint_name";

const TABLE_INDEXES: &str = "\
select distinct index_name as item, index_name as label
from information_schema.statistics
where table_schema = ? and table_name = ?
order by index_name";

const TABLE_TRIGGERS: &str = "\
select trigger_name as item, trigger_name as label
from information_schema.triggers
where event_object_schema = ? and event_object_table = ?
order by trigger_name";

/// The key columns of a primary key, unique key or foreign key; checks name
/// none.
const CONSTRAINT_COLUMNS: &str = "\
select column_name, column_name from information_schema.key_column_usage
where table_schema = ? and table_name = ? and constraint_name = ?
order by ordinal_position";

/// Functional key parts show their expression.
const MYSQL_INDEX_COLUMNS: &str = "\
select cast(seq_in_index as char), concat(coalesce(column_name, concat('(', expression, ')')),
  case collation when 'A' then ' (ASC)' when 'D' then ' (DESC)' else '' end)
from information_schema.statistics
where table_schema = ? and table_name = ? and index_name = ?
order by seq_in_index";

const MARIADB_INDEX_COLUMNS: &str = "\
select cast(seq_in_index as char), concat(column_name,
  case collation when 'A' then ' (ASC)' when 'D' then ' (DESC)' else '' end)
from information_schema.statistics
where table_schema = ? and table_name = ? and index_name = ?
order by seq_in_index";

/// The tables the table's foreign keys reference, or what a view reads.
/// (kind, label, schema, name); the label has the database only when it is
/// another one.
macro_rules! depends_on {
    ($reads:literal) => {
        concat!(
            "with t as (select cast(? as char(64)) as s, cast(? as char(64)) as n)\n",
            "select kind, label, schema_name, name from (\n",
            "  select distinct 'table' as kind, if(f.unique_constraint_schema = t.s, f.referenced_table_name,\n",
            "      concat(f.unique_constraint_schema, '.', f.referenced_table_name)) as label,\n",
            "    f.unique_constraint_schema as schema_name, f.referenced_table_name as name\n",
            "  from information_schema.referential_constraints f\n",
            "  join t on f.constraint_schema = t.s and f.table_name = t.n\n",
            "  union\n",
            "  select if(x.table_type = 'VIEW', 'view', 'table'),\n",
            "    if(x.table_schema = t.s, x.table_name, concat(x.table_schema, '.', x.table_name)),\n",
            "    x.table_schema, x.table_name\n",
            $reads,
            ") d\n",
            "order by label"
        )
    };
}

const MYSQL_DEPENDS_ON: &str = depends_on!(
    "  from information_schema.view_table_usage u join t on u.view_schema = t.s and u.view_name = t.n\n  join information_schema.tables x on x.table_schema = u.table_schema and x.table_name = u.table_name\n"
);

/// As [`MARIADB_REFERENCED_BY`] finds the views reading a table.
const MARIADB_DEPENDS_ON: &str = depends_on!(
    "  from information_schema.views v join t on v.table_schema = t.s and v.table_name = t.n\n  join information_schema.tables x\n  on v.view_definition like concat('%`', replace(x.table_schema, '_', '\\\\_'), '`.`', replace(x.table_name, '_', '\\\\_'), '`%')\n  where not (x.table_schema = t.s and x.table_name = t.n)\n"
);

/// What uses the table: its indexes and triggers, other tables' foreign
/// keys and the views that read it. (kind, label, schema, name), labelled
/// as [`DEPENDS_ON`] labels them.
macro_rules! referenced_by {
    ($views:literal) => {
        concat!(
            "with t as (select cast(? as char(64)) as s, cast(? as char(64)) as n)\n",
            "select kind, label, schema_name, name from (\n",
            "  select distinct 'index' as kind, i.index_name as label, '' as schema_name, i.index_name as name\n",
            "  from information_schema.statistics i join t on i.table_schema = t.s and i.table_name = t.n\n",
            "  union\n",
            "  select 'trigger', tr.trigger_name, '', tr.trigger_name from information_schema.triggers tr\n",
            "  join t on tr.event_object_schema = t.s and tr.event_object_table = t.n\n",
            "  union\n",
            "  select 'table', if(f.constraint_schema = t.s, f.table_name, concat(f.constraint_schema, '.', f.table_name)),\n    f.constraint_schema, f.table_name\n",
            "  from information_schema.referential_constraints f\n",
            "  join t on f.unique_constraint_schema = t.s and f.referenced_table_name = t.n\n",
            "  where not (f.constraint_schema = t.s and f.table_name = t.n)\n",
            "  union\n",
            $views,
            ") x\n",
            "order by kind <> 'index', label"
        )
    };
}

const MYSQL_REFERENCED_BY: &str = referenced_by!(
    "  select 'view', if(v.view_schema = t.s, v.view_name, concat(v.view_schema, '.', v.view_name)),\n    v.view_schema, v.view_name\n  from information_schema.view_table_usage v join t on v.table_schema = t.s and v.table_name = t.n\n"
);

/// MariaDB keeps no view usage; a view's stored query names every table
/// quoted and qualified.
const MARIADB_REFERENCED_BY: &str = referenced_by!(
    "  select 'view', if(v.table_schema = t.s, v.table_name, concat(v.table_schema, '.', v.table_name)),\n    v.table_schema, v.table_name\n  from information_schema.views v join t\n  on v.view_definition like concat('%`', replace(t.s, '_', '\\\\_'), '`.`', replace(t.n, '_', '\\\\_'), '`%')\n"
);

/// The accounts every server has.
macro_rules! not_system {
    ($u:literal) => {
        concat!(
            $u,
            ".user not in ('mysql.sys', 'mysql.session', 'mysql.infoschema', 'mariadb.sys')\n",
            "  and not (",
            $u,
            ".user in ('root', 'mysql') and ",
            $u,
            ".host = 'localhost')"
        )
    };
}

const SERVER_DATABASES: &str = "\
select '', schema_name from information_schema.schemata
where schema_name not in ('mysql', 'sys', 'information_schema', 'performance_schema')
order by 2";

/// Databases, then roles, then users; the system schemas and accounts are
/// left out.
pub(crate) const MYSQL_SERVER_KINDS: &[ServerKind] = &[
    ServerKind {
        folder: Folder::Databases,
        label: "Databases",
        singular: "Database",
        list: SERVER_DATABASES,
        drop: None,
    },
    ServerKind {
        folder: Folder::Roles,
        label: "Roles",
        singular: "Role",
        list: concat!(
            "select '', concat(u.user, '@', u.host) from mysql.user u\nwhere ",
            is_role!("u"),
            "\n  and ",
            not_system!("u"),
            "\norder by 2"
        ),
        drop: None,
    },
    ServerKind {
        folder: Folder::Users,
        label: "Users",
        singular: "User",
        list: concat!(
            "select '', concat(u.user, '@', u.host) from mysql.user u\nwhere not ",
            is_role!("u"),
            "\n  and ",
            not_system!("u"),
            "\norder by 2"
        ),
        drop: None,
    },
];

pub(crate) const MARIADB_SERVER_KINDS: &[ServerKind] = &[
    MYSQL_SERVER_KINDS[0],
    ServerKind {
        folder: Folder::Roles,
        label: "Roles",
        singular: "Role",
        list: "select '', user from mysql.user where is_role = 'Y' order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Users,
        label: "Users",
        singular: "User",
        list: concat!(
            "select '', concat(u.user, '@', u.host) from mysql.user u\n",
            "where u.is_role = 'N' and ",
            not_system!("u"),
            "\norder by 2"
        ),
        drop: None,
    },
];

#[cfg(test)]
mod tests {
    use crate::{Dialect, Expand, Node};

    #[test]
    fn server_nodes() {
        let labels = |dialect: Dialect| {
            let Expand::Fixed(children) = dialect.expand(&Node::Server) else {
                panic!("server children are fixed");
            };
            children.iter().map(|c| c.node.label()).collect::<Vec<_>>()
        };
        assert_eq!(
            labels(Dialect::MySql),
            ["Databases", "Storage", "Management", "Security"]
        );
        assert_eq!(
            labels(Dialect::MariaDb),
            ["Databases", "Management", "Security"]
        );
    }
}
