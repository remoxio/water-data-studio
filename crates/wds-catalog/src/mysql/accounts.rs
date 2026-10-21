//! MySQL and MariaDB users and roles. Their privileges come from the grant
//! tables: `mysql.user` and `mysql.db` hold one column per privilege, the
//! object tables a set.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use super::alter::grant_changes;
use super::table::literal;
use super::{MySql, ddl};
use crate::accounts::{AccountDef, Accounts, ObjectGrant, Privileges};
use crate::scripts::Reads;
use crate::table::Privilege::{self, *};
use crate::tree::text;
use crate::{Folder, Quote, Row};

/// The privileges with their columns in `mysql.user` and `mysql.db`.
const COLUMNS: &[(Privilege, &str)] = &[
    (Select, "Select_priv"),
    (Insert, "Insert_priv"),
    (Update, "Update_priv"),
    (Delete, "Delete_priv"),
    (Create, "Create_priv"),
    (Drop, "Drop_priv"),
    (Index, "Index_priv"),
    (Alter, "Alter_priv"),
    (References, "References_priv"),
    (AlterRoutine, "Alter_routine_priv"),
    (CreateRoutine, "Create_routine_priv"),
    (CreateView, "Create_view_priv"),
    (ShowView, "Show_view_priv"),
    (Reload, "Reload_priv"),
    (Shutdown, "Shutdown_priv"),
    (Process, "Process_priv"),
    (File, "File_priv"),
    (CreateUser, "Create_user_priv"),
    (CreateTemporaryTables, "Create_tmp_table_priv"),
    (LockTables, "Lock_tables_priv"),
    (ShowDatabases, "Show_db_priv"),
    (Execute, "Execute_priv"),
    (ReplicationClient, "Repl_client_priv"),
    (ReplicationSlave, "Repl_slave_priv"),
    (Super, "Super_priv"),
    (CreateTablespace, "Create_tablespace_priv"),
    (Event, "Event_priv"),
    (Trigger, "Trigger_priv"),
    (CreateRole, "Create_role_priv"),
    (DropRole, "Drop_role_priv"),
    (DeleteHistory, "Delete_history_priv"),
    (ShowCreateRoutine, "Show_create_routine_priv"),
];

const MYSQL_SERVER: &[Privilege] = &[
    Select,
    Insert,
    Update,
    Delete,
    Create,
    Drop,
    Index,
    Alter,
    References,
    AlterRoutine,
    CreateRoutine,
    CreateView,
    ShowView,
    Reload,
    Shutdown,
    Process,
    File,
    CreateUser,
    CreateTemporaryTables,
    LockTables,
    ShowDatabases,
    Execute,
    ReplicationClient,
    ReplicationSlave,
    Super,
    CreateTablespace,
    Event,
    Trigger,
    CreateRole,
    DropRole,
];

const MARIADB_SERVER: &[Privilege] = &[
    Select,
    Insert,
    Update,
    Delete,
    Create,
    Drop,
    Index,
    Alter,
    References,
    AlterRoutine,
    CreateRoutine,
    CreateView,
    ShowView,
    Reload,
    Shutdown,
    Process,
    File,
    CreateUser,
    CreateTemporaryTables,
    LockTables,
    ShowDatabases,
    Execute,
    ReplicationClient,
    ReplicationSlave,
    Super,
    CreateTablespace,
    Event,
    Trigger,
    DeleteHistory,
];

const MYSQL_DATABASE: &[Privilege] = &[
    Select,
    Insert,
    Update,
    Delete,
    Create,
    Drop,
    Index,
    Alter,
    References,
    AlterRoutine,
    CreateRoutine,
    CreateView,
    ShowView,
    CreateTemporaryTables,
    LockTables,
    Execute,
    Event,
    Trigger,
];

const MARIADB_DATABASE: &[Privilege] = &[
    Select,
    Insert,
    Update,
    Delete,
    Create,
    Drop,
    Index,
    Alter,
    References,
    AlterRoutine,
    CreateRoutine,
    CreateView,
    ShowView,
    CreateTemporaryTables,
    LockTables,
    Execute,
    Event,
    Trigger,
    DeleteHistory,
    ShowCreateRoutine,
];

const TABLE: &[Privilege] = &[
    Select, Insert, Update, Delete, Create, Drop, Index, Alter, References, CreateView, ShowView,
    Trigger,
];

const MARIADB_TABLE: &[Privilege] = &[
    Select,
    Insert,
    Update,
    Delete,
    Create,
    Drop,
    Index,
    Alter,
    References,
    CreateView,
    ShowView,
    Trigger,
    DeleteHistory,
];

const ROUTINE: &[Privilege] = &[Execute, AlterRoutine];

const KINDS: &[Folder] = &[
    Folder::Tables,
    Folder::Views,
    Folder::Procedures,
    Folder::Functions,
];

/// An account of a grant table, as the tree names it: MariaDB's roles have
/// no host.
macro_rules! account {
    ($t:literal) => {
        concat!(
            "case when ",
            $t,
            ".host = '' then ",
            $t,
            ".user else concat(",
            $t,
            ".user, '@', ",
            $t,
            ".host) end"
        )
    };
}

/// (privilege, grantable) on the server, or (database, privilege,
/// grantable). Takes the account.
fn privileges_query(table: &str, privileges: &[Privilege], database: bool) -> String {
    let columns: Vec<(Privilege, &str)> = COLUMNS
        .iter()
        .copied()
        .filter(|(p, _)| privileges.contains(p))
        .collect();
    let keywords: Vec<String> = columns
        .iter()
        .map(|(p, _)| format!("select '{}' as keyword", p.keyword()))
        .collect();
    let cases: String = columns
        .iter()
        .map(|(p, column)| format!(" when '{}' then t.{column}", p.keyword()))
        .collect();
    let (db, order) = if database {
        ("t.db, ", "1, 2")
    } else {
        ("", "1")
    };
    format!(
        "select {db}p.keyword, case when t.grant_priv = 'Y' then '1' else '0' end\n\
         from {table} t cross join ({}) p\n\
         where {} = ? and case p.keyword{cases} end = 'Y'\n\
         order by {order}",
        keywords.join(" union all "),
        account!("t"),
    )
}

static MYSQL_SERVER_PRIVILEGES: LazyLock<String> =
    LazyLock::new(|| privileges_query("mysql.user", MYSQL_SERVER, false));
static MARIADB_SERVER_PRIVILEGES: LazyLock<String> =
    LazyLock::new(|| privileges_query("mysql.user", MARIADB_SERVER, false));
static MYSQL_DATABASE_PRIVILEGES: LazyLock<String> =
    LazyLock::new(|| privileges_query("mysql.db", MYSQL_DATABASE, true));
static MARIADB_DATABASE_PRIVILEGES: LazyLock<String> =
    LazyLock::new(|| privileges_query("mysql.db", MARIADB_DATABASE, true));

/// The roles granted to an account. Takes the account.
const MYSQL_ROLES_OF: &str = "\
select concat(from_user, '@', from_host) from mysql.role_edges
where concat(to_user, '@', to_host) = ?
order by 1";

const MARIADB_ROLES_OF: &str = concat!(
    "select role from mysql.roles_mapping m where ",
    account!("m"),
    " = ? order by 1"
);

const DATABASES: &str = "select schema_name from information_schema.schemata order by 1";

/// The tables or views of a database with an account's privileges on
/// them: (name, privilege set). Takes the account and database.
macro_rules! table_grants {
    ($types:literal) => {
        concat!(
            "select t.table_name, coalesce(p.table_priv, '') from information_schema.tables t\n",
            "left join mysql.tables_priv p on p.db = t.table_schema and p.table_name = t.table_name\n",
            "  and ",
            account!("p"),
            " = ?\n",
            "where t.table_schema = ? and t.table_type in (",
            $types,
            ")\n",
            "order by t.table_name"
        )
    };
}

macro_rules! routine_grants {
    ($type:literal) => {
        concat!(
            "select r.routine_name, coalesce(p.proc_priv, '') from information_schema.routines r\n",
            "left join mysql.procs_priv p on p.db = r.routine_schema and p.routine_name = r.routine_name\n",
            "  and p.routine_type = r.routine_type and ",
            account!("p"),
            " = ?\n",
            "where r.routine_schema = ? and r.routine_type = '",
            $type,
            "'\n",
            "order by r.routine_name"
        )
    };
}

const TABLE_GRANTS: &str = table_grants!("'BASE TABLE', 'SYSTEM VERSIONED'");
const VIEW_GRANTS: &str = table_grants!("'VIEW'");
const PROCEDURE_GRANTS: &str = routine_grants!("PROCEDURE");
const FUNCTION_GRANTS: &str = routine_grants!("FUNCTION");

/// A grant table's privilege set, `Select,Insert,Grant`; Grant is the
/// grant option.
fn privilege_set(set: &str) -> Privileges {
    let grantable = set.split(',').any(|p| p == "Grant");
    set.split(',')
        .filter_map(|p| match p {
            "Delete versioning rows" => Some(DeleteHistory),
            p => Privilege::parse(p),
        })
        .map(|p| (p, grantable))
        .collect()
}

impl MySql {
    fn split<'a>(&self, account: &'a str, role: bool) -> (&'a str, &'a str) {
        match account.rsplit_once('@') {
            Some((name, host)) if self.hosts(role) => (name, host),
            _ => (account, ""),
        }
    }

    /// `kind`'s object as GRANT names it.
    fn object(&self, database: &str, name: &str, kind: Folder, quote: Quote) -> String {
        let name = ddl::qualified(database, name, quote);
        match kind {
            Folder::Procedures => format!("PROCEDURE {name}"),
            Folder::Functions => format!("FUNCTION {name}"),
            _ => name,
        }
    }
}

impl Accounts for MySql {
    fn hosts(&self, role: bool) -> bool {
        !(self.maria && role)
    }

    fn server_privileges(&self) -> &'static [Privilege] {
        if self.maria {
            MARIADB_SERVER
        } else {
            MYSQL_SERVER
        }
    }

    fn database_privileges(&self) -> &'static [Privilege] {
        if self.maria {
            MARIADB_DATABASE
        } else {
            MYSQL_DATABASE
        }
    }

    fn object_kinds(&self) -> &'static [Folder] {
        KINDS
    }

    fn object_privileges(&self, kind: Folder) -> &'static [Privilege] {
        match kind {
            Folder::Procedures | Folder::Functions => ROUTINE,
            _ if self.maria => MARIADB_TABLE,
            _ => TABLE,
        }
    }

    fn lists(&self) -> Reads {
        use crate::tree::Catalog;
        vec![(self.roles(false, false), vec![]), (DATABASES, vec![])]
    }

    fn reads(&self, account: &str) -> Reads {
        let (roles, server, database): (&'static str, &'static str, &'static str) = if self.maria {
            (
                MARIADB_ROLES_OF,
                &MARIADB_SERVER_PRIVILEGES,
                &MARIADB_DATABASE_PRIVILEGES,
            )
        } else {
            (
                MYSQL_ROLES_OF,
                &MYSQL_SERVER_PRIVILEGES,
                &MYSQL_DATABASE_PRIVILEGES,
            )
        };
        let params = vec![account.to_owned()];
        vec![
            (roles, params.clone()),
            (server, params.clone()),
            (database, params),
        ]
    }

    fn account_def(&self, account: &str, role: bool, rows: &[Vec<Row>]) -> AccountDef {
        let (name, host) = self.split(account, role);
        let mut access: BTreeMap<String, Privileges> = BTreeMap::new();
        for row in &rows[1] {
            if let Some(p) = Privilege::parse(&text(row, 0)) {
                access
                    .entry(String::new())
                    .or_default()
                    .insert(p, text(row, 1) == "1");
            }
        }
        for row in &rows[2] {
            if let Some(p) = Privilege::parse(&text(row, 1)) {
                access
                    .entry(text(row, 0))
                    .or_default()
                    .insert(p, text(row, 2) == "1");
            }
        }
        AccountDef {
            name: name.to_owned(),
            host: host.to_owned(),
            role,
            password: String::new(),
            roles: rows[0].iter().map(|row| text(row, 0)).collect(),
            access,
            ..Default::default()
        }
    }

    fn object_reads(&self, account: &str, database: &str, kind: Folder) -> Reads {
        let sql = match kind {
            Folder::Views => VIEW_GRANTS,
            Folder::Procedures => PROCEDURE_GRANTS,
            Folder::Functions => FUNCTION_GRANTS,
            _ => TABLE_GRANTS,
        };
        vec![(sql, vec![account.to_owned(), database.to_owned()])]
    }

    fn object_grants(&self, rows: &[Vec<Row>]) -> Vec<ObjectGrant> {
        rows[0]
            .iter()
            .map(|row| ObjectGrant {
                object: text(row, 0),
                privileges: privilege_set(&text(row, 1)),
            })
            .collect()
    }

    fn create(&self, def: &AccountDef, quote: Quote) -> Vec<String> {
        let mut def = def.clone();
        if self.hosts(def.role) && def.host.is_empty() {
            def.host = "%".into();
        }
        let account = ddl::account(&def.account());
        let mut create = if def.role {
            format!("CREATE ROLE {account}")
        } else {
            format!("CREATE USER {account}")
        };
        if !def.role && !def.password.is_empty() {
            create.push_str(&format!(" IDENTIFIED BY {}", literal(&def.password)));
        }
        let empty = AccountDef {
            name: def.name.clone(),
            host: def.host.clone(),
            role: def.role,
            ..Default::default()
        };
        def.password.clear();
        let mut statements = vec![create];
        statements.extend(self.alter(&empty, &def, quote));
        statements
    }

    fn alter(&self, old: &AccountDef, new: &AccountDef, quote: Quote) -> Vec<String> {
        let account = ddl::account(&new.account());
        let mut statements = Vec::new();
        if !new.role && !new.password.is_empty() {
            statements.push(format!(
                "ALTER USER {account} IDENTIFIED BY {}",
                literal(&new.password)
            ));
        }
        for role in old.roles.iter().filter(|r| !new.roles.contains(r)) {
            statements.push(format!("REVOKE {} FROM {account}", ddl::account(role)));
        }
        for role in new.roles.iter().filter(|r| !old.roles.contains(r)) {
            statements.push(format!("GRANT {} TO {account}", ddl::account(role)));
        }
        let none = Privileges::new();
        let levels: Vec<&String> = new
            .access
            .keys()
            .chain(old.access.keys().filter(|k| !new.access.contains_key(*k)))
            .collect();
        for level in levels {
            let object = if level.is_empty() {
                "*.*".to_owned()
            } else {
                format!("{}.*", ddl::name(level, quote))
            };
            statements.extend(grant_changes(
                &object,
                &account,
                old.access.get(level).unwrap_or(&none),
                new.access.get(level).unwrap_or(&none),
                None,
            ));
        }
        statements
    }

    fn alter_objects(
        &self,
        account: &str,
        database: &str,
        kind: Folder,
        old: &[ObjectGrant],
        new: &[ObjectGrant],
        quote: Quote,
    ) -> Vec<String> {
        let none = Privileges::new();
        let grantee = ddl::account(account);
        let find = |grants: &[ObjectGrant], object: &str| {
            grants
                .iter()
                .find(|g| g.object == object)
                .map_or(none.clone(), |g| g.privileges.clone())
        };
        let mut seen = Vec::new();
        let mut statements = Vec::new();
        for object in new.iter().chain(old).map(|g| g.object.as_str()) {
            if seen.contains(&object) {
                continue;
            }
            seen.push(object);
            statements.extend(grant_changes(
                &self.object(database, object, kind, quote),
                &grantee,
                &find(old, object),
                &find(new, object),
                None,
            ));
        }
        statements
    }

    fn drop(&self, account: &str, role: bool) -> String {
        let kind = if role { "ROLE" } else { "USER" };
        format!("DROP {kind} {}", ddl::account(account))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mysql::{MARIADB, MYSQL};

    #[test]
    fn creates_and_alters_accounts() {
        let def = AccountDef {
            name: "reader".into(),
            role: true,
            roles: vec!["hydro_readers@%".into()],
            access: [
                (String::new(), [(Process, false)].into()),
                (
                    "waterdata".into(),
                    [(Select, false), (ShowView, true)].into(),
                ),
            ]
            .into(),
            ..Default::default()
        };
        assert_eq!(
            MYSQL.create(&def, Quote::Needed),
            [
                "CREATE ROLE 'reader'@'%'",
                "GRANT 'hydro_readers'@'%' TO 'reader'@'%'",
                "GRANT PROCESS ON *.* TO 'reader'@'%'",
                "GRANT SELECT ON waterdata.* TO 'reader'@'%'",
                "GRANT SHOW VIEW ON waterdata.* TO 'reader'@'%' WITH GRANT OPTION",
            ]
        );
        assert_eq!(
            MARIADB.create(&def, Quote::Needed)[0],
            "CREATE ROLE 'reader'"
        );
        let user = AccountDef {
            name: "analyst".into(),
            host: "%".into(),
            ..Default::default()
        };
        let changed = AccountDef {
            password: "it's".into(),
            ..user.clone()
        };
        assert_eq!(
            MYSQL.alter(&user, &changed, Quote::Needed),
            ["ALTER USER 'analyst'@'%' IDENTIFIED BY 'it''s'"]
        );
        assert_eq!(MYSQL.drop("analyst@%", false), "DROP USER 'analyst'@'%'");
    }

    #[test]
    fn object_privileges() {
        let old = vec![ObjectGrant {
            object: "stations".into(),
            privileges: privilege_set("Select,Update,Grant"),
        }];
        let new = vec![ObjectGrant {
            object: "stations".into(),
            privileges: [(Select, false)].into(),
        }];
        assert_eq!(
            MYSQL.alter_objects(
                "analyst@%",
                "waterdata",
                Folder::Tables,
                &old,
                &new,
                Quote::Needed
            ),
            [
                "REVOKE UPDATE ON waterdata.stations FROM 'analyst'@'%'",
                "REVOKE GRANT OPTION ON waterdata.stations FROM 'analyst'@'%'",
            ]
        );
        let routine = vec![ObjectGrant {
            object: "station_stats".into(),
            privileges: [(Execute, false)].into(),
        }];
        assert_eq!(
            MYSQL.alter_objects(
                "r@%",
                "waterdata",
                Folder::Procedures,
                &[],
                &routine,
                Quote::Needed
            ),
            ["GRANT EXECUTE ON PROCEDURE waterdata.station_stats TO 'r'@'%'"]
        );
    }
}
