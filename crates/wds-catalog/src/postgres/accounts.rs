//! Users and roles of PostgreSQL: one kind of thing, a role, that a user
//! logs in with. Their attributes, the roles they are members of, their
//! privileges on each database, and on the objects in it, which are read
//! and granted in that database.

use std::collections::BTreeMap;

use super::Postgres;
use super::ddl;
use super::table::{grant_changes, literal};
use crate::accounts::{AccountDef, Accounts, ObjectGrant, Privileges, Setting, SettingKind};
use crate::scripts::Reads;
use crate::table::Privilege::{self, *};
use crate::tree::text;
use crate::{Folder, Quote, Row};

const ROLES: &str = "select rolname from pg_catalog.pg_roles order by 1";
const DATABASES: &str =
    "select datname from pg_catalog.pg_database where not datistemplate order by 1";

/// One row: '1' for each flag of [`FLAGS`], in order, then the connection
/// limit, -1 for none, and when the password expires. Takes the role.
const ROLE: &str = "\
select case when rolsuper then '1' else '0' end, case when rolcreatedb then '1' else '0' end,
  case when rolcreaterole then '1' else '0' end, case when rolinherit then '1' else '0' end,
  case when rolreplication then '1' else '0' end, case when rolbypassrls then '1' else '0' end,
  rolconnlimit, rolvaliduntil::text
from pg_catalog.pg_roles where rolname = ?";

/// (role) it is a member of. Takes the role.
const MEMBER_OF: &str = "\
select g.rolname from pg_catalog.pg_auth_members m
join pg_catalog.pg_roles g on g.oid = m.roleid
join pg_catalog.pg_roles r on r.oid = m.member
where r.rolname = ? order by 1";

/// (database, privilege, '1' with grant option). Takes the role.
const DATABASE_ACCESS: &str = "\
select d.datname, a.privilege_type, case when a.is_grantable then '1' else '0' end
from pg_catalog.pg_database d
cross join lateral pg_catalog.aclexplode(d.datacl) a
where a.grantee = (select r.oid from pg_catalog.pg_roles r where r.rolname = ?)
order by 1, 2";

/// A role's privileges in an ACL, as "SELECT+,INSERT", + with grant option.
macro_rules! granted {
    ($acl:literal) => {
        concat!(
            "(select string_agg(a.privilege_type || case when a.is_grantable then '+' else '' end, ',' ",
            "order by a.privilege_type) from pg_catalog.aclexplode(",
            $acl,
            ") a where a.grantee = (select r.oid from pg_catalog.pg_roles r where r.rolname = ?))"
        )
    };
}

macro_rules! user_schema {
    ($schema:literal) => {
        concat!(
            $schema,
            " not in ('pg_catalog', 'information_schema') and ",
            $schema,
            " not like 'pg\\_toast%' and ",
            $schema,
            " not like 'pg\\_temp%'"
        )
    };
}

/// The relations of some kinds with the role's privileges on them:
/// (schema.name, privileges). Takes the role.
macro_rules! relations {
    ($kinds:literal) => {
        concat!(
            "select n.nspname || '.' || c.relname, ",
            granted!("c.relacl"),
            "\nfrom pg_catalog.pg_class c join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
            "where c.relkind in (",
            $kinds,
            ") and ",
            user_schema!("n.nspname"),
            "\norder by 1"
        )
    };
}

/// Functions or procedures as GRANT names them, with their arguments.
macro_rules! routines {
    ($kind:literal) => {
        concat!(
            "select n.nspname || '.' || p.proname || '(' || ",
            "pg_catalog.pg_get_function_identity_arguments(p.oid) || ')', ",
            granted!("p.proacl"),
            "\nfrom pg_catalog.pg_proc p join pg_catalog.pg_namespace n on n.oid = p.pronamespace\n",
            "where p.prokind = '",
            $kind,
            "' and ",
            user_schema!("n.nspname"),
            "\norder by 1"
        )
    };
}

const SCHEMAS: &str = concat!(
    "select n.nspname, ",
    granted!("n.nspacl"),
    "\nfrom pg_catalog.pg_namespace n where ",
    user_schema!("n.nspname"),
    "\norder by 1"
);

const KINDS: &[Folder] = &[
    Folder::Schemas,
    Folder::Tables,
    Folder::Views,
    Folder::Sequences,
    Folder::Functions,
    Folder::Procedures,
];

const DATABASE: &[Privilege] = &[Connect, Create, Temporary];
const SCHEMA: &[Privilege] = &[Usage, Create];
const SEQUENCE: &[Privilege] = &[Usage, Select, Update];
const ROUTINE: &[Privilege] = &[Execute];

/// The flags, as [`ROLE`] reads them: (key, label, keyword, its negation).
const FLAGS: [(&str, &str, &str, &str); 6] = [
    ("superuser", "Superuser", "SUPERUSER", "NOSUPERUSER"),
    ("createdb", "Create Databases", "CREATEDB", "NOCREATEDB"),
    ("createrole", "Create Roles", "CREATEROLE", "NOCREATEROLE"),
    (
        INHERIT,
        "Inherit the Privileges of Its Roles",
        "INHERIT",
        "NOINHERIT",
    ),
    ("replication", "Replication", "REPLICATION", "NOREPLICATION"),
    (
        "bypassrls",
        "Bypass Row Level Security",
        "BYPASSRLS",
        "NOBYPASSRLS",
    ),
];

const INHERIT: &str = "inherit";
const CONNECTION_LIMIT: &str = "connection_limit";
const VALID_UNTIL: &str = "valid_until";

macro_rules! flag {
    ($ix:literal) => {
        Setting {
            key: FLAGS[$ix].0,
            label: FLAGS[$ix].1,
            kind: SettingKind::Check,
        }
    };
}

const ROLE_SETTINGS: &[Setting] = &[flag!(0), flag!(1), flag!(2), flag!(3), flag!(4), flag!(5)];

const USER_SETTINGS: &[Setting] = &[
    Setting {
        key: CONNECTION_LIMIT,
        label: "Connection Limit:",
        kind: SettingKind::Text("No limit"),
    },
    Setting {
        key: VALID_UNTIL,
        label: "Password Valid Until:",
        kind: SettingKind::Text("Always"),
    },
    flag!(0),
    flag!(1),
    flag!(2),
    flag!(3),
    flag!(4),
    flag!(5),
];

fn setting<'d>(def: &'d AccountDef, key: &str) -> &'d str {
    def.settings.get(key).map_or("", |v| v.trim())
}

/// The attributes of `new` that differ from `old`'s; all set ones for a
/// new role (`old` empty).
fn attributes(old: Option<&AccountDef>, new: &AccountDef) -> Vec<String> {
    let mut out = Vec::new();
    for (key, _, on, off) in FLAGS {
        let now = setting(new, key) == "1";
        match old {
            Some(old) if (setting(old, key) == "1") == now => {}
            // A new role inherits unless told not to.
            None if now != (key == INHERIT) => out.push(if now { on } else { off }.to_owned()),
            None => {}
            Some(_) => out.push(if now { on } else { off }.to_owned()),
        }
    }
    let changed = |key| old.is_none_or(|old| setting(old, key) != setting(new, key));
    let limit = setting(new, CONNECTION_LIMIT);
    if changed(CONNECTION_LIMIT) && (old.is_some() || !limit.is_empty()) {
        let limit = if limit.is_empty() { "-1" } else { limit };
        out.push(format!("CONNECTION LIMIT {limit}"));
    }
    if !new.password.is_empty() {
        out.push(format!("PASSWORD {}", literal(&new.password)));
    }
    let until = setting(new, VALID_UNTIL);
    if changed(VALID_UNTIL) && (old.is_some() || !until.is_empty()) {
        let until = if until.is_empty() { "infinity" } else { until };
        out.push(format!("VALID UNTIL {}", literal(until)));
    }
    out
}

/// What a database's privileges are granted on.
fn on_database(database: &str, quote: Quote) -> String {
    format!("DATABASE {}", ddl::name(database, quote))
}

/// What GRANT names an object of `kind` that [`Accounts::object_grants`]
/// listed: "schema.name", a routine with its arguments.
fn on_object(kind: Folder, object: &str, quote: Quote) -> String {
    let qualified = |object: &str| match object.split_once('.') {
        Some((schema, name)) => format!(
            "{}.{}",
            ddl::name(schema, quote),
            match name.split_once('(') {
                Some((name, arguments)) => format!("{}({arguments}", ddl::name(name, quote)),
                None => ddl::name(name, quote),
            }
        ),
        None => ddl::name(object, quote),
    };
    let keyword = match kind {
        Folder::Schemas => return format!("SCHEMA {}", ddl::name(object, quote)),
        Folder::Sequences => "SEQUENCE",
        Folder::Functions => "FUNCTION",
        Folder::Procedures => "PROCEDURE",
        _ => "TABLE",
    };
    format!("{keyword} {}", qualified(object))
}

impl Accounts for Postgres {
    fn hosts(&self, _role: bool) -> bool {
        false
    }

    fn server_privileges(&self) -> &'static [Privilege] {
        &[]
    }

    fn database_privileges(&self) -> &'static [Privilege] {
        DATABASE
    }

    fn object_kinds(&self) -> &'static [Folder] {
        KINDS
    }

    fn object_privileges(&self, kind: Folder) -> &'static [Privilege] {
        match kind {
            Folder::Schemas => SCHEMA,
            Folder::Tables => &Privilege::ALL,
            Folder::Views => &Privilege::VIEW,
            Folder::Sequences => SEQUENCE,
            _ => ROUTINE,
        }
    }

    fn lists(&self) -> Reads {
        vec![(ROLES, Vec::new()), (DATABASES, Vec::new())]
    }

    fn settings(&self, role: bool) -> &'static [Setting] {
        if role { ROLE_SETTINGS } else { USER_SETTINGS }
    }

    fn new_account(&self, role: bool) -> AccountDef {
        AccountDef {
            role,
            settings: [(INHERIT.to_owned(), "1".to_owned())].into(),
            ..Default::default()
        }
    }

    fn object_database<'a>(&self, _working: &'a str, picked: &'a str) -> &'a str {
        picked
    }

    fn object_table(&self, _database: &str, object: &str) -> (String, String) {
        let (schema, table) = object.split_once('.').unwrap_or(("", object));
        (schema.to_owned(), table.to_owned())
    }

    fn reads(&self, account: &str) -> Reads {
        let params = vec![account.to_owned()];
        [ROLE, MEMBER_OF, DATABASE_ACCESS]
            .map(|sql| (sql, params.clone()))
            .into()
    }

    fn account_def(&self, account: &str, role: bool, rows: &[Vec<Row>]) -> AccountDef {
        let mut settings = BTreeMap::new();
        if let Some(row) = rows[0].first() {
            for (ix, (key, ..)) in FLAGS.iter().enumerate() {
                if text(row, ix) == "1" {
                    settings.insert((*key).to_owned(), "1".to_owned());
                }
            }
            match text(row, 6).as_str() {
                "" | "-1" => {}
                limit => {
                    settings.insert(CONNECTION_LIMIT.to_owned(), limit.to_owned());
                }
            }
            match text(row, 7).as_str() {
                "" | "infinity" => {}
                until => {
                    settings.insert(VALID_UNTIL.to_owned(), until.to_owned());
                }
            }
        }
        let mut access: BTreeMap<String, Privileges> = BTreeMap::new();
        for row in &rows[2] {
            if let Some(privilege) = Privilege::parse(&text(row, 1)) {
                *access
                    .entry(text(row, 0))
                    .or_default()
                    .entry(privilege)
                    .or_default() |= text(row, 2) == "1";
            }
        }
        AccountDef {
            name: account.to_owned(),
            role,
            roles: rows[1].iter().map(|row| text(row, 0)).collect(),
            access,
            settings,
            ..Default::default()
        }
    }

    fn object_reads(&self, account: &str, _database: &str, kind: Folder) -> Reads {
        let sql = match kind {
            Folder::Schemas => SCHEMAS,
            Folder::Views => relations!("'v', 'm'"),
            Folder::Sequences => relations!("'S'"),
            Folder::Functions => routines!("f"),
            Folder::Procedures => routines!("p"),
            _ => relations!("'r', 'p', 'f'"),
        };
        vec![(sql, vec![account.to_owned()])]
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
        let account = ddl::name(&def.name, quote);
        let kind = if def.role { "ROLE" } else { "USER" };
        let attributes = attributes(None, def);
        let mut statements = vec![if attributes.is_empty() {
            format!("CREATE {kind} {account}")
        } else {
            format!("CREATE {kind} {account} WITH {}", attributes.join(" "))
        }];
        let created = AccountDef {
            name: def.name.clone(),
            role: def.role,
            settings: def.settings.clone(),
            ..Default::default()
        };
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
        let account = ddl::name(&new.name, quote);
        let mut statements = Vec::new();
        let attributes = attributes(Some(old), new);
        if !attributes.is_empty() {
            statements.push(format!(
                "ALTER ROLE {account} WITH {}",
                attributes.join(" ")
            ));
        }
        let names = |roles: Vec<&String>| {
            roles
                .into_iter()
                .map(|r| ddl::name(r, quote))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let granted: Vec<&String> = new
            .roles
            .iter()
            .filter(|r| !old.roles.contains(r))
            .collect();
        if !granted.is_empty() {
            statements.push(format!("GRANT {} TO {account}", names(granted)));
        }
        let revoked: Vec<&String> = old
            .roles
            .iter()
            .filter(|r| !new.roles.contains(r))
            .collect();
        if !revoked.is_empty() {
            statements.push(format!("REVOKE {} FROM {account}", names(revoked)));
        }
        let none = Privileges::new();
        let databases = new
            .access
            .keys()
            .chain(old.access.keys().filter(|d| !new.access.contains_key(*d)));
        for database in databases {
            statements.extend(grant_changes(
                &on_database(database, quote),
                &account,
                old.access.get(database).unwrap_or(&none),
                new.access.get(database).unwrap_or(&none),
            ));
        }
        statements
    }

    fn alter_objects(
        &self,
        account: &str,
        _database: &str,
        kind: Folder,
        old: &[ObjectGrant],
        new: &[ObjectGrant],
        quote: Quote,
    ) -> Vec<String> {
        let to = ddl::name(account, quote);
        let none = Privileges::new();
        let find = |grants: &'_ [ObjectGrant], object: &str| -> Option<Privileges> {
            grants
                .iter()
                .find(|g| g.object == object)
                .map(|g| g.privileges.clone())
        };
        let mut statements = Vec::new();
        let objects = new.iter().map(|g| g.object.as_str()).chain(
            old.iter()
                .map(|g| g.object.as_str())
                .filter(|o| find(new, o).is_none()),
        );
        for object in objects {
            let before = find(old, object).unwrap_or_default();
            let after = find(new, object).unwrap_or_default();
            if before != after {
                statements.extend(grant_changes(
                    &on_object(kind, object, quote),
                    &to,
                    if before.is_empty() { &none } else { &before },
                    &after,
                ));
            }
        }
        statements
    }

    fn drop(&self, account: &str, _role: bool) -> String {
        format!("DROP ROLE {}", ddl::name(account, Quote::Needed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_alters_a_user() {
        let accounts = &Postgres;
        let mut def = accounts.new_account(false);
        def.name = "Gauge Reader".into();
        def.password = "it's".into();
        def.settings.insert("createdb".into(), "1".into());
        def.settings.insert(CONNECTION_LIMIT.into(), "5".into());
        def.roles = vec!["hydro_readers".into()];
        def.access
            .insert("waterdata".into(), [(Connect, false)].into());
        assert_eq!(
            accounts.create(&def, Quote::Needed),
            [
                "CREATE USER \"Gauge Reader\" WITH CREATEDB CONNECTION LIMIT 5 PASSWORD 'it''s'",
                "GRANT hydro_readers TO \"Gauge Reader\"",
                "GRANT CONNECT ON DATABASE waterdata TO \"Gauge Reader\"",
            ]
        );
        let mut changed = def.clone();
        changed.password.clear();
        changed.settings.remove(INHERIT);
        changed.settings.remove(CONNECTION_LIMIT);
        changed.roles.clear();
        changed.access.insert(
            "waterdata".into(),
            [(Connect, false), (Temporary, true)].into(),
        );
        assert_eq!(
            accounts.alter(&def, &changed, Quote::Needed),
            [
                "ALTER ROLE \"Gauge Reader\" WITH NOINHERIT CONNECTION LIMIT -1",
                "REVOKE hydro_readers FROM \"Gauge Reader\"",
                "GRANT TEMPORARY ON DATABASE waterdata TO \"Gauge Reader\" WITH GRANT OPTION",
            ]
        );
    }

    #[test]
    fn grants_on_objects() {
        let grant = |object: &str, privileges: Privileges| ObjectGrant {
            object: object.into(),
            privileges,
        };
        assert_eq!(
            Postgres.alter_objects(
                "analyst",
                "waterdata",
                Folder::Functions,
                &[],
                &[grant(
                    "hydro.level_status(p_level numeric)",
                    [(Execute, false)].into()
                )],
                Quote::Needed,
            ),
            ["GRANT EXECUTE ON FUNCTION hydro.level_status(p_level numeric) TO analyst"]
        );
        assert_eq!(
            Postgres.alter_objects(
                "analyst",
                "waterdata",
                Folder::Schemas,
                &[grant("hydro", [(Usage, false)].into())],
                &[],
                Quote::Needed,
            ),
            ["REVOKE USAGE ON SCHEMA hydro FROM analyst"]
        );
    }
}
