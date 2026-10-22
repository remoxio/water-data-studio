//! Logins and server roles of SQL Server, and the users and roles of each
//! database. The server's are managed from master: server permissions are
//! granted only there. A database's are read and changed in it, and their
//! object permissions go by schema.

use std::collections::{BTreeMap, BTreeSet};

use super::alter::grant_changes;
use super::script::literal;
use super::{SqlServer, ddl, routine, sequence, table};
use crate::accounts::{AccountDef, Accounts, ObjectGrant, Privileges, Setting, SettingKind};
use crate::scripts::Reads;
use crate::table::Privilege::{self, *};
use crate::tree::text;
use crate::{Folder, Quote, Row};

const SERVER_ROLES: &str = "\
select name from sys.server_principals
where type = 'R' and name <> 'public' and name not like '##%' order by 1";
const DATABASES: &str = "select name from sys.databases order by 1";
const SERVER_PERMISSIONS: &str =
    "select permission_name from sys.fn_builtin_permissions('SERVER') order by 1";
const LANGUAGES: &str = "select name from sys.syslanguages order by 1";

/// Where [`SqlServer::lists`] has them.
const DATABASE_LIST: usize = 1;
const SERVER_PERMISSION_LIST: usize = 2;
const LANGUAGE_LIST: usize = 3;

/// One row: (default database, default language, '1' when the password
/// policy is checked, '1' when its expiration is, '1' when disabled).
/// Takes the login.
const LOGIN: &str = "\
select coalesce(p.default_database_name, ''), coalesce(p.default_language_name, ''),
  case when l.is_policy_checked = 1 then '1' else '0' end,
  case when l.is_expiration_checked = 1 then '1' else '0' end,
  case when p.is_disabled = 1 then '1' else '0' end
from sys.server_principals p
left join sys.sql_logins l on l.principal_id = p.principal_id
where p.name = ?";

/// (server role) it is a member of. Takes the login or role.
const SERVER_MEMBER_OF: &str = "\
select r.name from sys.server_role_members m
join sys.server_principals r on r.principal_id = m.role_principal_id
join sys.server_principals p on p.principal_id = m.member_principal_id
where p.name = ? order by 1";

/// (permission, '1' with grant option) on the server. Takes the login or
/// role.
const SERVER_GRANTED: &str = "\
select permission_name, case when state = 'W' then '1' else '0' end
from sys.server_permissions
where class = 100 and state in ('G', 'W')
  and grantee_principal_id = (select principal_id from sys.server_principals where name = ?)
order by 1";

const DEFAULT_DATABASE: &str = "default_database";
const DEFAULT_LANGUAGE: &str = "default_language";
const CHECK_POLICY: &str = "check_policy";
const CHECK_EXPIRATION: &str = "check_expiration";
const DISABLED: &str = "disabled";

const LOGIN_SETTINGS: &[Setting] = &[
    Setting {
        key: DEFAULT_DATABASE,
        label: "Default Database:",
        kind: SettingKind::Choice(DATABASE_LIST),
    },
    Setting {
        key: DEFAULT_LANGUAGE,
        label: "Default Language:",
        kind: SettingKind::Choice(LANGUAGE_LIST),
    },
    Setting {
        key: CHECK_POLICY,
        label: "Enforce Password Policy",
        kind: SettingKind::Check,
    },
    Setting {
        key: CHECK_EXPIRATION,
        label: "Enforce Password Expiration",
        kind: SettingKind::Check,
    },
    Setting {
        key: DISABLED,
        label: "Login Disabled",
        kind: SettingKind::Check,
    },
];

fn setting<'d>(def: &'d AccountDef, key: &str) -> &'d str {
    def.settings.get(key).map_or("", |v| v.trim())
}

fn on(def: &AccountDef, key: &str) -> bool {
    setting(def, key) == "1"
}

fn switch(value: bool) -> &'static str {
    if value { "ON" } else { "OFF" }
}

/// A Windows login or group, which has no password of SQL Server's.
fn windows(name: &str) -> bool {
    name.contains('\\')
}

/// GRANT and REVOKE turning the permissions on the server or database
/// `old` into `new`.
fn by_name(old: &BTreeMap<String, bool>, new: &BTreeMap<String, bool>, to: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let revoked: Vec<&String> = old.keys().filter(|p| !new.contains_key(*p)).collect();
    for permission in revoked {
        let cascade = if old[permission] { " CASCADE" } else { "" };
        statements.push(format!("REVOKE {permission} FROM {to}{cascade}"));
    }
    for (permission, &option) in new {
        match (old.get(permission), option) {
            (Some(&before), _) if before == option => {}
            (Some(true), false) => statements.push(format!(
                "REVOKE GRANT OPTION FOR {permission} FROM {to} CASCADE"
            )),
            (_, true) => {
                statements.push(format!("GRANT {permission} TO {to} WITH GRANT OPTION"));
            }
            (_, false) => statements.push(format!("GRANT {permission} TO {to}")),
        }
    }
    statements
}

/// Membership changes: `add` and `remove` take the role.
fn memberships(
    old: &[String],
    new: &[String],
    add: impl Fn(&str) -> String,
    remove: impl Fn(&str) -> String,
) -> Vec<String> {
    let mut statements: Vec<String> = new
        .iter()
        .filter(|r| !old.contains(r))
        .map(|r| add(r))
        .collect();
    statements.extend(old.iter().filter(|r| !new.contains(r)).map(|r| remove(r)));
    statements
}

impl Accounts for SqlServer {
    fn hosts(&self, _role: bool) -> bool {
        false
    }

    fn server_privileges(&self) -> &'static [Privilege] {
        &[]
    }

    fn database_privileges(&self) -> &'static [Privilege] {
        &[]
    }

    fn object_kinds(&self) -> &'static [Folder] {
        &[]
    }

    fn object_privileges(&self, _kind: Folder) -> &'static [Privilege] {
        &[]
    }

    fn lists(&self) -> Reads {
        [SERVER_ROLES, DATABASES, SERVER_PERMISSIONS, LANGUAGES]
            .map(|sql| (sql, Vec::new()))
            .into()
    }

    fn settings(&self, role: bool) -> &'static [Setting] {
        if role { &[] } else { LOGIN_SETTINGS }
    }

    fn new_account(&self, role: bool) -> AccountDef {
        AccountDef {
            role,
            settings: [(CHECK_POLICY.to_owned(), "1".to_owned())].into(),
            ..Default::default()
        }
    }

    fn home_database(&self) -> Option<&'static str> {
        Some("master")
    }

    fn noun(&self, role: bool) -> &'static str {
        if role { "Server Role" } else { "Login" }
    }

    fn system_privileges(&self) -> Option<usize> {
        Some(SERVER_PERMISSION_LIST)
    }

    fn system_label(&self) -> &'static str {
        "Server Permissions"
    }

    fn reads(&self, account: &str) -> Reads {
        let params = vec![account.to_owned()];
        [LOGIN, SERVER_MEMBER_OF, SERVER_GRANTED]
            .map(|sql| (sql, params.clone()))
            .into()
    }

    fn account_def(&self, account: &str, role: bool, rows: &[Vec<Row>]) -> AccountDef {
        let mut settings = BTreeMap::new();
        if let Some(row) = rows[0].first().filter(|_| !role) {
            for (ix, key) in [DEFAULT_DATABASE, DEFAULT_LANGUAGE].into_iter().enumerate() {
                if !text(row, ix).is_empty() {
                    settings.insert(key.to_owned(), text(row, ix));
                }
            }
            for (ix, key) in [CHECK_POLICY, CHECK_EXPIRATION, DISABLED]
                .into_iter()
                .enumerate()
            {
                if text(row, ix + 2) == "1" {
                    settings.insert(key.to_owned(), "1".to_owned());
                }
            }
        }
        AccountDef {
            name: account.to_owned(),
            role,
            roles: rows[1].iter().map(|row| text(row, 0)).collect(),
            system: rows[2]
                .iter()
                .map(|row| (text(row, 0), text(row, 1) == "1"))
                .collect(),
            settings,
            ..Default::default()
        }
    }

    fn object_reads(&self, _account: &str, _database: &str, _kind: Folder) -> Reads {
        Vec::new()
    }

    fn object_grants(&self, _rows: &[Vec<Row>]) -> Vec<ObjectGrant> {
        Vec::new()
    }

    fn create(&self, def: &AccountDef, quote: Quote) -> Vec<String> {
        let name = ddl::name(&def.name, quote);
        let create = if def.role {
            format!("CREATE SERVER ROLE {name}")
        } else {
            let mut options = Vec::new();
            if !windows(&def.name) {
                options.push(format!("PASSWORD = {}", literal(&def.password)));
            }
            for (key, clause) in [
                (DEFAULT_DATABASE, "DEFAULT_DATABASE"),
                (DEFAULT_LANGUAGE, "DEFAULT_LANGUAGE"),
            ] {
                if !setting(def, key).is_empty() {
                    options.push(format!(
                        "{clause} = {}",
                        ddl::name(setting(def, key), quote)
                    ));
                }
            }
            if !windows(&def.name) {
                options.push(format!("CHECK_POLICY = {}", switch(on(def, CHECK_POLICY))));
                options.push(format!(
                    "CHECK_EXPIRATION = {}",
                    switch(on(def, CHECK_EXPIRATION))
                ));
            }
            let from = if windows(&def.name) {
                " FROM WINDOWS"
            } else {
                ""
            };
            if options.is_empty() {
                format!("CREATE LOGIN {name}{from}")
            } else {
                format!("CREATE LOGIN {name}{from} WITH {}", options.join(", "))
            }
        };
        let created = AccountDef {
            name: def.name.clone(),
            role: def.role,
            settings: def
                .settings
                .iter()
                .filter(|(key, _)| *key != DISABLED)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            ..Default::default()
        };
        let mut statements = vec![create];
        statements.extend(self.alter(
            &created,
            &AccountDef {
                password: String::new(),
                ..def.clone()
            },
            quote,
        ));
        statements
    }

    fn alter(&self, old: &AccountDef, new: &AccountDef, quote: Quote) -> Vec<String> {
        let name = ddl::name(&new.name, quote);
        let mut statements = Vec::new();
        if !new.role {
            let login = format!("ALTER LOGIN {name}");
            let mut options = Vec::new();
            if !new.password.is_empty() {
                options.push(format!("PASSWORD = {}", literal(&new.password)));
            }
            for (key, clause) in [
                (DEFAULT_DATABASE, "DEFAULT_DATABASE"),
                (DEFAULT_LANGUAGE, "DEFAULT_LANGUAGE"),
            ] {
                let value = setting(new, key);
                if value != setting(old, key) && !value.is_empty() {
                    options.push(format!("{clause} = {}", ddl::name(value, quote)));
                }
            }
            if !options.is_empty() {
                statements.push(format!("{login} WITH {}", options.join(", ")));
            }
            // Expiration is checked only under the policy.
            let policy = (on(old, CHECK_POLICY) != on(new, CHECK_POLICY)).then(|| {
                format!(
                    "{login} WITH CHECK_POLICY = {}",
                    switch(on(new, CHECK_POLICY))
                )
            });
            let expiration = (on(old, CHECK_EXPIRATION) != on(new, CHECK_EXPIRATION)).then(|| {
                format!(
                    "{login} WITH CHECK_EXPIRATION = {}",
                    switch(on(new, CHECK_EXPIRATION))
                )
            });
            if on(new, CHECK_POLICY) {
                statements.extend(policy.into_iter().chain(expiration));
            } else {
                statements.extend(expiration.into_iter().chain(policy));
            }
            if on(old, DISABLED) != on(new, DISABLED) {
                let state = if on(new, DISABLED) {
                    "DISABLE"
                } else {
                    "ENABLE"
                };
                statements.push(format!("{login} {state}"));
            }
        }
        statements.extend(memberships(
            &old.roles,
            &new.roles,
            |r| {
                format!(
                    "ALTER SERVER ROLE {} ADD MEMBER {name}",
                    ddl::name(r, quote)
                )
            },
            |r| {
                format!(
                    "ALTER SERVER ROLE {} DROP MEMBER {name}",
                    ddl::name(r, quote)
                )
            },
        ));
        statements.extend(by_name(&old.system, &new.system, &name));
        statements
    }

    fn alter_objects(
        &self,
        _account: &str,
        _database: &str,
        _kind: Folder,
        _old: &[ObjectGrant],
        _new: &[ObjectGrant],
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }

    fn drop(&self, account: &str, role: bool) -> String {
        let name = ddl::name(account, Quote::Needed);
        if role {
            format!("DROP SERVER ROLE {name}")
        } else {
            format!("DROP LOGIN {name}")
        }
    }
}

/// The users and roles of one database.
pub struct DatabaseAccounts;

pub static DATABASE_ACCOUNTS: DatabaseAccounts = DatabaseAccounts;

const DATABASE_ROLES: &str = "\
select name from sys.database_principals where type = 'R' and name <> 'public' order by 1";
/// Without the schemas of the fixed roles.
const SCHEMAS: &str = "\
select name from sys.schemas
where name not in ('sys', 'INFORMATION_SCHEMA') and schema_id not between 16384 and 16399
order by 1";
const DATABASE_PERMISSIONS: &str =
    "select permission_name from sys.fn_builtin_permissions('DATABASE') order by 1";
const LOGINS: &str = "\
select name from sys.server_principals
where type in ('S', 'U', 'G', 'C', 'K') and name not like '##%' order by 1";

const SCHEMA_LIST: usize = 1;
const DATABASE_PERMISSION_LIST: usize = 2;
const LOGIN_LIST: usize = 3;

/// One row: (login, default schema). Takes the user.
const USER: &str = "\
select coalesce(sp.name, ''), coalesce(dp.default_schema_name, '')
from sys.database_principals dp
left join sys.server_principals sp on sp.sid = dp.sid
where dp.name = ?";

/// (role) it is a member of. Takes the user or role.
const DATABASE_MEMBER_OF: &str = "\
select r.name from sys.database_role_members m
join sys.database_principals r on r.principal_id = m.role_principal_id
join sys.database_principals p on p.principal_id = m.member_principal_id
where p.name = ? order by 1";

/// (permission, '1' with grant option) on the database. Takes the user or
/// role.
const DATABASE_GRANTED: &str = "\
select permission_name, case when state = 'W' then '1' else '0' end
from sys.database_permissions
where class = 0 and state in ('G', 'W') and grantee_principal_id = database_principal_id(?)
order by 1";

/// The objects of some types in a schema with a principal's permissions
/// on them: (name, "SELECT+,INSERT", + with grant option). Takes the
/// principal and schema.
macro_rules! object_grants {
    ($types:literal) => {
        concat!(
            "select o.name, (select string_agg(p.permission_name + ",
            "case when p.state = 'W' then '+' else '' end, ',') ",
            "from sys.database_permissions p where p.class = 1 and p.major_id = o.object_id ",
            "and p.minor_id = 0 and p.state in ('G', 'W') ",
            "and p.grantee_principal_id = database_principal_id(?))\n",
            "from sys.objects o where o.schema_id = schema_id(?) and o.is_ms_shipped = 0 ",
            "and o.type in (",
            $types,
            ")\norder by 1"
        )
    };
}

const LOGIN_KEY: &str = "login";
const DEFAULT_SCHEMA: &str = "default_schema";

const USER_SETTINGS: &[Setting] = &[
    Setting {
        key: LOGIN_KEY,
        label: "Login:",
        kind: SettingKind::Choice(LOGIN_LIST),
    },
    Setting {
        key: DEFAULT_SCHEMA,
        label: "Default Schema:",
        kind: SettingKind::Choice(SCHEMA_LIST),
    },
];

const KINDS: &[Folder] = &[
    Folder::Tables,
    Folder::Views,
    Folder::Procedures,
    Folder::Functions,
    Folder::Sequences,
];

const FUNCTION: &[Privilege] = &[
    Execute,
    Select,
    References,
    Alter,
    Control,
    TakeOwnership,
    ViewDefinition,
];

impl Accounts for DatabaseAccounts {
    fn hosts(&self, _role: bool) -> bool {
        false
    }

    fn server_privileges(&self) -> &'static [Privilege] {
        &[]
    }

    fn database_privileges(&self) -> &'static [Privilege] {
        &[]
    }

    fn object_kinds(&self) -> &'static [Folder] {
        KINDS
    }

    fn object_privileges(&self, kind: Folder) -> &'static [Privilege] {
        match kind {
            Folder::Procedures => &routine::PROCEDURE_PRIVILEGES,
            Folder::Functions => FUNCTION,
            Folder::Sequences => &sequence::PRIVILEGES,
            _ => &table::TABLE_PRIVILEGES,
        }
    }

    fn lists(&self) -> Reads {
        [DATABASE_ROLES, SCHEMAS, DATABASE_PERMISSIONS, LOGINS]
            .map(|sql| (sql, Vec::new()))
            .into()
    }

    fn settings(&self, role: bool) -> &'static [Setting] {
        if role { &[] } else { USER_SETTINGS }
    }

    fn database_label(&self) -> &'static str {
        "Schema:"
    }

    fn user_passwords(&self) -> bool {
        false
    }

    fn system_privileges(&self) -> Option<usize> {
        Some(DATABASE_PERMISSION_LIST)
    }

    fn system_label(&self) -> &'static str {
        "Database Permissions"
    }

    fn reads(&self, account: &str) -> Reads {
        let params = vec![account.to_owned()];
        [USER, DATABASE_MEMBER_OF, DATABASE_GRANTED]
            .map(|sql| (sql, params.clone()))
            .into()
    }

    fn account_def(&self, account: &str, role: bool, rows: &[Vec<Row>]) -> AccountDef {
        let mut settings = BTreeMap::new();
        if let Some(row) = rows[0].first().filter(|_| !role) {
            for (ix, key) in [LOGIN_KEY, DEFAULT_SCHEMA].into_iter().enumerate() {
                if !text(row, ix).is_empty() {
                    settings.insert(key.to_owned(), text(row, ix));
                }
            }
        }
        AccountDef {
            name: account.to_owned(),
            role,
            roles: rows[1].iter().map(|row| text(row, 0)).collect(),
            system: rows[2]
                .iter()
                .map(|row| (text(row, 0), text(row, 1) == "1"))
                .collect(),
            settings,
            ..Default::default()
        }
    }

    fn object_reads(&self, account: &str, schema: &str, kind: Folder) -> Reads {
        let sql = match kind {
            Folder::Views => object_grants!("'V'"),
            Folder::Procedures => object_grants!("'P', 'PC'"),
            Folder::Functions => object_grants!("'FN', 'IF', 'TF', 'FS', 'FT'"),
            Folder::Sequences => object_grants!("'SO'"),
            _ => object_grants!("'U'"),
        };
        vec![(sql, vec![account.to_owned(), schema.to_owned()])]
    }

    fn object_grants(&self, rows: &[Vec<Row>]) -> Vec<ObjectGrant> {
        rows[0]
            .iter()
            .map(|row| ObjectGrant {
                object: text(row, 0),
                privileges: text(row, 1)
                    .split(',')
                    .filter_map(|granted| {
                        let option = granted.ends_with('+');
                        Privilege::parse(granted.trim_end_matches('+')).map(|p| (p, option))
                    })
                    .collect(),
            })
            .collect()
    }

    fn create(&self, def: &AccountDef, quote: Quote) -> Vec<String> {
        let name = ddl::name(&def.name, quote);
        let create = if def.role {
            format!("CREATE ROLE {name}")
        } else {
            let login = match setting(def, LOGIN_KEY) {
                "" => " WITHOUT LOGIN".to_owned(),
                login => format!(" FOR LOGIN {}", ddl::name(login, quote)),
            };
            match setting(def, DEFAULT_SCHEMA) {
                "" => format!("CREATE USER {name}{login}"),
                schema => format!(
                    "CREATE USER {name}{login} WITH DEFAULT_SCHEMA = {}",
                    ddl::name(schema, quote)
                ),
            }
        };
        // A new user has CONNECT already.
        let created = AccountDef {
            name: def.name.clone(),
            role: def.role,
            settings: def.settings.clone(),
            system: def
                .system
                .iter()
                .filter(|(p, option)| !def.role && *p == "CONNECT" && !**option)
                .map(|(p, o)| (p.clone(), *o))
                .collect(),
            ..Default::default()
        };
        let mut statements = vec![create];
        statements.extend(self.alter(&created, def, quote));
        statements
    }

    fn alter(&self, old: &AccountDef, new: &AccountDef, quote: Quote) -> Vec<String> {
        let name = ddl::name(&new.name, quote);
        let mut statements = Vec::new();
        if !new.role {
            let mut options = Vec::new();
            for (key, clause) in [(LOGIN_KEY, "LOGIN"), (DEFAULT_SCHEMA, "DEFAULT_SCHEMA")] {
                let value = setting(new, key);
                if value != setting(old, key) && !value.is_empty() {
                    options.push(format!("{clause} = {}", ddl::name(value, quote)));
                }
            }
            if !options.is_empty() {
                statements.push(format!("ALTER USER {name} WITH {}", options.join(", ")));
            }
        }
        statements.extend(memberships(
            &old.roles,
            &new.roles,
            |r| format!("ALTER ROLE {} ADD MEMBER {name}", ddl::name(r, quote)),
            |r| format!("ALTER ROLE {} DROP MEMBER {name}", ddl::name(r, quote)),
        ));
        statements.extend(by_name(&old.system, &new.system, &name));
        statements
    }

    fn alter_objects(
        &self,
        account: &str,
        schema: &str,
        _kind: Folder,
        old: &[ObjectGrant],
        new: &[ObjectGrant],
        quote: Quote,
    ) -> Vec<String> {
        let to = ddl::name(account, quote);
        let none = Privileges::new();
        let find = |grants: &[ObjectGrant], object: &str| {
            grants
                .iter()
                .find(|g| g.object == object)
                .map_or(none.clone(), |g| g.privileges.clone())
        };
        let objects: BTreeSet<&str> = new.iter().chain(old).map(|g| g.object.as_str()).collect();
        objects
            .into_iter()
            .flat_map(|object| {
                let target = format!("OBJECT::{}", ddl::qualified(schema, object, quote));
                grant_changes(&target, &to, &find(old, object), &find(new, object), None)
            })
            .collect()
    }

    fn drop(&self, account: &str, role: bool) -> String {
        let name = ddl::name(account, Quote::Needed);
        if role {
            format!("DROP ROLE {name}")
        } else {
            format!("DROP USER {name}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_alters_a_login() {
        let mut def = SqlServer.new_account(false);
        def.name = "gauge feed".into();
        def.password = "It's_2026".into();
        def.settings
            .insert(DEFAULT_DATABASE.into(), "waterdata".into());
        def.settings.insert(DISABLED.into(), "1".into());
        def.roles = vec!["dbcreator".into()];
        def.system.insert("VIEW SERVER STATE".into(), false);
        assert_eq!(
            SqlServer.create(&def, Quote::Needed),
            [
                "CREATE LOGIN [gauge feed] WITH PASSWORD = N'It''s_2026', \
                 DEFAULT_DATABASE = waterdata, CHECK_POLICY = ON, CHECK_EXPIRATION = OFF",
                "ALTER LOGIN [gauge feed] DISABLE",
                "ALTER SERVER ROLE dbcreator ADD MEMBER [gauge feed]",
                "GRANT VIEW SERVER STATE TO [gauge feed]",
            ]
        );
        let mut changed = def.clone();
        changed.password.clear();
        changed.settings.remove(CHECK_POLICY);
        changed.settings.remove(DISABLED);
        changed.roles.clear();
        changed.system.insert("VIEW SERVER STATE".into(), true);
        assert_eq!(
            SqlServer.alter(&def, &changed, Quote::Needed),
            [
                "ALTER LOGIN [gauge feed] WITH CHECK_POLICY = OFF",
                "ALTER LOGIN [gauge feed] ENABLE",
                "ALTER SERVER ROLE dbcreator DROP MEMBER [gauge feed]",
                "GRANT VIEW SERVER STATE TO [gauge feed] WITH GRANT OPTION",
            ]
        );
    }

    #[test]
    fn creates_a_database_user() {
        let mut def = DATABASE_ACCOUNTS.new_account(false);
        def.name = "gauge".into();
        def.settings.insert(LOGIN_KEY.into(), "gauge_login".into());
        def.settings.insert(DEFAULT_SCHEMA.into(), "hydro".into());
        def.roles = vec!["db_datareader".into()];
        def.system.insert("CONNECT".into(), false);
        def.system.insert("CREATE TABLE".into(), false);
        assert_eq!(
            DATABASE_ACCOUNTS.create(&def, Quote::Needed),
            [
                "CREATE USER gauge FOR LOGIN gauge_login WITH DEFAULT_SCHEMA = hydro",
                "ALTER ROLE db_datareader ADD MEMBER gauge",
                "GRANT CREATE TABLE TO gauge",
            ]
        );
    }
}
