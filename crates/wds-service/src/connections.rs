//! The registered servers' connections: a session per server, login and
//! database, the logins given, and the reads and checked runs the tree and
//! the tools make. A server is known by its ID; its name is only shown.

use std::collections::HashMap;

use futures::channel::oneshot;
use wds_catalog::tree::Lister;
use wds_catalog::{Child, Dialect, Expand, Node, Row};
use wds_jdbc::{Connection, ResultTable, ServerInfo, StatementResult};
use wds_servers::registry::ServerRegistry;
use wds_servers::ssh::{self, HostKey};
use wds_servers::{Registration, ServerId};

use crate::error_text;
use crate::script::{self, Ran, Script};
use crate::session::{self, Session};

pub const THREAD_STOPPED: &str = "The connection thread stopped unexpectedly.";

#[derive(Clone)]
pub struct Credentials {
    pub login: String,
    pub password: String,
}

/// A login other than the server's own, for one tool's queries; it has
/// connections of its own.
#[derive(Clone, PartialEq)]
pub struct LoginAs {
    pub login: String,
    pub password: String,
    /// What an Oracle session connects as; empty for a normal one.
    pub role: String,
}

/// Whose connection to which database: `None` for the server's own login.
#[derive(Clone, PartialEq, Eq, Hash)]
struct SessionKey {
    server: ServerId,
    login: Option<(String, String)>,
    database: String,
}

impl SessionKey {
    fn new(server: &ServerId, login: Option<&LoginAs>, database: &str) -> Self {
        Self {
            server: server.clone(),
            login: login.map(|login| (login.login.clone(), login.role.clone())),
            database: database.to_owned(),
        }
    }
}

pub struct LoadError {
    pub message: String,
    /// The server refused the login, so asking again may help.
    pub login_rejected: bool,
    /// The SSH server's key is not known: trusting it may help.
    pub unknown_key: Option<Box<HostKey>>,
}

impl From<String> for LoadError {
    fn from(message: String) -> Self {
        Self {
            message,
            login_rejected: false,
            unknown_key: None,
        }
    }
}

#[derive(Default)]
pub struct Connections {
    known: HashMap<ServerId, Registration>,
    sessions: HashMap<SessionKey, Session>,
    credentials: HashMap<ServerId, Credentials>,
}

impl Connections {
    pub fn new(servers: &[Registration]) -> Self {
        Self {
            known: servers
                .iter()
                .map(|reg| (reg.id.clone(), reg.clone()))
                .collect(),
            ..Self::default()
        }
    }

    /// Takes the registry's servers as they are now. Those whose connection
    /// settings changed, or that are gone, start over: their sessions and
    /// logins are dropped, and they are returned.
    pub fn sync(&mut self, servers: &[Registration]) -> Vec<ServerId> {
        let mut reset = Vec::new();
        for reg in servers {
            let unchanged = self
                .known
                .get(&reg.id)
                .is_some_and(|known| same_connection(known, reg));
            if !unchanged {
                reset.push(reg.id.clone());
            }
        }
        reset.extend(
            self.known
                .keys()
                .filter(|id| !servers.iter().any(|reg| reg.id == **id))
                .cloned(),
        );
        for server in &reset {
            self.close_sessions(server);
            self.credentials.remove(server);
        }
        self.known = servers
            .iter()
            .map(|reg| (reg.id.clone(), reg.clone()))
            .collect();
        reset
    }

    pub fn registration(&self, server: &ServerId) -> Option<&Registration> {
        self.known.get(server)
    }

    pub fn name(&self, server: &ServerId) -> Option<&str> {
        Some(&self.known.get(server)?.name)
    }

    pub fn server_type(&self, server: &ServerId) -> Option<&str> {
        Some(&self.known.get(server)?.server_type)
    }

    /// The database `server` is registered with; may be empty.
    pub fn registered_database(&self, server: &ServerId) -> Option<String> {
        Some(self.known.get(server)?.database.clone())
    }

    pub fn login_name(&self, server: &ServerId) -> Option<String> {
        match self.credentials.get(server) {
            Some(credentials) => Some(credentials.login.clone()),
            None => Some(self.known.get(server)?.login.clone()),
        }
    }

    /// A Query Analyzer's title on `server`, and the login it runs as.
    pub fn query_title(&self, server: &ServerId) -> Option<(String, String)> {
        let login = self.login_name(server)?;
        Some((self.known.get(server)?.tab_title(&login), login))
    }

    /// Every registered server: its ID, name, and group, type and host, by
    /// group.
    pub fn server_list(&self) -> Vec<(ServerId, String, String)> {
        let mut regs: Vec<&Registration> = self.known.values().collect();
        regs.sort_by(|a, b| (&a.group, &a.name).cmp(&(&b.group, &b.name)));
        regs.into_iter()
            .map(|reg| {
                let at = match (reg.host.trim(), reg.port) {
                    ("", _) => reg.database.clone(),
                    (host, Some(port)) => format!("{host}:{port}"),
                    (host, None) => host.to_owned(),
                };
                let mut parts = vec![reg.server_type.clone(), at];
                if !reg.group.is_empty() {
                    parts.insert(0, reg.group.replace('/', " › "));
                }
                parts.retain(|part| !part.is_empty());
                (reg.id.clone(), reg.name.clone(), parts.join(" · "))
            })
            .collect()
    }

    /// The registration with another login than the panel's.
    pub fn registration_as(
        &self,
        server: &ServerId,
        database: &str,
        login: &str,
        password: &str,
    ) -> Option<Registration> {
        let reg = self.known.get(server)?.clone();
        let reg = Registration {
            login: login.to_owned(),
            password: password.to_owned(),
            ..reg
        };
        Some(reg.in_database(database))
    }

    /// The registration with the login known for `server`, connecting to
    /// `database`; `None` until a login is known.
    pub fn registration_for(&mut self, server: &ServerId, database: &str) -> Option<Registration> {
        self.registration_with(server, database, None)
    }

    /// The registration of `server` in `database`, logged in as `login`, else
    /// as the server's own login.
    pub fn registration_with(
        &mut self,
        server: &ServerId,
        database: &str,
        login: Option<&LoginAs>,
    ) -> Option<Registration> {
        let reg = self.known.get(server)?.clone();
        let reg = match login {
            Some(login) => Registration {
                login: login.login.clone(),
                password: login.password.clone(),
                role: login.role.clone(),
                ..reg
            },
            None => {
                let credentials = self.credentials_for(server)?;
                Registration {
                    login: credentials.login,
                    password: credentials.password,
                    ..reg
                }
            }
        };
        Some(reg.in_database(database))
    }

    /// The login of `server`: as given, remembered, or none needed.
    pub fn credentials_for(&mut self, server: &ServerId) -> Option<Credentials> {
        if let Some(credentials) = self.credentials.get(server) {
            return Some(credentials.clone());
        }
        let reg = self.known.get(server)?;
        if wds_servers::by_name(&reg.server_type).is_some_and(|ty| !ty.auth(&reg.auth).login) {
            return Some(Credentials {
                login: String::new(),
                password: String::new(),
            });
        }
        let password = ServerRegistry::password(reg)?;
        let credentials = Credentials {
            login: reg.login.clone(),
            password,
        };
        self.credentials.insert(server.clone(), credentials.clone());
        Some(credentials)
    }

    /// A rejected login is asked for again.
    pub fn forget_login(&mut self, server: &ServerId) {
        self.credentials.remove(server);
    }

    /// Takes the login given. To `remember` it, the registration that
    /// keeps it is returned, for the registry to save.
    pub fn log_in(
        &mut self,
        server: &ServerId,
        credentials: Credentials,
        remember: bool,
    ) -> Option<Registration> {
        self.credentials.insert(server.clone(), credentials.clone());
        let reg = self.known.get(server).filter(|_| remember)?.clone();
        let reg = Registration {
            login: credentials.login,
            password: credentials.password,
            remember_password: true,
            ..reg
        };
        // Known first, so saving it does not count as an edit that starts
        // the server over.
        self.known.insert(server.clone(), reg.clone());
        Some(reg)
    }

    /// The session of `server`'s connection to `database`, logged in as
    /// `login` or as the server's own login.
    fn session(&mut self, server: &ServerId, login: Option<&LoginAs>, database: &str) -> &Session {
        self.sessions
            .entry(SessionKey::new(server, login, database))
            .or_default()
    }

    /// Closes every connection to the server, of every login.
    pub fn close_sessions(&mut self, server: &ServerId) {
        self.sessions.retain(|key, _| key.server != *server);
    }

    /// Closes the connection to `database`, so it can be dropped.
    pub fn close_database(
        &mut self,
        server: &ServerId,
        database: &str,
    ) -> impl Future<Output = ()> + use<> {
        let closed = self
            .sessions
            .remove(&SessionKey::new(server, None, database))
            .map(|session| session.run(|conn| *conn = None));
        async move {
            if let Some(closed) = closed {
                let _ = closed.await;
            }
        }
    }

    /// Runs one of the tree's queries on the server's own connection to
    /// `database`; `None` until a login is known.
    pub fn read_rows(
        &mut self,
        server: &ServerId,
        database: Option<String>,
        sql: &'static str,
        params: Vec<String>,
    ) -> Option<oneshot::Receiver<Result<Vec<Row>, LoadError>>> {
        let database = match database {
            Some(database) => database,
            None => self.known.get(server)?.database.clone(),
        };
        let reg = self.registration_with(server, &database, None)?;
        let session = self.session(server, None, &reg.database);
        Some(session.run(move |conn| run_query(conn, reg, sql, &params)))
    }

    /// The children of `node` of `server`, as the tree lists them: known
    /// without asking, or read from the catalog and filtered as the server's
    /// tree filter says.
    pub fn children(
        &mut self,
        server: &ServerId,
        node: &Node,
    ) -> impl Future<Output = Result<Vec<Child>, LoadError>> + use<> {
        enum Listing {
            Known(Vec<Child>),
            Read(oneshot::Receiver<Result<Vec<Row>, LoadError>>, Lister),
        }
        let known = self.known.get(server).cloned();
        let filter = known
            .as_ref()
            .map(|reg| reg.filter.clone())
            .unwrap_or_default();
        let listing = match known.as_ref().map(|reg| (reg, catalog_for(reg))) {
            None => Err(LoadError::from("The server is not registered.".to_owned())),
            Some((reg, None)) => Err(LoadError::from(format!(
                "Browsing {} servers is not available yet.",
                reg.server_type
            ))),
            Some((_, Some(dialect))) => match dialect.expand(node) {
                Expand::Fixed(children) => Ok(Listing::Known(children)),
                Expand::Query(query) => self
                    .read_rows(server, query.database, query.sql, query.params)
                    .map(|rows| Listing::Read(rows, query.children))
                    .ok_or_else(|| LoadError::from("No login is known.".to_owned())),
            },
        };
        let parent = node.clone();
        async move {
            match listing? {
                Listing::Known(children) => Ok(children),
                Listing::Read(rows, lister) => {
                    let rows = rows
                        .await
                        .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned().into()))?;
                    Ok(lister
                        .list(&parent, &rows)
                        .into_iter()
                        .filter(|child| filter.shows(&child.node))
                        .collect())
                }
            }
        }
    }

    /// The databases of `server` that accept connections, from its catalog.
    pub fn databases(
        &mut self,
        server: &ServerId,
    ) -> impl Future<Output = Result<Vec<String>, String>> + use<> {
        self.databases_as(server, None)
    }

    /// The same, logged in as `login`.
    pub fn databases_as(
        &mut self,
        server: &ServerId,
        login: Option<&LoginAs>,
    ) -> impl Future<Output = Result<Vec<String>, String>> + use<> {
        let known = self.known.get(server).cloned();
        let name = known
            .as_ref()
            .map(|reg| reg.name.clone())
            .unwrap_or_default();
        let filter = known
            .as_ref()
            .map(|reg| reg.filter.clone())
            .unwrap_or_default();
        let query = known.as_ref().and_then(catalog_for).and_then(|dialect| {
            match dialect.expand(&Node::Databases) {
                Expand::Query(query) => Some(query),
                Expand::Fixed(_) => None,
            }
        });
        let reg = match (known, &query) {
            (Some(known), Some(query)) => {
                let database = query.database.clone().unwrap_or(known.database);
                self.registration_with(server, &database, login)
            }
            _ => None,
        };
        let done = match (reg, query) {
            (Some(reg), Some(query)) => {
                let session = self.session(server, login, &reg.database);
                let (sql, params, children) = (query.sql, query.params, query.children);
                Ok(session.run(move |conn| {
                    run_query(conn, reg, sql, &params)
                        .map(|rows| children.list(&Node::Databases, &rows))
                        .map_err(|err| error_text(&err.message))
                }))
            }
            _ => Err(format!("Not connected to {name}.")),
        };
        async move {
            let children = done?.await.map_err(|_| THREAD_STOPPED.to_owned())??;
            Ok(children
                .into_iter()
                .filter(|child| !child.empty && filter.shows(&child.node))
                .map(|child| child.node.label())
                .collect())
        }
    }

    /// Runs the queries in order on the server's own connection to
    /// `database`, and returns their rows.
    pub fn query_all(
        &mut self,
        server: &ServerId,
        database: &str,
        queries: Vec<(&'static str, Vec<String>)>,
    ) -> impl Future<Output = Result<Vec<Vec<Row>>, String>> + use<> {
        self.query_all_as(server, database, None, queries)
    }

    /// The same, logged in as `login`.
    pub fn query_all_as(
        &mut self,
        server: &ServerId,
        database: &str,
        login: Option<&LoginAs>,
        queries: Vec<(&'static str, Vec<String>)>,
    ) -> impl Future<Output = Result<Vec<Vec<Row>>, String>> + use<> {
        let job = self.job(server, database, login, move |conn, reg| {
            queries
                .iter()
                .map(|(sql, params)| run_query(conn, reg.clone(), sql, params))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|err| error_text(&err.message))
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// Runs `sql` on the server's own connection to `database`: its first
    /// result set, with the columns, at most `max_rows` rows of it.
    pub fn query_table(
        &mut self,
        server: &ServerId,
        database: &str,
        sql: String,
        max_rows: Option<usize>,
    ) -> impl Future<Output = Result<ResultTable, String>> + use<> {
        let job = self.job(server, database, None, move |conn, reg| {
            connect(conn, reg).map_err(|err| error_text(&err.message))?;
            let results = conn
                .as_ref()
                .expect("connected above")
                .execute_checked(&sql, max_rows)
                .map_err(|err| error_text(&err.to_string()))?;
            results
                .into_iter()
                .find_map(|result| match result {
                    StatementResult::Rows(table) => Some(table),
                    _ => None,
                })
                .ok_or_else(|| "The query returns no rows.".to_owned())
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// Runs the statements in one transaction, rolled back on an error.
    pub fn execute_all(
        &mut self,
        server: &ServerId,
        database: &str,
        statements: Vec<String>,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let job = self.job(server, database, None, move |conn, reg| {
            transaction(conn, reg, &statements, None, true)
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// Runs the statements in a transaction that is rolled back: Check
    /// Syntax. `around` runs before them and after, after even when one
    /// failed.
    pub fn check_all(
        &mut self,
        server: &ServerId,
        database: &str,
        statements: Vec<String>,
        around: Option<(&'static str, &'static str)>,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let job = self.job(server, database, None, move |conn, reg| {
            transaction(conn, reg, &statements, around, false)
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// Runs `sql` on the server's own connection to `database`, every
    /// statement of it to succeed.
    pub fn execute(
        &mut self,
        server: &ServerId,
        database: &str,
        sql: String,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let job = self.job(server, database, None, move |conn, reg| {
            run_statement(conn, reg, &sql)
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// What the server and its driver say about themselves, and the first
    /// value of `sql`, a query for the server's own description.
    pub fn server_info(
        &mut self,
        server: &ServerId,
        sql: Option<&'static str>,
    ) -> impl Future<Output = Result<(ServerInfo, Option<String>), String>> + use<> {
        let database = self.registered_database(server).unwrap_or_default();
        let job = self.job(server, &database, None, move |conn, reg| {
            connect(conn, reg).map_err(|err| error_text(&err.message))?;
            let conn = conn.as_ref().expect("connected above");
            let info = conn
                .server_info()
                .map_err(|err| error_text(&err.to_string()))?;
            let text = match sql {
                Some(sql) => conn
                    .query(sql, &[])
                    .map_err(|err| error_text(&err.to_string()))?
                    .rows
                    .first()
                    .and_then(|row| row.first().cloned().flatten()),
                None => None,
            };
            Ok((info, text))
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// Connects to `database` unless connected, and what the server and its
    /// driver say about themselves; a failed login or an unknown SSH key
    /// tells so.
    pub fn open(
        &mut self,
        server: &ServerId,
        database: &str,
    ) -> impl Future<Output = Result<ServerInfo, LoadError>> + use<> {
        let reg = self.registration_with(server, database, None);
        let session = self.session(server, None, database);
        let done = reg.map(|reg| {
            session.run(move |conn| {
                connect(conn, reg)?;
                let info = conn.as_ref().expect("connected above").server_info();
                info.map_err(|err| LoadError::from(err.to_string()))
            })
        });
        async move {
            let done = done.ok_or_else(|| LoadError::from("No login is known.".to_owned()))?;
            done.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned().into()))
        }
    }

    /// Runs `script` on the server's own connection to `database`; `each`
    /// gets what each statement or batch gave, on the session's thread, as
    /// it ends. An error when one failed, saying what became of the rest.
    pub fn run_script<F: FnMut(Ran) + Send + 'static>(
        &mut self,
        server: &ServerId,
        database: &str,
        script: Script,
        each: F,
    ) -> impl Future<Output = Result<(), String>> + use<F> {
        let job = self.job(server, database, None, move |conn, reg| {
            script::run(conn, &reg, &script, each)
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// Queues `job` on the session of (server, login, database).
    pub fn job<T: Send + 'static>(
        &mut self,
        server: &ServerId,
        database: &str,
        login: Option<&LoginAs>,
        job: impl FnOnce(&mut Option<Connection>, Registration) -> Result<T, String> + Send + 'static,
    ) -> Result<oneshot::Receiver<Result<T, String>>, String> {
        let Some(reg) = self.registration_with(server, database, login) else {
            let name = self.name(server).unwrap_or("the server");
            return Err(format!(
                "Not connected to {name}; expand it in the Servers panel first."
            ));
        };
        let session = self.session(server, login, database);
        Ok(session.run(move |conn| job(conn, reg)))
    }
}

pub fn catalog_for(reg: &Registration) -> Option<Dialect> {
    wds_servers::dialect(&reg.server_type)
}

fn same_connection(a: &Registration, b: &Registration) -> bool {
    // Everything but what does not make the connection: names, looks, the tree's filter.
    *a == Registration {
        name: a.name.clone(),
        environment: a.environment.clone(),
        tab_color: a.tab_color.clone(),
        tab_title_format: a.tab_title_format.clone(),
        remember_password: a.remember_password,
        scripts_folder: a.scripts_folder.clone(),
        group: a.group.clone(),
        imported_from: a.imported_from.clone(),
        imported_modified: a.imported_modified,
        masking: a.masking.clone(),
        filter: a.filter.clone(),
        ..b.clone()
    }
}

/// SQLState class 28 is "invalid authorization"; PostgreSQL reports a
/// missing password as 08004, a rejected connection.
fn is_login_rejected(err: &wds_jdbc::Error) -> bool {
    matches!(err, wds_jdbc::Error::Java { sql_state: Some(state), .. }
        if state.starts_with("28") || state == "08004")
}

fn run_query(
    conn: &mut Option<Connection>,
    reg: Registration,
    sql: &str,
    params: &[String],
) -> Result<Vec<Row>, LoadError> {
    connect(conn, reg)?;
    let params: Vec<&str> = params.iter().map(String::as_str).collect();
    let table = conn
        .as_ref()
        .expect("connected above")
        .query(sql, &params)
        .map_err(|e| {
            // The connection may be broken; reconnect on the next attempt.
            *conn = None;
            e.to_string()
        })?;
    Ok(table.rows)
}

/// Runs `sql`, every statement of it to succeed. SQL Server runs a batch
/// on past a failed statement: the error tells so.
fn run_statement(
    conn: &mut Option<Connection>,
    reg: Registration,
    sql: &str,
) -> Result<(), String> {
    connect(conn, reg).map_err(|err| error_text(&err.message))?;
    let done = run_checked(conn.as_ref().expect("connected above"), sql);
    done.map_err(|failed| {
        if failed.lost {
            *conn = None;
        }
        match failed.ran_on {
            true => format!("{}\n\nThe batch's other statements ran.", failed.message),
            false => failed.message,
        }
    })
}

struct Failed {
    message: String,
    /// The statements after the failed one ran.
    ran_on: bool,
    /// The connection is gone.
    lost: bool,
}

fn run_checked(conn: &Connection, sql: &str) -> Result<(), Failed> {
    match conn.execute(sql, None) {
        Ok(results) => match results.iter().find_map(StatementResult::error) {
            None => Ok(()),
            Some(err) => Err(Failed {
                message: error_text(&err.message),
                ran_on: true,
                lost: false,
            }),
        },
        Err(err) => Err(Failed {
            message: error_text(&err.to_string()),
            ran_on: false,
            // SQLState class 08: the connection is gone; reconnect next time.
            lost: matches!(&err, wds_jdbc::Error::Java { sql_state: Some(state), .. } if state.starts_with("08")),
        }),
    }
}

/// Runs `statements` in one transaction, between the two of `around`;
/// the transaction is kept when all ran and `keep` says so.
fn transaction(
    conn: &mut Option<Connection>,
    reg: Registration,
    statements: &[String],
    around: Option<(&str, &str)>,
    keep: bool,
) -> Result<(), String> {
    connect(conn, reg).map_err(|err| error_text(&err.message))?;
    let open = conn.as_ref().expect("connected above");
    let tx = open
        .transaction()
        .map_err(|err| error_text(&err.to_string()))?;
    let mut lost = false;
    let mut run = |sql: &str| {
        run_checked(open, sql).map_err(|failed| {
            lost |= failed.lost;
            failed.message
        })
    };
    let mut done = around.map_or(Ok(()), |(before, _)| run(before));
    for sql in statements {
        if done.is_err() {
            break;
        }
        done = run(sql);
    }
    if let Some((_, after)) = around {
        let after = run(after);
        done = done.and(after);
    }
    let ended = match (done, keep) {
        (Ok(()), true) => tx.commit().map_err(|err| session::commit_failed(&err)),
        (done, _) => match (done, tx.rollback()) {
            (Ok(()), Ok(())) => Ok(()),
            (Ok(()), Err(err)) => Err(session::rollback_failed(&err)),
            (Err(failed), rollback) => Err(session::not_kept(&failed, rollback, "")),
        },
    };
    if lost {
        *conn = None;
    }
    ended
}

fn connect(conn: &mut Option<Connection>, reg: Registration) -> Result<(), LoadError> {
    session::connect(conn, &reg).map_err(|err| LoadError {
        login_rejected: is_login_rejected(&err),
        unknown_key: reg
            .ssh
            .enabled
            .then(|| ssh::unknown_key(&reg.ssh).map(Box::new))
            .flatten(),
        message: err.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::{Registration, same_connection};
    use crate::readable;

    #[test]
    fn a_changed_url_or_property_is_a_new_connection() {
        let reg = Registration {
            host: "db".into(),
            ..Default::default()
        };
        let renamed = Registration {
            name: "Other".into(),
            tab_color: "red".into(),
            ..reg.clone()
        };
        assert!(same_connection(&reg, &renamed));
        let url = Registration {
            url: "jdbc:postgresql://db/x".into(),
            ..reg.clone()
        };
        assert!(!same_connection(&reg, &url));
        let password = Registration {
            password: "new".into(),
            ..reg.clone()
        };
        assert!(!same_connection(&reg, &password));
    }

    #[test]
    fn errors_drop_the_exception_class() {
        assert_eq!(
            readable(
                "org.postgresql.util.PSQLException: password authentication failed\n  caused by: x"
            ),
            "password authentication failed"
        );
        assert_eq!(
            readable("Browsing MySQL servers is not available yet."),
            "Browsing MySQL servers is not available yet."
        );
    }
}

#[cfg(test)]
mod live {
    use super::{Registration, run_statement, transaction};

    fn sql_server() -> Registration {
        Registration {
            server_type: "MS SQL Server".into(),
            host: std::env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into()),
            port: Some(1433),
            login: "sa".into(),
            password: std::env::var("WDS_TESTENV_PASSWORD")
                .unwrap_or_else(|_| "Wds_Test_2026".into()),
            ssl: wds_servers::ssl::Ssl {
                mode: wds_servers::ssl::REQUIRE.into(),
                ..Default::default()
            },
            ..Default::default()
        }
        .in_database("wds_scratch")
    }

    /// SQL Server runs a batch on past a failed statement: the batch still
    /// fails, and its transaction keeps nothing.
    #[test]
    #[ignore = "needs the test VM, see testenv/README.md"]
    fn a_partly_failed_batch_fails_and_is_rolled_back() {
        let reg = sql_server();
        let mut conn = None;
        let run = |conn: &mut _, sql: &str| run_statement(conn, reg.clone(), sql);
        let _ = run(&mut conn, "drop table if exists dbo.wds_batch_test");
        run(&mut conn, "create table dbo.wds_batch_test (id int)").unwrap();

        let batch = "insert into dbo.wds_batch_test values (1); select 1/0; insert into dbo.wds_batch_test values (2)";
        let failed = transaction(&mut conn, reg.clone(), &[batch.into()], None, true).unwrap_err();
        assert!(failed.contains("zero"), "{failed}");
        let count = |conn: &mut Option<wds_jdbc::Connection>| {
            let open = conn.as_ref().unwrap();
            open.query("select count(*) from dbo.wds_batch_test", &[])
                .unwrap()
                .rows[0][0]
                .clone()
        };
        assert_eq!(count(&mut conn).as_deref(), Some("0"));
        assert!(conn.as_ref().unwrap().auto_commit());

        // Without one, the rest ran, and the error says so.
        let failed = run(&mut conn, batch).unwrap_err();
        assert!(failed.contains("other statements ran"), "{failed}");
        assert_eq!(count(&mut conn).as_deref(), Some("2"));
        run(&mut conn, "drop table dbo.wds_batch_test").unwrap();
    }
}
