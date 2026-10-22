//! Users and roles of Oracle: their profile, tablespaces, quotas and
//! status, the roles and system privileges granted by name, which roles are
//! in effect at login, and object privileges by schema. Read from the DBA_
//! views, which managing them needs anyway.

use std::collections::{BTreeMap, BTreeSet};

use super::Oracle;
use super::ddl::qualified;
use crate::accounts::{AccountDef, Accounts, ObjectGrant, Privileges, Setting, SettingKind};
use crate::scripts::Reads;
use crate::table::Privilege::{self, *};
use crate::tree::text;
use crate::{Folder, Quote, Row};

const ROLES: &str = "select role from dba_roles order by 1";
const SCHEMAS: &str = "select username from dba_users order by 1";
const SYSTEM_PRIVILEGES: &str = "select name from system_privilege_map order by 1";
const PROFILES: &str = "select distinct profile from dba_profiles order by 1";
const TABLESPACES: &str =
    "select tablespace_name from dba_tablespaces where contents = 'PERMANENT' order by 1";
const TEMPORARY: &str =
    "select tablespace_name from dba_tablespaces where contents = 'TEMPORARY' order by 1";

/// Where [`Oracle::lists`] has them.
const SYSTEM_LIST: usize = 2;
const PROFILE_LIST: usize = 3;
const TABLESPACE_LIST: usize = 4;
const TEMPORARY_LIST: usize = 5;

const PROFILE: &str = "profile";
const DEFAULT_TABLESPACE: &str = "default_tablespace";
const TEMPORARY_TABLESPACE: &str = "temporary_tablespace";
const LOCKED: &str = "locked";
const EXPIRE: &str = "expire";

const USER_SETTINGS: &[Setting] = &[
    Setting {
        key: PROFILE,
        label: "Profile:",
        kind: SettingKind::Choice(PROFILE_LIST),
    },
    Setting {
        key: DEFAULT_TABLESPACE,
        label: "Default Tablespace:",
        kind: SettingKind::Choice(TABLESPACE_LIST),
    },
    Setting {
        key: TEMPORARY_TABLESPACE,
        label: "Temporary Tablespace:",
        kind: SettingKind::Choice(TEMPORARY_LIST),
    },
    Setting {
        key: LOCKED,
        label: "Account Locked",
        kind: SettingKind::Check,
    },
    Setting {
        key: EXPIRE,
        label: "Expire Password Now",
        kind: SettingKind::Check,
    },
];

/// One row for a user: (default tablespace, temporary tablespace, profile,
/// status); none for a role. Takes the account.
const USER: &str = "\
select default_tablespace, temporary_tablespace, profile, account_status
from dba_users where username = ?";

/// (role, "YES" with admin option, "YES" in effect at login). Takes the
/// account.
const GRANTED_ROLES: &str = "\
select granted_role, admin_option, default_role from dba_role_privs
where grantee = ? order by 1";

/// (privilege, "YES" with admin option). Takes the account.
const GRANTED_SYSTEM: &str = "\
select privilege, admin_option from dba_sys_privs where grantee = ? order by 1";

/// (tablespace, bytes, -1 for unlimited). Takes the account.
const QUOTAS: &str = "\
select tablespace_name, max_bytes from dba_ts_quotas where username = ? order by 1";

/// The objects of one type in a schema with an account's privileges on
/// them: (name, "SELECT+,INSERT", + with grant option). Takes the account
/// and schema.
macro_rules! object_grants {
    ($type:literal) => {
        concat!(
            "select o.object_name, (select listagg(p.privilege || ",
            "case when p.grantable = 'YES' then '+' end, ',') ",
            "within group (order by p.privilege) from dba_tab_privs p ",
            "where p.owner = o.owner and p.table_name = o.object_name and p.grantee = ?)\n",
            "from dba_objects o where o.owner = ? and o.object_type = '",
            $type,
            "'\n",
            // As the tree, without the server's own tables.
            "and o.secondary = 'N' and not (o.object_name like 'AQ$%' or o.object_name like 'DM$%' ",
            "or o.object_name like 'MLOG$%' or o.object_name like 'RUPD$%' ",
            "or o.object_name like 'VECTOR$%' or o.object_name like 'ORA$%' ",
            "or o.object_name like 'DR$%' or o.object_name like 'SYS_IOT_OVER%' ",
            "or exists (select 1 from dba_queue_tables q where q.owner = o.owner and q.queue_table = o.object_name) ",
            "or exists (select 1 from dba_nested_tables n where n.owner = o.owner and n.table_name = o.object_name))\n",
            "order by 1"
        )
    };
}

const KINDS: &[Folder] = &[
    Folder::Tables,
    Folder::Views,
    Folder::Sequences,
    Folder::Procedures,
    Folder::Functions,
    Folder::Packages,
];

const TABLE: &[Privilege] = &[Select, Insert, Update, Delete, Alter, Index, References];
const VIEW: &[Privilege] = &[Select, Insert, Update, Delete, References];
const SEQUENCE: &[Privilege] = &[Select, Alter];
const ROUTINE: &[Privilege] = &[Execute];

/// An account, role, profile or tablespace name: one in capitals is left
/// as it is, though a reserved word, which these clauses take.
fn name(name: &str, quote: Quote) -> String {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || "_$#".contains(c));
    if plain {
        name.to_owned()
    } else {
        super::ddl::name(name, quote)
    }
}

/// A password as IDENTIFIED BY takes it.
fn password(password: &str) -> String {
    format!("\"{password}\"")
}

/// Bytes as a quota: UNLIMITED, 10M, 512K.
fn quota(bytes: &str) -> String {
    match bytes.parse::<i64>() {
        Ok(-1) => "UNLIMITED".into(),
        Ok(n) if n > 0 && n % (1 << 30) == 0 => format!("{}G", n >> 30),
        Ok(n) if n > 0 && n % (1 << 20) == 0 => format!("{}M", n >> 20),
        Ok(n) if n > 0 && n % (1 << 10) == 0 => format!("{}K", n >> 10),
        _ => bytes.to_owned(),
    }
}

fn setting<'d>(def: &'d AccountDef, key: &str) -> &'d str {
    def.settings.get(key).map_or("", String::as_str)
}

impl Accounts for Oracle {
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
            Folder::Tables => TABLE,
            Folder::Views => VIEW,
            Folder::Sequences => SEQUENCE,
            _ => ROUTINE,
        }
    }

    fn lists(&self) -> Reads {
        [
            ROLES,
            SCHEMAS,
            SYSTEM_PRIVILEGES,
            PROFILES,
            TABLESPACES,
            TEMPORARY,
        ]
        .map(|sql| (sql, Vec::new()))
        .into()
    }

    fn settings(&self, role: bool) -> &'static [Setting] {
        if role { &[] } else { USER_SETTINGS }
    }

    fn role_passwords(&self) -> bool {
        true
    }

    fn database_label(&self) -> &'static str {
        "Schema:"
    }

    fn system_privileges(&self) -> Option<usize> {
        Some(SYSTEM_LIST)
    }

    fn default_roles(&self) -> bool {
        true
    }

    fn quotas(&self) -> Option<usize> {
        Some(TABLESPACE_LIST)
    }

    fn reads(&self, account: &str) -> Reads {
        let params = vec![account.to_owned()];
        [USER, GRANTED_ROLES, GRANTED_SYSTEM, QUOTAS]
            .map(|sql| (sql, params.clone()))
            .into()
    }

    fn account_def(&self, account: &str, role: bool, rows: &[Vec<Row>]) -> AccountDef {
        let mut settings = BTreeMap::new();
        if let Some(user) = rows[0].first() {
            settings.insert(DEFAULT_TABLESPACE.to_owned(), text(user, 0));
            settings.insert(TEMPORARY_TABLESPACE.to_owned(), text(user, 1));
            settings.insert(PROFILE.to_owned(), text(user, 2));
            if text(user, 3).contains("LOCKED") {
                settings.insert(LOCKED.to_owned(), "1".into());
            }
        }
        let yes = |row: &Row, ix| text(row, ix) == "YES";
        AccountDef {
            name: account.to_owned(),
            role,
            roles: rows[1].iter().map(|row| text(row, 0)).collect(),
            default_roles: rows[1]
                .iter()
                .filter(|row| yes(row, 2))
                .map(|row| text(row, 0))
                .collect(),
            system: rows[2]
                .iter()
                .map(|row| (text(row, 0), yes(row, 1)))
                .collect(),
            quotas: rows[3]
                .iter()
                .map(|row| (text(row, 0), quota(&text(row, 1))))
                .collect(),
            settings,
            ..Default::default()
        }
    }

    fn object_reads(&self, account: &str, database: &str, kind: Folder) -> Reads {
        let sql = match kind {
            Folder::Views => object_grants!("VIEW"),
            Folder::Sequences => object_grants!("SEQUENCE"),
            Folder::Procedures => object_grants!("PROCEDURE"),
            Folder::Functions => object_grants!("FUNCTION"),
            Folder::Packages => object_grants!("PACKAGE"),
            _ => object_grants!("TABLE"),
        };
        vec![(sql, vec![account.to_owned(), database.to_owned()])]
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
        let account = name(&def.name, quote);
        let create = if def.role {
            match def.password.as_str() {
                "" => format!("CREATE ROLE {account} NOT IDENTIFIED"),
                given => format!("CREATE ROLE {account} IDENTIFIED BY {}", password(given)),
            }
        } else {
            let mut create = format!(
                "CREATE USER {account} IDENTIFIED BY {}",
                password(&def.password)
            );
            create.push_str(&user_clauses(&AccountDef::default(), def, quote));
            create
        };
        // What CREATE gave it already.
        let created = AccountDef {
            name: def.name.clone(),
            role: def.role,
            settings: def.settings.clone(),
            quotas: def.quotas.clone(),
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
        let account = name(&new.name, quote);
        let mut statements = Vec::new();
        if new.role {
            if !new.password.is_empty() {
                statements.push(format!(
                    "ALTER ROLE {account} IDENTIFIED BY {}",
                    password(&new.password)
                ));
            }
        } else {
            let mut clauses = String::new();
            if !new.password.is_empty() {
                clauses.push_str(&format!(" IDENTIFIED BY {}", password(&new.password)));
            }
            clauses.push_str(&user_clauses(old, new, quote));
            if !clauses.is_empty() {
                statements.push(format!("ALTER USER {account}{clauses}"));
            }
        }
        for role in old.roles.iter().filter(|r| !new.roles.contains(r)) {
            statements.push(format!("REVOKE {} FROM {account}", name(role, quote)));
        }
        for role in new.roles.iter().filter(|r| !old.roles.contains(r)) {
            statements.push(format!("GRANT {} TO {account}", name(role, quote)));
        }
        for (privilege, admin) in &old.system {
            match new.system.get(privilege) {
                None => statements.push(format!("REVOKE {privilege} FROM {account}")),
                // The admin option is taken away with the privilege.
                Some(false) if *admin => {
                    statements.push(format!("REVOKE {privilege} FROM {account}"));
                    statements.push(format!("GRANT {privilege} TO {account}"));
                }
                _ => {}
            }
        }
        for (privilege, admin) in &new.system {
            let suffix = if *admin { " WITH ADMIN OPTION" } else { "" };
            match old.system.get(privilege) {
                None => statements.push(format!("GRANT {privilege} TO {account}{suffix}")),
                Some(false) if *admin => {
                    statements.push(format!("GRANT {privilege} TO {account}{suffix}"))
                }
                _ => {}
            }
        }
        if !new.role {
            let defaults = |def: &AccountDef| -> BTreeSet<String> {
                def.default_roles
                    .iter()
                    .filter(|r| def.roles.contains(r))
                    .cloned()
                    .collect()
            };
            let all = |def: &AccountDef| def.roles.iter().cloned().collect::<BTreeSet<_>>();
            // While all its roles are in effect, a role granted is too;
            // otherwise not.
            let before = defaults(old);
            let given = if before == all(old) {
                all(new)
            } else {
                before.intersection(&all(new)).cloned().collect()
            };
            let after = defaults(new);
            if after != given {
                let which = if after.len() == new.roles.len() && !after.is_empty() {
                    "ALL".to_owned()
                } else if after.is_empty() {
                    "NONE".to_owned()
                } else {
                    after
                        .iter()
                        .map(|r| name(r, quote))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                statements.push(format!("ALTER USER {account} DEFAULT ROLE {which}"));
            }
        }
        statements
    }

    fn alter_objects(
        &self,
        account: &str,
        database: &str,
        _kind: Folder,
        old: &[ObjectGrant],
        new: &[ObjectGrant],
        quote: Quote,
    ) -> Vec<String> {
        let grantee = name(account, quote);
        let none = Privileges::new();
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
            let on = qualified(database, object, quote);
            let (before, after) = (find(old, object), find(new, object));
            // A grant option is taken away with the privilege, so those
            // that lose it are revoked and granted again.
            let revoked: Vec<Privilege> = before
                .iter()
                .filter(|(p, option)| match after.get(*p) {
                    None => true,
                    Some(kept) => **option && !kept,
                })
                .map(|(p, _)| *p)
                .collect();
            if !revoked.is_empty() {
                statements.push(format!(
                    "REVOKE {} ON {on} FROM {grantee}",
                    keywords(&revoked)
                ));
            }
            for option in [false, true] {
                let granted: Vec<Privilege> = after
                    .iter()
                    .filter(|(_, o)| **o == option)
                    .filter(|(p, o)| {
                        revoked.contains(*p) || before.get(*p).is_none_or(|b| !b && **o)
                    })
                    .map(|(p, _)| *p)
                    .collect();
                if !granted.is_empty() {
                    let suffix = if option { " WITH GRANT OPTION" } else { "" };
                    statements.push(format!(
                        "GRANT {} ON {on} TO {grantee}{suffix}",
                        keywords(&granted)
                    ));
                }
            }
        }
        statements
    }

    fn drop(&self, account: &str, role: bool) -> String {
        let kind = if role { "ROLE" } else { "USER" };
        format!("DROP {kind} {}", name(account, Quote::Needed))
    }
}

fn keywords(privileges: &[Privilege]) -> String {
    privileges
        .iter()
        .map(|p| p.keyword())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The clauses of CREATE or ALTER USER for what changed from `old`.
fn user_clauses(old: &AccountDef, new: &AccountDef, quote: Quote) -> String {
    let mut clauses = String::new();
    for (key, keyword) in [
        (DEFAULT_TABLESPACE, "DEFAULT TABLESPACE"),
        (TEMPORARY_TABLESPACE, "TEMPORARY TABLESPACE"),
    ] {
        let value = setting(new, key);
        if !value.is_empty() && value != setting(old, key) {
            clauses.push_str(&format!(" {keyword} {}", name(value, quote)));
        }
    }
    for (tablespace, size) in &new.quotas {
        if old.quotas.get(tablespace) != Some(size) {
            clauses.push_str(&format!(" QUOTA {size} ON {}", name(tablespace, quote)));
        }
    }
    for tablespace in old.quotas.keys().filter(|t| !new.quotas.contains_key(*t)) {
        clauses.push_str(&format!(" QUOTA 0 ON {}", name(tablespace, quote)));
    }
    let profile = setting(new, PROFILE);
    if !profile.is_empty() && profile != setting(old, PROFILE) {
        clauses.push_str(&format!(" PROFILE {}", name(profile, quote)));
    }
    if setting(new, EXPIRE) == "1" {
        clauses.push_str(" PASSWORD EXPIRE");
    }
    let locked = setting(new, LOCKED) == "1";
    if locked != (setting(old, LOCKED) == "1") {
        clauses.push_str(if locked {
            " ACCOUNT LOCK"
        } else {
            " ACCOUNT UNLOCK"
        });
    }
    clauses
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user() -> AccountDef {
        AccountDef {
            name: "HYDRO_READER_2026".into(),
            password: "Secret_1".into(),
            settings: [
                (PROFILE.to_owned(), "DEFAULT".to_owned()),
                (DEFAULT_TABLESPACE.to_owned(), "HYDRO_DATA".to_owned()),
                (TEMPORARY_TABLESPACE.to_owned(), "TEMP".to_owned()),
            ]
            .into(),
            roles: vec!["CONNECT".into(), "HYDRO_READER".into()],
            default_roles: vec!["CONNECT".into(), "HYDRO_READER".into()],
            system: [("CREATE SESSION".to_owned(), false)].into(),
            quotas: [("HYDRO_DATA".to_owned(), "10M".to_owned())].into(),
            ..Default::default()
        }
    }

    #[test]
    fn creates_users_and_roles() {
        assert_eq!(
            Oracle.create(&user(), Quote::Needed),
            [
                "CREATE USER HYDRO_READER_2026 IDENTIFIED BY \"Secret_1\" DEFAULT TABLESPACE HYDRO_DATA TEMPORARY TABLESPACE TEMP QUOTA 10M ON HYDRO_DATA PROFILE DEFAULT",
                "GRANT CONNECT TO HYDRO_READER_2026",
                "GRANT HYDRO_READER TO HYDRO_READER_2026",
                "GRANT CREATE SESSION TO HYDRO_READER_2026",
            ]
        );
        let role = AccountDef {
            name: "HYDRO_AUDIT".into(),
            role: true,
            system: [("SELECT ANY TABLE".to_owned(), true)].into(),
            ..Default::default()
        };
        assert_eq!(
            Oracle.create(&role, Quote::Needed),
            [
                "CREATE ROLE HYDRO_AUDIT NOT IDENTIFIED",
                "GRANT SELECT ANY TABLE TO HYDRO_AUDIT WITH ADMIN OPTION",
            ]
        );
    }

    #[test]
    fn alters_what_changed() {
        let old = user();
        let mut new = user();
        new.password.clear();
        new.settings.insert(LOCKED.into(), "1".into());
        new.quotas.insert("HYDRO_DATA".into(), "UNLIMITED".into());
        new.roles.retain(|r| r != "HYDRO_READER");
        new.default_roles.clear();
        new.system.insert("CREATE SESSION".into(), true);
        assert_eq!(
            Oracle.alter(&old, &new, Quote::Needed),
            [
                "ALTER USER HYDRO_READER_2026 QUOTA UNLIMITED ON HYDRO_DATA ACCOUNT LOCK",
                "REVOKE HYDRO_READER FROM HYDRO_READER_2026",
                "GRANT CREATE SESSION TO HYDRO_READER_2026 WITH ADMIN OPTION",
                "ALTER USER HYDRO_READER_2026 DEFAULT ROLE NONE",
            ]
        );
        assert!(
            Oracle
                .alter(&old, &user(), Quote::Needed)
                .iter()
                .all(|s| s.contains("IDENTIFIED BY"))
        );
    }

    #[test]
    fn object_grants_lose_their_option_by_revoke() {
        let old = vec![ObjectGrant {
            object: "STATIONS".into(),
            privileges: [(Select, true), (Insert, false)].into(),
        }];
        let new = vec![ObjectGrant {
            object: "STATIONS".into(),
            privileges: [(Select, false), (Update, false)].into(),
        }];
        assert_eq!(
            Oracle.alter_objects(
                "ANALYST",
                "HYDRO",
                Folder::Tables,
                &old,
                &new,
                Quote::Needed
            ),
            [
                "REVOKE SELECT, INSERT ON HYDRO.STATIONS FROM ANALYST",
                "GRANT SELECT, UPDATE ON HYDRO.STATIONS TO ANALYST",
            ]
        );
    }

    #[test]
    fn quotas_read_as_sizes() {
        assert_eq!(quota("-1"), "UNLIMITED");
        assert_eq!(quota("10485760"), "10M");
        assert_eq!(quota("1000"), "1000");
    }
}
