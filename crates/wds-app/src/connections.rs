//! The registered servers' connections, apart from any view: a session per
//! server, login and database, the logins given, and the reads and checked
//! runs the tree and the tools make. A server is known by its ID; its name
//! is only shown. What changes a server's objects asks the Servers panel,
//! through an event, to read them again.

use std::collections::HashMap;
use std::rc::Rc;

use futures::channel::oneshot;
use gpui_kit::*;
use wds_catalog::{Dialect, Expand, Node, Row};
use wds_jdbc::{Connection, ResultTable, ServerInfo, StatementResult};
use wds_servers::registry::ServerRegistry;
use wds_servers::ssh::{self, HostKey};

use crate::login_dialog::Login;
use crate::servers::{Registration, ServerId};
use crate::session::{self, Session};

pub(crate) const THREAD_STOPPED: &str = "The connection thread stopped unexpectedly.";

#[derive(Clone)]
pub(crate) struct Credentials {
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

pub(crate) struct LoadError {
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

pub enum ConnectionsEvent {
    /// The registry changed. These servers' connection settings changed,
    /// or they are gone: their sessions and logins are dropped.
    Synced { reset: Vec<ServerId> },
    /// The node of the server changed: read again where it is open.
    Reload { server: ServerId, node: Node },
    /// So did every node `matches` picks.
    ReloadMatching {
        server: ServerId,
        matches: Rc<dyn Fn(&Node) -> bool>,
    },
}

pub struct Connections {
    registry: Entity<ServerRegistry>,
    known: HashMap<ServerId, Registration>,
    sessions: HashMap<SessionKey, Session>,
    credentials: HashMap<ServerId, Credentials>,
    _registry: Subscription,
}

impl EventEmitter<ConnectionsEvent> for Connections {}

impl Connections {
    pub fn new(registry: Entity<ServerRegistry>, cx: &mut Context<Self>) -> Self {
        let observed = cx.observe(&registry, |this, _, cx| this.sync(cx));
        let known = registry
            .read(cx)
            .servers()
            .iter()
            .map(|reg| (reg.id.clone(), reg.clone()))
            .collect();
        Self {
            registry,
            known,
            sessions: HashMap::new(),
            credentials: HashMap::new(),
            _registry: observed,
        }
    }

    pub fn registry(&self) -> &Entity<ServerRegistry> {
        &self.registry
    }

    /// A server whose connection settings changed starts over.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let servers = self.registry.read(cx).servers().to_vec();
        let mut reset = Vec::new();
        for reg in &servers {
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
            .into_iter()
            .map(|reg| (reg.id.clone(), reg))
            .collect();
        cx.emit(ConnectionsEvent::Synced { reset });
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
    pub(crate) fn registration_with(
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
    pub(crate) fn credentials_for(&mut self, server: &ServerId) -> Option<Credentials> {
        if let Some(credentials) = self.credentials.get(server) {
            return Some(credentials.clone());
        }
        let reg = self.known.get(server)?;
        if crate::servers::by_name(&reg.server_type).is_some_and(|ty| !ty.auth(&reg.auth).login) {
            return Some(Credentials {
                login: String::new(),
                password: String::new(),
            });
        }
        let password = reg
            .remember_password
            .then(|| ServerRegistry::password(reg))
            .flatten()?;
        let credentials = Credentials {
            login: reg.login.clone(),
            password,
        };
        self.credentials.insert(server.clone(), credentials.clone());
        Some(credentials)
    }

    /// A rejected login is asked for again.
    pub(crate) fn forget_login(&mut self, server: &ServerId) {
        self.credentials.remove(server);
    }

    /// Takes the login given, and remembers it in the registry when asked.
    pub(crate) fn logged_in(
        &mut self,
        server: &ServerId,
        login: Login,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.credentials.insert(
            server.clone(),
            Credentials {
                login: login.login.clone(),
                password: login.password.clone(),
            },
        );
        let Some(reg) = self.known.get(server).filter(|_| login.remember).cloned() else {
            return Ok(());
        };
        let reg = Registration {
            login: login.login,
            password: login.password,
            remember_password: true,
            ..reg
        };
        // Known first, so the registry change does not count as an edit
        // that starts the server over.
        self.known.insert(server.clone(), reg.clone());
        self.registry.update(cx, |registry, cx| {
            let name = reg.name.clone();
            let saved = registry.save(Some(&name), reg);
            if saved.is_ok() {
                cx.notify();
            }
            saved
        })
    }

    /// The session of `server`'s connection to `database`, logged in as
    /// `login` or as the server's own login.
    fn session(&mut self, server: &ServerId, login: Option<&LoginAs>, database: &str) -> &Session {
        self.sessions
            .entry(SessionKey::new(server, login, database))
            .or_insert_with(Session::new)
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
    pub(crate) fn read_rows(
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

    /// Queues `job` on the session of (server, login, database).
    fn job<T: Send + 'static>(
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

    /// The tree reads `node` of `server` again, where it is open.
    pub fn reload(&mut self, server: &ServerId, node: &Node, cx: &mut Context<Self>) {
        cx.emit(ConnectionsEvent::Reload {
            server: server.clone(),
            node: node.clone(),
        });
    }

    /// The tree reads every node of `server` that `matches` picks again.
    pub fn reload_matching(
        &mut self,
        server: &ServerId,
        matches: impl Fn(&Node) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.emit(ConnectionsEvent::ReloadMatching {
            server: server.clone(),
            matches: Rc::new(matches),
        });
    }
}

pub(crate) fn catalog_for(reg: &Registration) -> Option<Dialect> {
    crate::servers::dialect(&reg.server_type)
}

fn same_connection(a: &Registration, b: &Registration) -> bool {
    (
        &a.server_type,
        &a.host,
        a.port,
        &a.database,
        &a.login,
        &a.ssh,
        &a.ssl,
    ) == (
        &b.server_type,
        &b.host,
        b.port,
        &b.database,
        &b.login,
        &b.ssh,
        &b.ssl,
    )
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

/// First line, without the Java exception class.
pub(crate) fn readable(err: &str) -> &str {
    let line = err.lines().next().unwrap_or(err);
    match line.split_once(": ") {
        Some((class, message)) if class.contains('.') && !class.contains(' ') => message,
        _ => line,
    }
}

pub(crate) fn error_text(err: &str) -> String {
    match err.split_once('\n') {
        Some((_, rest)) => format!("{}\n{rest}", readable(err)),
        None => readable(err).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::readable;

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
