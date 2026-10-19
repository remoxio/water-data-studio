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
    /// The roles, then the databases. No parameters.
    fn lists(&self) -> Reads;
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
