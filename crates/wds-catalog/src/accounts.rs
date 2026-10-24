//! Users and roles, as the Security forms edit them, the same for every
//! dialect. A dialect's [`Accounts`] supplies the queries and statements.

use std::collections::BTreeMap;

use crate::scripts::Reads;
use crate::table::Privilege;
use crate::{Folder, Quote, Row};

/// The privileges at one level: on the server, a database or an object.
pub type Privileges = BTreeMap<Privilege, bool>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AccountDef {
    pub name: String,
    /// Where it connects from (MySQL); empty where accounts have none.
    pub host: String,
    pub role: bool,
    /// A new password; empty leaves the password as it is.
    pub password: String,
    /// The roles granted to it, as the server tree names them.
    pub roles: Vec<String>,
    /// Privileges on the server (key "") and on each database.
    pub access: BTreeMap<String, Privileges>,
    /// [`Setting`] values by key: the one picked, "1" for a checked one.
    pub settings: BTreeMap<String, String>,
    /// System privileges granted by name, `true` with admin option.
    pub system: BTreeMap<String, bool>,
    /// Of the roles granted, those in effect at login.
    pub default_roles: Vec<String>,
    /// The quota on each tablespace, as QUOTA takes it: UNLIMITED, 10M.
    pub quotas: BTreeMap<String, String>,
}

/// A dialect's own setting of a user or role: Oracle's profile, its
/// tablespaces, a locked account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: SettingKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Check,
    /// Picked from this list of [`Accounts::lists`].
    Choice(usize),
    /// Typed; the placeholder says what an empty one means.
    Text(&'static str),
}

impl AccountDef {
    /// As the server tree names it: `user@host`, or the name alone.
    pub fn account(&self) -> String {
        if self.host.is_empty() {
            self.name.clone()
        } else {
            format!("{}@{}", self.name, self.host)
        }
    }
}

/// One object's privileges for an account.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ObjectGrant {
    pub object: String,
    pub privileges: Privileges,
}

pub trait Accounts: Sync {
    /// Whether accounts, or roles, have a host.
    fn hosts(&self, role: bool) -> bool;
    /// What can be granted on the whole server.
    fn server_privileges(&self) -> &'static [Privilege];
    /// What can be granted on a database.
    fn database_privileges(&self) -> &'static [Privilege];
    /// The kinds of objects that have privileges, and what can be granted
    /// on each.
    fn object_kinds(&self) -> &'static [Folder];
    fn object_privileges(&self, kind: Folder) -> &'static [Privilege];
    /// The roles, then the databases, then the dialect's own lists that
    /// [`Setting`]s and the others point into. No parameters.
    fn lists(&self) -> Reads;
    /// The dialect's own settings of a user, or of a role.
    fn settings(&self, _role: bool) -> &'static [Setting] {
        &[]
    }
    /// What the second of [`Self::lists`] holds, as a form's label calls it.
    fn database_label(&self) -> &'static str {
        "Database:"
    }
    /// Whether a role can have a password.
    fn role_passwords(&self) -> bool {
        false
    }
    /// Where [`Self::lists`] has the system privileges, where they are
    /// granted by name.
    fn system_privileges(&self) -> Option<usize> {
        None
    }
    /// Whether a user's granted roles may be left out of those in effect
    /// at login.
    fn default_roles(&self) -> bool {
        false
    }
    /// Where [`Self::lists`] has the tablespaces a user takes quotas on.
    fn quotas(&self) -> Option<usize> {
        None
    }
    /// What Create starts with.
    fn new_account(&self, role: bool) -> AccountDef {
        AccountDef {
            role,
            ..Default::default()
        }
    }
    /// The database whose session reads and changes object privileges:
    /// the one the forms work in, or the one picked.
    fn object_database<'a>(&self, working: &'a str, _picked: &'a str) -> &'a str {
        working
    }
    /// Where the forms work, if not in the registered database.
    fn home_database(&self) -> Option<&'static str> {
        None
    }
    /// Whether a user can have a password.
    fn user_passwords(&self) -> bool {
        true
    }
    /// What a user, or a role, is called.
    fn noun(&self, role: bool) -> &'static str {
        if role { "Role" } else { "User" }
    }
    /// What the privileges granted by name are called.
    fn system_label(&self) -> &'static str {
        "System Privileges"
    }
    /// Whether those are granted with an admin option.
    fn system_admin(&self) -> bool {
        true
    }
    /// The schema and table of a table that [`Self::object_grants`] lists
    /// in `database`.
    fn object_table(&self, database: &str, object: &str) -> (String, String) {
        (database.to_owned(), object.to_owned())
    }
    /// What [`Self::account_def`] reads. Takes the account as the tree
    /// names it.
    fn reads(&self, account: &str) -> Reads;
    fn account_def(&self, account: &str, role: bool, rows: &[Vec<Row>]) -> AccountDef;
    /// The objects of `kind` in `database` with the account's privileges.
    fn object_reads(&self, account: &str, database: &str, kind: Folder) -> Reads;
    fn object_grants(&self, rows: &[Vec<Row>]) -> Vec<ObjectGrant>;
    fn create(&self, def: &AccountDef, quote: Quote) -> Vec<String>;
    fn alter(&self, old: &AccountDef, new: &AccountDef, quote: Quote) -> Vec<String>;
    #[allow(clippy::too_many_arguments)]
    fn alter_objects(
        &self,
        account: &str,
        database: &str,
        kind: Folder,
        old: &[ObjectGrant],
        new: &[ObjectGrant],
        quote: Quote,
    ) -> Vec<String>;
    fn drop(&self, account: &str, role: bool) -> String;
}
