//! Tools › Server Script Generator: a server's databases, users, roles and
//! other objects of its own, scripted in an order that runs. The objects
//! are made kind by kind, in the order their kinds come; the grants and
//! memberships that name other objects follow them all.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::forms::{NewDatabase, setting_values};
use crate::schema_script::leading;
use crate::scripts::{Reads, ScriptOptions, Scripted, Verb};
use crate::{Dialect, Folder, Quote, Row};

/// What a user's script logs in with, for the reader to replace.
pub const PASSWORD: &str = "<password>";

/// A kind of the server's own objects.
#[derive(Debug, Clone, Copy)]
pub struct ServerKind {
    /// [`Folder::Databases`], [`Folder::Users`] for those that log in,
    /// [`Folder::Roles`], else a server folder the dialect's scripts
    /// script.
    pub folder: Folder,
    /// As the server calls them, and one of them.
    pub label: &'static str,
    pub singular: &'static str,
    /// Its objects that do not come with the server: (schema, name). No
    /// parameters; runs in the registered database.
    pub list: &'static str,
    /// How the script drops one, where not as Script Object does: so that
    /// it can be made again, files and all.
    pub drop: Option<fn(&str, Quote) -> String>,
}

/// What the generator scripts.
#[derive(Debug, Clone, Copy)]
pub struct Settings {
    pub create: bool,
    pub drop: bool,
    /// The grants and role memberships of users and roles.
    pub grants: bool,
}

/// `dialect`'s kinds, in the order their objects are made.
pub fn kinds(dialect: Dialect) -> &'static [ServerKind] {
    dialect.scripts().server_kinds()
}

/// The kind of `folder`.
pub fn kind(dialect: Dialect, folder: Folder) -> Option<&'static ServerKind> {
    kinds(dialect).iter().find(|k| k.folder == folder)
}

/// The reads of a script of `objects`, and which object each serves.
pub struct Plan {
    pub reads: Reads,
    /// Each object's CREATE reads, then its DROP reads.
    parts: Vec<(Range<usize>, Range<usize>)>,
}

pub fn plan(
    dialect: Dialect,
    objects: &[Scripted],
    settings: &Settings,
    o: &ScriptOptions,
) -> Plan {
    let mut reads = Reads::new();
    let parts = objects
        .iter()
        .map(|object| {
            let start = reads.len();
            if settings.create {
                reads.extend(create_reads(dialect, object, o));
            }
            let made = start..reads.len();
            if settings.drop {
                reads.extend(drop_reads(dialect, object, o));
            }
            let end = reads.len();
            (made.clone(), made.end..end)
        })
        .collect();
    Plan { reads, parts }
}

impl Plan {
    /// The script from the rows of [`Plan::reads`]: the DROPs in the
    /// reverse order, the objects, then their grants and memberships.
    pub fn statements(
        &self,
        dialect: Dialect,
        objects: &[Scripted],
        settings: &Settings,
        o: &ScriptOptions,
        rows: &[Vec<Row>],
    ) -> Vec<String> {
        let rank = |ix: &usize| {
            let folder = objects[*ix].folder;
            kinds(dialect)
                .iter()
                .position(|k| Some(k.folder) == folder)
                .unwrap_or(usize::MAX)
        };
        let mut order: Vec<usize> = (0..objects.len()).collect();
        order.sort_by_key(rank);
        let (mut dropped, mut made, mut later) = (Vec::new(), Vec::new(), Vec::new());
        for ix in order {
            let object = &objects[ix];
            let (create, drop) = &self.parts[ix];
            if settings.drop {
                match drop_statements(dialect, object, &rows[drop.clone()], o) {
                    Ok(statements) => dropped.push(statements),
                    Err(err) => dropped.push(vec![note(dialect, object, &err)]),
                }
            }
            if settings.create {
                match create_statements(dialect, object, &rows[create.clone()], o) {
                    Ok(statements) => {
                        let at = statements
                            .iter()
                            .position(|sql| names_others(sql))
                            .unwrap_or(statements.len());
                        let mut statements = statements;
                        let then = statements.split_off(at);
                        made.extend(statements);
                        if settings.grants {
                            later.extend(then);
                        }
                    }
                    Err(err) => made.push(note(dialect, object, &err)),
                }
            }
        }
        dropped
            .into_iter()
            .rev()
            .flatten()
            .chain(made)
            .chain(later)
            .collect()
    }
}

fn create_reads(dialect: Dialect, object: &Scripted, o: &ScriptOptions) -> Reads {
    match object.folder {
        Some(Folder::Databases) => dialect.forms().database_setting_reads(&object.name),
        Some(Folder::Users | Folder::Roles) => dialect
            .accounts()
            .map_or_else(Vec::new, |accounts| accounts.reads(&object.name)),
        _ => dialect.scripts().reads(object, Verb::Create, o),
    }
}

fn drop_reads(dialect: Dialect, object: &Scripted, o: &ScriptOptions) -> Reads {
    match object.folder {
        Some(Folder::Databases | Folder::Users | Folder::Roles) => Vec::new(),
        _ => dialect.scripts().reads(object, Verb::Drop, o),
    }
}

fn create_statements(
    dialect: Dialect,
    object: &Scripted,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    match object.folder {
        // CREATE DATABASE, then its settings as Alter Database sets them.
        Some(Folder::Databases) => {
            let forms = dialect.forms();
            let values = setting_values(forms.database_settings(), rows);
            let new = NewDatabase {
                name: object.name.clone(),
                ..NewDatabase::default()
            };
            let mut statements = vec![forms.create_database(&new, o.quote)];
            statements.extend(forms.alter_database(
                &object.name,
                &BTreeMap::new(),
                &values,
                o.quote,
            ));
            Ok(statements)
        }
        Some(folder @ (Folder::Users | Folder::Roles)) => {
            let accounts = dialect.accounts().ok_or("The server has no accounts.")?;
            let role = folder == Folder::Roles;
            let mut def = accounts.account_def(&object.name, role, rows);
            if !role {
                def.password = PASSWORD.into();
            }
            Ok(accounts.create(&def, o.quote))
        }
        _ => dialect.scripts().script(object, Verb::Create, rows, o),
    }
}

fn drop_statements(
    dialect: Dialect,
    object: &Scripted,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let own = object.folder.and_then(|folder| kind(dialect, folder)?.drop);
    if let Some(drop) = own {
        return Ok(vec![drop(&object.name, o.quote)]);
    }
    match object.folder {
        Some(Folder::Databases) => Ok(vec![dialect.forms().drop_database(&object.name, o.quote)]),
        Some(folder @ (Folder::Users | Folder::Roles)) => {
            let accounts = dialect.accounts().ok_or("The server has no accounts.")?;
            Ok(vec![accounts.drop(&object.name, folder == Folder::Roles)])
        }
        _ => dialect.scripts().script(object, Verb::Drop, rows, o),
    }
}

/// A grant, a role membership or a default role: it names objects that
/// may be made after the one it is of.
fn names_others(sql: &str) -> bool {
    let words: Vec<String> = leading(sql)
        .split_whitespace()
        .take(8)
        .map(str::to_uppercase)
        .collect();
    let has = |word: &str| words.iter().any(|w| w == word);
    match words.first().map(String::as_str) {
        Some("GRANT" | "DENY") => true,
        Some("ALTER") => match words.get(1).map(String::as_str) {
            Some("GROUP") => true,
            Some("ROLE" | "SERVER") => has("MEMBER"),
            Some("USER") => has("DEFAULT") && has("ROLE"),
            _ => false,
        },
        _ => false,
    }
}

fn note(dialect: Dialect, object: &Scripted, err: &str) -> String {
    let kind = object
        .folder
        .and_then(|folder| kind(dialect, folder))
        .map_or("Object", |k| k.singular);
    format!(
        "-- {kind} {} is left out: {}",
        object.name,
        err.lines().next().unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::names_others;

    #[test]
    fn grants_and_memberships_come_last() {
        for sql in [
            "GRANT hydro_readers TO analyst",
            "GRANT CONNECT ON DATABASE waterdata TO analyst",
            "ALTER SERVER ROLE [monitors] ADD MEMBER [analyst]",
            "ALTER ROLE [db_owner] ADD MEMBER [analyst]",
            "ALTER USER \"HYDRO\" DEFAULT ROLE ALL EXCEPT \"HYDRO_READER\"",
            "ALTER GROUP readers ADD USER analyst",
        ] {
            assert!(names_others(sql), "{sql}");
        }
        for sql in [
            "CREATE USER analyst WITH LOGIN PASSWORD '<password>'",
            "ALTER LOGIN [analyst] DISABLE",
            "ALTER USER \"HYDRO\" QUOTA UNLIMITED ON \"USERS\"",
            "ALTER DATABASE waterdata OWNER TO analyst",
        ] {
            assert!(!names_others(sql), "{sql}");
        }
    }
}
