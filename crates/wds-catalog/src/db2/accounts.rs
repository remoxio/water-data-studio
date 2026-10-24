//! Users and roles of Db2. Users are the operating system's or a
//! directory's: Db2 keeps only what they are granted, so a user is made by
//! granting it database authorities and dropped by revoking them. Roles
//! are Db2's own. Both get database authorities by name, roles, and object
//! privileges by schema.

use super::{Db2, ddl};
use crate::accounts::{AccountDef, Accounts, ObjectGrant, Privileges};
use crate::scripts::Reads;
use crate::table::Privilege::{self, *};
use crate::tree::text;
use crate::{Folder, Quote, Row};

const ROLES: &str = "select rtrim(rolename) from syscat.roles order by 1";

const SCHEMAS: &str = "select rtrim(schemaname) from syscat.schemata order by 1";

/// The database authorities as GRANT names them, and SYSCAT.DBAUTH's
/// columns of them.
const AUTHORITIES: [(&str, &str); 16] = [
    ("ACCESSCTRL", "accessctrlauth"),
    ("BINDADD", "bindaddauth"),
    ("CONNECT", "connectauth"),
    ("CREATETAB", "createtabauth"),
    ("CREATE_EXTERNAL_ROUTINE", "externalroutineauth"),
    ("CREATE_NOT_FENCED_ROUTINE", "nofenceauth"),
    ("CREATE_SECURE_OBJECT", "createsecureauth"),
    ("DATAACCESS", "dataaccessauth"),
    ("DBADM", "dbadmauth"),
    ("EXPLAIN", "explainauth"),
    ("IMPLICIT_SCHEMA", "implschemaauth"),
    ("LOAD", "loadauth"),
    ("QUIESCE_CONNECT", "quiesceconnectauth"),
    ("SECADM", "securityadmauth"),
    ("SQLADM", "sqladmauth"),
    ("WLMADM", "wlmadmauth"),
];

const AUTHORITY_LIST: &str = "\
values 'ACCESSCTRL', 'BINDADD', 'CONNECT', 'CREATETAB', 'CREATE_EXTERNAL_ROUTINE',
  'CREATE_NOT_FENCED_ROUTINE', 'CREATE_SECURE_OBJECT', 'DATAACCESS', 'DBADM', 'EXPLAIN',
  'IMPLICIT_SCHEMA', 'LOAD', 'QUIESCE_CONNECT', 'SECADM', 'SQLADM', 'WLMADM'";

/// Where [`Db2::lists`] has them.
const AUTHORITY_LIST_AT: usize = 2;

/// (role, 'U' or 'R' for whom it is granted to). Takes the account.
const GRANTED_ROLES: &str = "\
select rtrim(rolename), granteetype from syscat.roleauth where grantee = ? order by 1";

/// (authority, 'U' or 'R' for whom it is granted to). Takes the account.
const GRANTED_AUTHORITIES: &str = "\
select p.name, a.granteetype
from syscat.dbauth a,
  table(values ('ACCESSCTRL', a.accessctrlauth), ('BINDADD', a.bindaddauth),
    ('CONNECT', a.connectauth), ('CREATETAB', a.createtabauth),
    ('CREATE_EXTERNAL_ROUTINE', a.externalroutineauth),
    ('CREATE_NOT_FENCED_ROUTINE', a.nofenceauth),
    ('CREATE_SECURE_OBJECT', a.createsecureauth), ('DATAACCESS', a.dataaccessauth),
    ('DBADM', a.dbadmauth), ('EXPLAIN', a.explainauth), ('IMPLICIT_SCHEMA', a.implschemaauth),
    ('LOAD', a.loadauth), ('QUIESCE_CONNECT', a.quiesceconnectauth),
    ('SECADM', a.securityadmauth), ('SQLADM', a.sqladmauth), ('WLMADM', a.wlmadmauth))
    as p(name, flag)
where a.grantee = ? and p.flag = 'Y'
order by 1";

/// A privilege column as "SELECT," or, with grant option, "SELECT+,".
macro_rules! granted {
    ($column:literal, $name:literal) => {
        concat!(
            "case ",
            $column,
            " when 'Y' then '",
            $name,
            ",' when 'G' then '",
            $name,
            "+,' else '' end"
        )
    };
}

/// A schema's tables or views with an account's privileges on them:
/// (name, "SELECT+,INSERT,"). Takes the account, the schema.
macro_rules! table_grants {
    ($types:literal) => {
        concat!(
            "with p(g, s) as (values (cast(? as varchar(128)), cast(? as varchar(128))))
select t.tabname, coalesce(",
            granted!("a.controlauth", "CONTROL"),
            " || ",
            granted!("a.selectauth", "SELECT"),
            " || ",
            granted!("a.insertauth", "INSERT"),
            " || ",
            granted!("a.updateauth", "UPDATE"),
            " || ",
            granted!("a.deleteauth", "DELETE"),
            " || ",
            granted!("a.alterauth", "ALTER"),
            " || ",
            granted!("a.indexauth", "INDEX"),
            " || ",
            granted!("a.refauth", "REFERENCES"),
            ", '')
from syscat.tables t
join p on t.tabschema = p.s
left join syscat.tabauth a on a.tabschema = t.tabschema and a.tabname = t.tabname
  and a.grantee = p.g
where t.type in ",
            $types,
            "
order by 1"
        )
    };
}

/// A schema's sequences with an account's privileges on them.
const SEQUENCE_GRANTS: &str = concat!(
    "with p(g, s) as (values (cast(? as varchar(128)), cast(? as varchar(128))))
select q.seqname, coalesce(",
    granted!("a.usageauth", "USAGE"),
    " || ",
    granted!("a.alterauth", "ALTER"),
    ", '')
from syscat.sequences q
join p on q.seqschema = p.s
left join syscat.sequenceauth a on a.seqschema = q.seqschema and a.seqname = q.seqname
  and a.grantee = p.g
where q.seqtype = 'S'
order by 1"
);

/// A schema's procedures or functions, as the tree names them, with an
/// account's privileges on them.
macro_rules! routine_grants {
    ($type:literal) => {
        concat!(
            "with p(g, s) as (values (cast(? as varchar(128)), cast(? as varchar(128))))
select ",
            signature!(),
            ", coalesce(",
            granted!("a.executeauth", "EXECUTE"),
            ", '')
from syscat.routines r
join p on r.routineschema = p.s
left join syscat.routineauth a on a.schema = r.routineschema
  and a.specificname = r.specificname and a.grantee = p.g
where r.routinetype = '",
            $type,
            "' and r.routinemodulename is null and r.origin <> 'S'
order by 1"
        )
    };
}

const KINDS: &[Folder] = &[
    Folder::Tables,
    Folder::Views,
    Folder::Sequences,
    Folder::Procedures,
    Folder::Functions,
];

const TABLE: &[Privilege] = &[
    Select, Insert, Update, Delete, Alter, Index, References, Control,
];
const VIEW: &[Privilege] = &[Select, Insert, Update, Delete, Control];
const SEQUENCE: &[Privilege] = &[Usage, Alter];
const ROUTINE: &[Privilege] = &[Execute];

/// What REVOKE ends with on `object` (`FUNCTION HYDRO.F(INTEGER)`):
/// Db2 revokes EXECUTE only with RESTRICT.
pub(super) fn restrict(object: &str) -> &'static str {
    match object.starts_with("FUNCTION ") || object.starts_with("PROCEDURE ") {
        true => " RESTRICT",
        false => "",
    }
}

/// `USER HYDRO_APP` or `ROLE HYDRO_READERS`.
fn grantee(def: &AccountDef, quote: Quote) -> String {
    let kind = if def.role { "ROLE" } else { "USER" };
    format!("{kind} {}", ddl::name(&def.name, quote))
}

/// GRANTs and REVOKEs of database authorities. DBADM comes without the
/// data access and access control it would bring, which are granted on
/// their own.
fn authority_changes(old: &AccountDef, new: &AccountDef, quote: Quote) -> Vec<String> {
    let who = grantee(new, quote);
    let revoked: Vec<&str> = old
        .system
        .keys()
        .filter(|a| !new.system.contains_key(*a))
        .map(String::as_str)
        .collect();
    let granted: Vec<&str> = new
        .system
        .keys()
        .filter(|a| !old.system.contains_key(*a))
        .map(String::as_str)
        .collect();
    let mut statements = Vec::new();
    if !revoked.is_empty() {
        statements.push(format!(
            "REVOKE {} ON DATABASE FROM {who}",
            revoked.join(", ")
        ));
    }
    let (dbadm, others): (Vec<&str>, Vec<&str>) = granted.iter().partition(|a| **a == "DBADM");
    if !dbadm.is_empty() {
        statements.push(format!(
            "GRANT DBADM WITHOUT DATAACCESS WITHOUT ACCESSCTRL ON DATABASE TO {who}"
        ));
    }
    if !others.is_empty() {
        statements.push(format!("GRANT {} ON DATABASE TO {who}", others.join(", ")));
    }
    statements
}

impl Accounts for Db2 {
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
        [ROLES, SCHEMAS, AUTHORITY_LIST]
            .map(|sql| (sql, Vec::new()))
            .into()
    }

    fn database_label(&self) -> &'static str {
        "Schema:"
    }

    fn system_privileges(&self) -> Option<usize> {
        Some(AUTHORITY_LIST_AT)
    }

    fn system_label(&self) -> &'static str {
        "Database Authorities"
    }

    fn system_admin(&self) -> bool {
        false
    }

    fn user_passwords(&self) -> bool {
        false
    }

    /// A user is there once it may connect.
    fn new_account(&self, role: bool) -> AccountDef {
        AccountDef {
            role,
            system: match role {
                true => Default::default(),
                false => [("CONNECT".to_owned(), false)].into(),
            },
            ..Default::default()
        }
    }

    fn reads(&self, account: &str) -> Reads {
        let params = vec![account.to_owned()];
        [GRANTED_ROLES, GRANTED_AUTHORITIES]
            .map(|sql| (sql, params.clone()))
            .into()
    }

    /// What is granted to it as a user, or as a role.
    fn account_def(&self, account: &str, role: bool, rows: &[Vec<Row>]) -> AccountDef {
        let kind = if role { "R" } else { "U" };
        let mine = |ix: usize| {
            rows.get(ix)
                .into_iter()
                .flatten()
                .filter(move |row| text(row, 1) == kind)
                .map(|row| text(row, 0))
        };
        AccountDef {
            name: account.to_owned(),
            role,
            roles: mine(0).collect(),
            system: mine(1).map(|authority| (authority, false)).collect(),
            ..Default::default()
        }
    }

    fn object_reads(&self, account: &str, schema: &str, kind: Folder) -> Reads {
        let sql = match kind {
            Folder::Views => table_grants!("('V', 'W')"),
            Folder::Sequences => SEQUENCE_GRANTS,
            Folder::Procedures => routine_grants!("P"),
            Folder::Functions => routine_grants!("F"),
            _ => table_grants!("('T', 'U', 'G', 'S')"),
        };
        vec![(sql, vec![account.to_owned(), schema.to_owned()])]
    }

    fn object_grants(&self, rows: &[Vec<Row>]) -> Vec<ObjectGrant> {
        rows.first()
            .into_iter()
            .flatten()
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
        let mut statements = Vec::new();
        if def.role {
            statements.push(format!("CREATE ROLE {}", ddl::name(&def.name, quote)));
        }
        let none = AccountDef {
            name: def.name.clone(),
            role: def.role,
            ..Default::default()
        };
        statements.extend(self.alter(&none, def, quote));
        statements
    }

    fn alter(&self, old: &AccountDef, new: &AccountDef, quote: Quote) -> Vec<String> {
        let who = grantee(new, quote);
        let mut statements = Vec::new();
        for role in old.roles.iter().filter(|r| !new.roles.contains(r)) {
            statements.push(format!("REVOKE ROLE {} FROM {who}", ddl::name(role, quote)));
        }
        for role in new.roles.iter().filter(|r| !old.roles.contains(r)) {
            statements.push(format!("GRANT ROLE {} TO {who}", ddl::name(role, quote)));
        }
        statements.extend(authority_changes(old, new, quote));
        statements
    }

    fn alter_objects(
        &self,
        account: &str,
        schema: &str,
        kind: Folder,
        old: &[ObjectGrant],
        new: &[ObjectGrant],
        quote: Quote,
    ) -> Vec<String> {
        let who = ddl::name(account, quote);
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
            let on = match kind {
                Folder::Sequences => format!("SEQUENCE {}", ddl::qualified(schema, object, quote)),
                Folder::Procedures => {
                    format!(
                        "PROCEDURE {}",
                        super::forms::routine_name(schema, object, quote)
                    )
                }
                Folder::Functions => {
                    format!(
                        "FUNCTION {}",
                        super::forms::routine_name(schema, object, quote)
                    )
                }
                _ => format!("TABLE {}", ddl::qualified(schema, object, quote)),
            };
            let (before, after) = (find(old, object), find(new, object));
            // A grant option is taken away with the privilege, so those
            // that lose it are revoked and granted again.
            let revoked: Vec<&str> = before
                .iter()
                .filter(|(p, option)| after.get(*p).is_none_or(|kept| **option && !kept))
                .map(|(p, _)| p.keyword())
                .collect();
            if !revoked.is_empty() {
                statements.push(format!(
                    "REVOKE {} ON {on} FROM {who}{}",
                    revoked.join(", "),
                    restrict(&on)
                ));
            }
            for option in [false, true] {
                let granted: Vec<&str> = after
                    .iter()
                    .filter(|(p, o)| {
                        **o == option
                            && (revoked.contains(&p.keyword())
                                || before.get(*p).is_none_or(|was| !was && **o))
                    })
                    .map(|(p, _)| p.keyword())
                    .collect();
                if !granted.is_empty() {
                    let with = if option { " WITH GRANT OPTION" } else { "" };
                    statements.push(format!(
                        "GRANT {} ON {on} TO {who}{with}",
                        granted.join(", ")
                    ));
                }
            }
        }
        statements
    }

    /// A role is dropped; a user has its authorities, roles and table
    /// privileges revoked, which Db2 looks up as it runs.
    fn drop(&self, account: &str, role: bool) -> String {
        if role {
            return format!("DROP ROLE {}", ddl::name(account, Quote::Needed));
        }
        // Written inside the literals EXECUTE IMMEDIATE runs.
        let user = ddl::name(account, Quote::Needed).replace('\'', "''");
        let id = ddl::literal(account);
        let held: Vec<String> = AUTHORITIES
            .iter()
            .map(|(name, column)| format!("('{name}', {column})"))
            .collect();
        format!(
            "BEGIN
  FOR a AS SELECT p.name FROM SYSCAT.DBAUTH d,
      TABLE(VALUES {}) AS p(name, flag)
    WHERE d.grantee = {id} AND d.granteetype = 'U' AND p.flag = 'Y' DO
    EXECUTE IMMEDIATE 'REVOKE ' || a.name || ' ON DATABASE FROM USER {user}';
  END FOR;
  FOR r AS SELECT rolename FROM SYSCAT.ROLEAUTH WHERE grantee = {id} AND granteetype = 'U' DO
    EXECUTE IMMEDIATE 'REVOKE ROLE \"' || rolename || '\" FROM USER {user}';
  END FOR;
  FOR t AS SELECT tabschema, tabname, controlauth FROM SYSCAT.TABAUTH
    WHERE grantee = {id} AND granteetype = 'U' DO
    IF t.controlauth = 'Y' THEN
      EXECUTE IMMEDIATE 'REVOKE CONTROL ON \"' || RTRIM(t.tabschema) || '\".\"' || t.tabname
        || '\" FROM USER {user}';
    END IF;
    EXECUTE IMMEDIATE 'REVOKE ALL ON \"' || RTRIM(t.tabschema) || '\".\"' || t.tabname
      || '\" FROM USER {user}';
  END FOR;
END",
            held.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_granted_and_revoked_authorities() {
        let old = AccountDef {
            name: "HYDRO_APP".into(),
            system: [("CONNECT".to_owned(), false), ("LOAD".to_owned(), false)].into(),
            ..Default::default()
        };
        let new = AccountDef {
            system: [("CONNECT".to_owned(), false), ("DBADM".to_owned(), false)].into(),
            roles: vec!["HYDRO_READERS".into()],
            ..old.clone()
        };
        assert_eq!(
            Db2.alter(&old, &new, Quote::Needed),
            [
                "GRANT ROLE HYDRO_READERS TO USER HYDRO_APP",
                "REVOKE LOAD ON DATABASE FROM USER HYDRO_APP",
                "GRANT DBADM WITHOUT DATAACCESS WITHOUT ACCESSCTRL ON DATABASE TO USER HYDRO_APP",
            ]
        );
    }
}
