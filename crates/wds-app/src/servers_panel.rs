//! The Servers panel. Children load on first expand, on the session of the
//! node's (server, database); the GPUI Kit `Tree` is rebuilt from the model.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::tree::{Tree, TreeEvent, TreeItem, TreeState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use wds_catalog::tree::Lister;
use wds_catalog::{Child, Dialect, Expand, Folder, Kind as CatalogKind, Node, Query, Quote, Row};
use wds_jdbc::{Connection, ResultTable, ServerInfo, StatementResult};

use crate::icons::AppIcon;
use crate::login_dialog::{self, Login};
use crate::menus::{self, Refresh};
use crate::message::Message;
use crate::options::Options;
use crate::servers::Registration;
use crate::session::{self, Session};
use crate::tree_menu::{self, Target};
use crate::tree_row::{Click, DraggedObjects, OnDrop, tree_row};
use crate::tree_search::{QuickSearch, Typed};
use wds_servers::registry::ServerRegistry;
use wds_servers::ssh::{self, HostKey};

const ROOT_ID: &str = "root";
/// Joins tree ids; cannot appear in a server or object name typed by a person.
const SEP: char = '\u{1f}';
/// Ends the id of a node's "Loading…" or error row.
const NOTE: &str = "\u{1f}note";

enum Load {
    NotLoaded,
    /// Waiting for the load with this generation.
    Loading(u64),
    /// Read again by the load with this generation, showing what it listed
    /// until then, so a refresh does not flash.
    Rereading(u64),
    Loaded,
    Failed(String),
}

enum Kind {
    Root,
    /// A server group: its path, "/"-separated.
    Group(String),
    Catalog {
        server: String,
        node: Node,
    },
}

struct TreeNode {
    id: SharedString,
    label: SharedString,
    kind: Kind,
    expanded: bool,
    load: Load,
    children: Vec<TreeNode>,
    /// Known to have no children, such as a database that accepts no
    /// connections: a reload keeps it so.
    empty: bool,
    /// Shown after its name: a database's state.
    note: Option<SharedString>,
}

impl TreeNode {
    fn group(path: &str, expanded: bool) -> Self {
        Self {
            // Starts with SEP: no server's id does.
            id: format!("{SEP}group{SEP}{path}").into(),
            label: path.rsplit('/').next().unwrap_or(path).to_owned().into(),
            kind: Kind::Group(path.to_owned()),
            expanded,
            load: Load::Loaded,
            children: Vec::new(),
            empty: false,
            note: None,
        }
    }

    /// Takes the servers' nodes out of this one and its groups.
    fn take_servers(&mut self, servers: &mut HashMap<String, TreeNode>) {
        for mut node in self.children.drain(..) {
            match &node.kind {
                Kind::Catalog { server, .. } => {
                    servers.insert(server.clone(), node);
                }
                Kind::Group(_) => node.take_servers(servers),
                Kind::Root => {}
            }
        }
    }

    /// Lists the groups in `path` ("" for none), then its servers.
    fn fill(
        &mut self,
        path: &str,
        groups: &[String],
        servers: &[Registration],
        nodes: &mut HashMap<String, TreeNode>,
        collapsed: &HashSet<String>,
    ) {
        for group in groups.iter().filter(|g| parent_group(g) == path) {
            let mut node = TreeNode::group(group, !collapsed.contains(group));
            node.fill(group, groups, servers, nodes, collapsed);
            self.children.push(node);
        }
        for reg in servers.iter().filter(|s| s.group == path) {
            if let Some(node) = nodes.remove(&reg.name) {
                self.children.push(node);
            }
        }
    }

    fn server(server: &str) -> Self {
        Self::catalog(server, server, None, Child::new(Node::Server))
    }

    /// Ids are paths: one object can be listed in several places.
    fn catalog(parent_id: &str, server: &str, dialect: Option<Dialect>, child: Child) -> Self {
        let Child { node, empty, note } = child;
        let label = match (&node, dialect) {
            (Node::Server, _) => server.into(),
            (other, Some(dialect)) => dialect.label(other).into(),
            (other, None) => other.label().into(),
        };
        Self {
            id: format!("{parent_id}{SEP}{}", node.key()).into(),
            label,
            // Known to be empty: shown without an expander.
            load: if empty { Load::Loaded } else { Load::NotLoaded },
            kind: Kind::Catalog {
                server: server.to_owned(),
                node,
            },
            expanded: false,
            children: Vec::new(),
            empty,
            note: note.map(Into::into),
        }
    }

    fn find(&self, id: &str) -> Option<&TreeNode> {
        if self.id.as_ref() == id {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(id))
    }

    fn find_catalog(&self, server: &str, node: &Node) -> Option<SharedString> {
        if let Kind::Catalog {
            server: own_server,
            node: own_node,
        } = &self.kind
            && own_server == server
            && own_node == node
        {
            return Some(self.id.clone());
        }
        self.children
            .iter()
            .find_map(|child| child.find_catalog(server, node))
    }

    /// The ids of the loaded nodes of `server` that `matches` picks.
    fn collect(&self, server: &str, matches: &dyn Fn(&Node) -> bool, ids: &mut Vec<SharedString>) {
        if let Kind::Catalog {
            server: own_server,
            node,
        } = &self.kind
            && own_server == server
            && matches(node)
            && !matches!(self.load, Load::NotLoaded)
        {
            ids.push(self.id.clone());
        }
        for child in &self.children {
            child.collect(server, matches, ids);
        }
    }

    /// The node that lists `id`.
    fn parent_of(&self, id: &str) -> Option<&TreeNode> {
        if self.children.iter().any(|child| child.id.as_ref() == id) {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.parent_of(id))
    }

    /// Puts `fresh` in place of the children. One that was open stays open
    /// and shows what it listed until it is read again: those are returned.
    fn replace_children(&mut self, mut fresh: Vec<TreeNode>) -> Vec<SharedString> {
        let mut previous: HashMap<SharedString, TreeNode> = self
            .children
            .drain(..)
            .map(|child| (child.id.clone(), child))
            .collect();
        let mut reread = Vec::new();
        for child in &mut fresh {
            if let Some(old) = previous.remove(&child.id)
                && old.expanded
                && !child.empty
                && matches!(old.load, Load::Loaded | Load::Rereading(_))
            {
                child.expanded = true;
                child.children = old.children;
                child.load = Load::Loaded;
                reread.push(child.id.clone());
            }
        }
        self.children = fresh;
        reread
    }

    fn find_mut(&mut self, id: &str) -> Option<&mut TreeNode> {
        if self.id.as_ref() == id {
            return Some(self);
        }
        self.children
            .iter_mut()
            .find_map(|child| child.find_mut(id))
    }

    fn reset(&mut self) {
        // Roles with members are leaves that have children.
        let leaf = matches!(&self.kind, Kind::Catalog { node, .. } if node.is_leaf());
        if !self.empty && (!leaf || !self.children.is_empty()) {
            self.load = Load::NotLoaded;
            self.children.clear();
        }
    }
}

#[derive(Clone)]
struct Credentials {
    login: String,
    password: String,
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

/// The name `login`'s connections to `server` are kept under.
fn session_server(server: &str, login: Option<&LoginAs>) -> String {
    match login {
        Some(login) => format!("{server}\u{1}{}\u{1}{}", login.login, login.role),
        None => server.to_owned(),
    }
}

struct LoadError {
    message: String,
    /// The server refused the login, so asking again may help.
    login_rejected: bool,
    /// The SSH server's key is not known: trusting it may help.
    unknown_key: Option<Box<HostKey>>,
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

struct Request {
    id: SharedString,
    generation: u64,
    server: String,
    catalog: Node,
    children: Lister,
}

#[derive(Clone)]
struct Look {
    icon: AppIcon,
    error: bool,
    /// The name a drag drops into a query: the SQL name, else the label;
    /// `None` for a note, which cannot be dragged.
    text: Option<SharedString>,
    /// A server's row: the server.
    server: Option<SharedString>,
    /// The root's or a group's row: where dropped servers go.
    group: Option<SharedString>,
    /// Muted after the name: a database's state.
    after: Option<SharedString>,
}

pub struct ServersPanel {
    registry: Entity<ServerRegistry>,
    tree: Entity<TreeState>,
    /// Passes focus on to the tree.
    focus_handle: FocusHandle,
    root: TreeNode,
    known: HashMap<String, Registration>,
    sessions: HashMap<(String, String), Session>,
    generation: u64,
    credentials: HashMap<String, Credentials>,
    awaiting_login: HashMap<String, Vec<SharedString>>,
    /// Selected row hidden by a reload.
    hidden_selection: Option<SharedString>,
    /// The tree highlights the last right-clicked row until a rebuild.
    right_clicked: bool,
    /// Server groups shown closed.
    collapsed: HashSet<String>,
    /// Rows selected with Ctrl or Shift; see [`Self::selected_ids`].
    selection: Vec<SharedString>,
    /// Where a Shift click's range starts.
    anchor: Option<SharedString>,
    /// A selected row pressed without keys: it alone is selected when the
    /// button is released over it, not when a drag follows.
    pressed: Option<SharedString>,
    looks: Rc<HashMap<SharedString, Look>>,
    quick: QuickSearch,
    _subscriptions: Vec<Subscription>,
}

impl ServersPanel {
    pub fn new(
        registry: Entity<ServerRegistry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let focus_handle = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus_handle, window, |this, window, cx| {
                this.tree.update(cx, |tree, cx| tree.focus(window, cx))
            }),
            cx.observe(&registry, |this, _, cx| this.sync_servers(cx)),
            // Server › DBA Tools follows the selected server.
            cx.observe(&tree, |this, tree, cx| {
                let server_type = this.selected_target(cx).map(|target| target.server_type);
                crate::menus::set_server_type(server_type, cx);
                if this.quick.follow(tree.read(cx)) {
                    cx.notify();
                }
            }),
            cx.on_focus_out(&focus_handle, window, |this, _, _, cx| this.end_quick(cx)),
            cx.subscribe_in(
                &tree,
                window,
                |this, _, event: &TreeEvent, window, cx| match event {
                    TreeEvent::Expanded(id) => this.set_expanded(id, true, window, cx),
                    TreeEvent::Collapsed(id) => this.set_expanded(id, false, window, cx),
                },
            ),
        ];
        let mut this = Self {
            registry,
            tree,
            focus_handle,
            root: TreeNode {
                id: ROOT_ID.into(),
                label: "Local Database Servers".into(),
                kind: Kind::Root,
                expanded: true,
                load: Load::Loaded,
                children: Vec::new(),
                empty: false,
                note: None,
            },
            known: HashMap::new(),
            sessions: HashMap::new(),
            generation: 0,
            credentials: HashMap::new(),
            awaiting_login: HashMap::new(),
            hidden_selection: None,
            right_clicked: false,
            collapsed: HashSet::new(),
            selection: Vec::new(),
            anchor: None,
            pressed: None,
            looks: Rc::default(),
            quick: QuickSearch::default(),
            _subscriptions: subscriptions,
        };
        this.sync_servers(cx);
        this
    }

    fn end_quick(&mut self, cx: &mut Context<Self>) {
        if self.quick.end() {
            cx.notify();
        }
    }

    fn quick_search(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.quick.key(event, &self.tree, cx) {
            Typed::Ignored => return,
            Typed::Kept => {}
            Typed::Moved(ix) => {
                self.anchor = self.tree.read(cx).entry(ix).map(|e| e.item().id.clone());
                self.selection.clear();
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// A dependency acts as the object it is.
    fn menu_target(&self, id: &str) -> Option<Target> {
        let Kind::Catalog { server, node } = &self.root.find(id)?.kind else {
            return None;
        };
        let found = self.root.find(id)?;
        Some(Target {
            server: server.clone(),
            node: node.as_object().unwrap_or_else(|| node.clone()),
            server_type: self.known.get(server)?.server_type.clone(),
            state: found.note.as_ref().map(ToString::to_string),
        })
    }

    /// The selected rows, in the tree's order: the multi-selection when it
    /// has the tree's selected row, else that row alone.
    fn selected_ids(&self, cx: &App) -> Vec<SharedString> {
        let tree = self.tree.read(cx);
        let Some(current) = tree.selected_item().map(|item| item.id.clone()) else {
            return Vec::new();
        };
        if !self.selection.contains(&current) {
            return vec![current];
        }
        let mut ids: Vec<(usize, SharedString)> = self
            .selection
            .iter()
            .filter_map(|id| Some((tree.index_of(id)?, id.clone())))
            .collect();
        ids.sort_by_key(|(ix, _)| *ix);
        ids.into_iter().map(|(_, id)| id).collect()
    }

    fn select_row(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| {
            tree.set_selected_index(ix, cx);
            tree.focus(window, cx);
        });
    }

    pub fn selected_target(&self, cx: &App) -> Option<Target> {
        self.menu_target(&self.tree.read(cx).selected_item()?.id)
    }

    pub fn selected_server(&self, cx: &App) -> Option<String> {
        let item = self.tree.read(cx).selected_item()?;
        match &self.root.find(&item.id)?.kind {
            Kind::Catalog { server, .. } => Some(server.clone()),
            _ => None,
        }
    }

    /// Into `group` ("" for none), the servers dropped on it.
    fn move_servers(
        &mut self,
        servers: &[SharedString],
        group: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moved = self.registry.update(cx, |registry, cx| {
            let moving: Vec<String> = servers
                .iter()
                .filter(|s| registry.find(s).is_some_and(|reg| reg.group != group))
                .map(|s| s.to_string())
                .collect();
            let moved = moving
                .iter()
                .try_for_each(|server| registry.move_server(server, group));
            cx.notify();
            moved
        });
        if let Err(err) = moved {
            Message::error("Move to Server Group", err).show(window, cx);
        }
    }

    /// Into `group` ("" for the root), the groups dropped on it, with all
    /// they hold.
    fn move_groups(
        &mut self,
        groups: &[SharedString],
        group: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if groups.is_empty() {
            return;
        }
        let moved = self.registry.update(cx, |registry, cx| {
            // A group dragged with one of its own goes as a whole.
            let moving: Vec<&SharedString> = groups
                .iter()
                .filter(|g| {
                    !groups
                        .iter()
                        .any(|other| g.starts_with(&format!("{other}/")))
                })
                .collect();
            let moved = moving
                .iter()
                .try_for_each(|moving| registry.move_group(moving, group));
            cx.notify();
            moved
        });
        if let Err(err) = moved {
            Message::error("Move to Server Group", err).show(window, cx);
        }
    }

    /// The selected server group's path; "" for the root.
    pub fn selected_group(&self, cx: &App) -> Option<String> {
        let item = self.tree.read(cx).selected_item()?;
        match &self.root.find(&item.id)?.kind {
            Kind::Root => Some(String::new()),
            Kind::Group(path) => Some(path.clone()),
            Kind::Catalog { .. } => None,
        }
    }

    /// Where a server registered now goes: the selected group, or the
    /// selected server's.
    pub fn group_for_new_server(&self, cx: &App) -> String {
        self.selected_group(cx)
            .or_else(|| {
                let server = self.selected_server(cx)?;
                Some(self.known.get(&server)?.group.clone())
            })
            .unwrap_or_default()
    }

    /// The database `server` is registered with; may be empty.
    pub fn registered_database(&self, server: &str) -> Option<String> {
        Some(self.known.get(server)?.database.clone())
    }

    pub fn login_name(&self, server: &str) -> Option<String> {
        match self.credentials.get(server) {
            Some(credentials) => Some(credentials.login.clone()),
            None => Some(self.known.get(server)?.login.clone()),
        }
    }

    /// A Query Analyzer's title on `server`, and the login it runs as.
    pub fn query_title(&self, server: &str) -> Option<(String, String)> {
        let login = self.login_name(server)?;
        Some((self.known.get(server)?.tab_title(&login), login))
    }

    /// Every registered server's name, with its group, type and host, by
    /// group.
    pub fn server_list(&self) -> Vec<(SharedString, SharedString)> {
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
                (reg.name.clone().into(), parts.join(" · ").into())
            })
            .collect()
    }

    /// The registration with the login known for `server`, connecting to
    /// `database`; `None` until a login is known.
    pub fn server_type(&self, server: &str) -> Option<&str> {
        Some(&self.known.get(server)?.server_type)
    }

    /// The registration with another login than the panel's.
    pub fn registration_as(
        &self,
        server: &str,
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

    pub fn registration_for(&mut self, server: &str, database: &str) -> Option<Registration> {
        self.registration_with(server, database, None)
    }

    /// The registration of `server` in `database`, logged in as `login`, else
    /// as the server's own login.
    pub(crate) fn registration_with(
        &mut self,
        server: &str,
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
                let credentials = self.credentials_for(&reg)?;
                Registration {
                    login: credentials.login,
                    password: credentials.password,
                    ..reg
                }
            }
        };
        Some(reg.in_database(database))
    }

    /// The databases of `server` that accept connections, from its catalog.
    pub fn databases(
        &mut self,
        server: &str,
    ) -> impl Future<Output = Result<Vec<String>, String>> + use<> {
        self.databases_as(server, None)
    }

    /// The same, logged in as `login`.
    pub fn databases_as(
        &mut self,
        server: &str,
        login: Option<&LoginAs>,
    ) -> impl Future<Output = Result<Vec<String>, String>> + use<> {
        let known = self.known.get(server).cloned();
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
                let session = self
                    .sessions
                    .entry((session_server(server, login), reg.database.clone()))
                    .or_insert_with(Session::new);
                let (sql, params, children) = (query.sql, query.params, query.children);
                Ok(session.run(move |conn| {
                    run_query(conn, reg, sql, &params)
                        .map(|rows| children.list(&Node::Databases, &rows))
                        .map_err(|err| error_text(&err.message))
                }))
            }
            _ => Err(format!("Not connected to {server}.")),
        };
        async move {
            let children = done?
                .await
                .map_err(|_| "The connection thread stopped unexpectedly.".to_owned())??;
            Ok(children
                .into_iter()
                .filter(|child| !child.empty && filter.shows(&child.node))
                .map(|child| child.node.label())
                .collect())
        }
    }

    /// Runs the queries in order on the tree's connection to `database`, and
    /// returns their rows.
    pub fn query_all(
        &mut self,
        server: &str,
        database: &str,
        queries: Vec<(&'static str, Vec<String>)>,
    ) -> impl Future<Output = Result<Vec<Vec<Row>>, String>> + use<> {
        self.query_all_as(server, database, None, queries)
    }

    /// The same, logged in as `login`.
    pub fn query_all_as(
        &mut self,
        server: &str,
        database: &str,
        login: Option<&LoginAs>,
        queries: Vec<(&'static str, Vec<String>)>,
    ) -> impl Future<Output = Result<Vec<Vec<Row>>, String>> + use<> {
        let job = self.connection_job_as(server, database, login, move |conn, reg| {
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

    /// Runs `sql` on the tree's connection to `database`: its first result
    /// set, with the columns, at most `max_rows` rows of it.
    pub fn query_table(
        &mut self,
        server: &str,
        database: &str,
        sql: String,
        max_rows: Option<usize>,
    ) -> impl Future<Output = Result<ResultTable, String>> + use<> {
        let job = self.connection_job(server, database, move |conn, reg| {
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
        server: &str,
        database: &str,
        statements: Vec<String>,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let job = self.connection_job(server, database, move |conn, reg| {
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
        server: &str,
        database: &str,
        statements: Vec<String>,
        around: Option<(&'static str, &'static str)>,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let job = self.connection_job(server, database, move |conn, reg| {
            transaction(conn, reg, &statements, around, false)
        });
        async move {
            job?.await
                .unwrap_or_else(|_| Err(THREAD_STOPPED.to_owned()))
        }
    }

    /// Queues `job` on the session of (server, database), with its login.
    fn connection_job<T: Send + 'static>(
        &mut self,
        server: &str,
        database: &str,
        job: impl FnOnce(&mut Option<Connection>, Registration) -> Result<T, String> + Send + 'static,
    ) -> Result<futures::channel::oneshot::Receiver<Result<T, String>>, String> {
        self.connection_job_as(server, database, None, job)
    }

    fn connection_job_as<T: Send + 'static>(
        &mut self,
        server: &str,
        database: &str,
        login: Option<&LoginAs>,
        job: impl FnOnce(&mut Option<Connection>, Registration) -> Result<T, String> + Send + 'static,
    ) -> Result<futures::channel::oneshot::Receiver<Result<T, String>>, String> {
        let reg = self
            .registration_with(server, database, login)
            .ok_or_else(|| {
                format!("Not connected to {server}; expand it in the Servers panel first.")
            })?;
        let session = self
            .sessions
            .entry((session_server(server, login), database.to_owned()))
            .or_insert_with(Session::new);
        Ok(session.run(move |conn| job(conn, reg)))
    }

    /// Runs on the tree's connection to `database`.
    pub fn execute(
        &mut self,
        server: &str,
        database: &str,
        sql: String,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let reg = self.known.get(server).cloned();
        let credentials = reg.as_ref().and_then(|reg| self.credentials_for(reg));
        let done = match (reg, credentials) {
            (Some(reg), Some(credentials)) => {
                let reg = Registration {
                    login: credentials.login,
                    password: credentials.password,
                    ..reg
                }
                .in_database(database);
                let session = self
                    .sessions
                    .entry((server.to_owned(), reg.database.clone()))
                    .or_insert_with(Session::new);
                Ok(session.run(move |conn| run_statement(conn, reg, &sql)))
            }
            _ => Err(format!(
                "Not connected to {server}; expand it in the Servers panel first."
            )),
        };
        async move {
            done?
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".to_owned()))
        }
    }

    pub fn reload(
        &mut self,
        server: &str,
        node: &Node,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.root.find_catalog(server, node) else {
            return;
        };
        self.reload_id(id, window, cx);
    }

    /// Reloads every loaded node `matches` picks, wherever it is listed.
    pub fn reload_matching(
        &mut self,
        server: &str,
        matches: impl Fn(&Node) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut ids = Vec::new();
        self.root.collect(server, &matches, &mut ids);
        for id in ids {
            self.reload_id(id, window, cx);
        }
    }

    /// A server whose connection settings changed starts over.
    fn sync_servers(&mut self, cx: &mut Context<Self>) {
        let registry = self.registry.read(cx);
        let (servers, groups) = (registry.servers().to_vec(), registry.groups().to_vec());
        let mut previous = HashMap::new();
        self.root.take_servers(&mut previous);
        let mut nodes = HashMap::new();
        for reg in &servers {
            let known = self.known.get(&reg.name);
            let unchanged = known.is_some_and(|known| same_connection(known, reg));
            let refiltered = known.is_some_and(|known| known.filter != reg.filter);
            let node = match previous.remove(&reg.name) {
                Some(node) if unchanged && !refiltered => node,
                // Listed again, through the new filter, on the same connections.
                Some(_) if unchanged => TreeNode::server(&reg.name),
                _ => {
                    self.close_sessions(&reg.name);
                    self.credentials.remove(&reg.name);
                    TreeNode::server(&reg.name)
                }
            };
            nodes.insert(reg.name.clone(), node);
        }
        for gone in previous.keys() {
            self.close_sessions(gone);
            self.credentials.remove(gone);
        }
        self.collapsed.retain(|group| groups.contains(group));
        self.root
            .fill("", &groups, &servers, &mut nodes, &self.collapsed);
        self.known = servers
            .into_iter()
            .map(|reg| (reg.name.clone(), reg))
            .collect();
        self.rebuild(cx);
    }

    /// Closes the tree's connection to `database`, so it can be dropped.
    pub fn close_database(
        &mut self,
        server: &str,
        database: &str,
    ) -> impl Future<Output = ()> + use<> {
        let closed = self
            .sessions
            .remove(&(server.to_owned(), database.to_owned()))
            .map(|session| session.run(|conn| *conn = None));
        async move {
            if let Some(closed) = closed {
                let _ = closed.await;
            }
        }
    }

    fn close_sessions(&mut self, server: &str) {
        let others = format!("{server}\u{1}");
        self.sessions
            .retain(|(name, _), _| name != server && !name.starts_with(&others));
    }

    fn set_expanded(
        &mut self,
        id: &SharedString,
        expanded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.root.find_mut(id) else {
            return;
        };
        node.expanded = expanded;
        if let Kind::Group(path) = &node.kind {
            let path = path.clone();
            if expanded {
                self.collapsed.remove(&path);
            } else {
                self.collapsed.insert(path);
            }
            return;
        }
        // A failed load is retried by expanding the node again.
        if expanded && matches!(node.load, Load::NotLoaded | Load::Failed(_)) {
            self.load(id.clone(), window, cx);
        }
    }

    fn load(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.root.find_mut(&id) else {
            return;
        };
        let Kind::Catalog {
            server,
            node: catalog,
        } = &node.kind
        else {
            return;
        };
        let (server, catalog) = (server.clone(), catalog.clone());
        let Some(reg) = self.known.get(&server).cloned() else {
            return;
        };
        let Some(dialect) = catalog_for(&reg) else {
            node.load = Load::Failed(format!(
                "Browsing {} servers is not available yet.",
                reg.server_type
            ));
            return self.rebuild(cx);
        };
        let query = match dialect.expand(&catalog) {
            Expand::Fixed(children) => {
                let parent_id = node.id.clone();
                let fresh = children
                    .into_iter()
                    .map(|child| TreeNode::catalog(&parent_id, &server, Some(dialect), child))
                    .collect();
                let reread = node.replace_children(fresh);
                node.load = Load::Loaded;
                for child in reread {
                    self.load(child, window, cx);
                }
                return self.rebuild(cx);
            }
            Expand::Query(query) => query,
        };
        let Some(credentials) = self.credentials_for(&reg) else {
            return self.ask_login(&server, id, None, window, cx);
        };

        self.generation += 1;
        let generation = self.generation;
        if let Some(node) = self.root.find_mut(&id) {
            node.load = match node.load {
                Load::Loaded | Load::Rereading(_) => Load::Rereading(generation),
                _ => Load::Loading(generation),
            };
        }
        self.rebuild(cx);

        let Query {
            database,
            sql,
            params,
            children,
        } = query;
        let database = database.unwrap_or_else(|| reg.database.clone());
        let reg = Registration {
            login: credentials.login,
            password: credentials.password,
            ..reg
        }
        .in_database(&database);
        let session = self
            .sessions
            .entry((server.clone(), reg.database.clone()))
            .or_insert_with(Session::new);
        let rows = session.run(move |conn| run_query(conn, reg, sql, &params));
        let request = Request {
            id,
            generation,
            server,
            catalog,
            children,
        };
        cx.spawn_in(window, async move |this, cx| {
            let rows = rows.await.unwrap_or_else(|_| {
                Err("The connection thread stopped unexpectedly."
                    .to_owned()
                    .into())
            });
            let _ = this.update_in(cx, |this, window, cx| {
                this.loaded(request, rows, window, cx)
            });
        })
        .detach();
    }

    fn loaded(
        &mut self,
        request: Request,
        rows: Result<Vec<Row>, LoadError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.root.find_mut(&request.id) else {
            return;
        };
        if !matches!(node.load, Load::Loading(g) | Load::Rereading(g) if g == request.generation) {
            return; // refreshed or disconnected meanwhile
        }
        match rows {
            Ok(rows) => {
                let filter = self
                    .known
                    .get(&request.server)
                    .map(|reg| reg.filter.clone())
                    .unwrap_or_default();
                let fresh = request
                    .children
                    .list(&request.catalog, &rows)
                    .into_iter()
                    .filter(|child| filter.shows(&child.node))
                    .map(|child| {
                        let dialect = Some(request.children.dialect());
                        TreeNode::catalog(&request.id, &request.server, dialect, child)
                    })
                    .collect();
                let reread = node.replace_children(fresh);
                node.load = Load::Loaded;
                for child in reread {
                    self.load(child, window, cx);
                }
            }
            Err(LoadError {
                unknown_key: Some(key),
                ..
            }) => {
                node.load = Load::NotLoaded;
                node.expanded = false;
                self.rebuild(cx);
                return self.ask_trust(&request.server, request.id, *key, window, cx);
            }
            Err(err) if err.login_rejected => {
                // Ask again, showing why.
                node.load = Load::NotLoaded;
                self.credentials.remove(&request.server);
                let reason = readable(&err.message).to_owned();
                return self.ask_login(&request.server, request.id, Some(reason), window, cx);
            }
            Err(err) => node.load = Load::Failed(err.message),
        }
        self.rebuild(cx);
    }

    fn credentials_for(&mut self, reg: &Registration) -> Option<Credentials> {
        if let Some(credentials) = self.credentials.get(&reg.name) {
            return Some(credentials.clone());
        }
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
        self.credentials
            .insert(reg.name.clone(), credentials.clone());
        Some(credentials)
    }

    /// Queues `id` behind an open prompt.
    /// Asks whether to trust the SSH server's key; trusted, `id` opens.
    fn ask_trust(
        &mut self,
        server: &str,
        id: SharedString,
        key: HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.entity().downgrade();
        let text = format!(
            "{server} is reached through the SSH server {}, whose key is not known yet:\n\n{}\n\n\
             Trust it only if it is the key the server's owner gave you.",
            key.host,
            key.fingerprint()
        );
        Message::warning("SSH Server Key", text)
            .buttons(&["Trust and Connect", "Cancel"], 1)
            .ask(window, cx, move |answer, window, cx| {
                if answer != Some(0) {
                    return;
                }
                if let Err(err) = ssh::trust(&key) {
                    return Message::error("SSH Server Key", err).show(window, cx);
                }
                let _ = panel.update(cx, |this, cx| this.set_expanded(&id, true, window, cx));
            });
    }

    fn ask_login(
        &mut self,
        server: &str,
        id: SharedString,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waiting = self.awaiting_login.entry(server.to_owned()).or_default();
        waiting.push(id);
        if waiting.len() > 1 {
            return;
        }
        let Some(reg) = self.known.get(server).cloned() else {
            return;
        };
        self.rebuild(cx);
        let panel = cx.entity().downgrade();
        let server = server.to_owned();
        login_dialog::open(&reg, error, window, cx, move |login, window, cx| {
            let _ = panel.update(cx, |this, cx| this.logged_in(&server, login, window, cx));
        });
    }

    fn logged_in(
        &mut self,
        server: &str,
        login: Option<Login>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waiting = self.awaiting_login.remove(server).unwrap_or_default();
        let Some(login) = login else {
            // Cancelled: fold the waiting nodes back up.
            for id in &waiting {
                if let Some(node) = self.root.find_mut(id) {
                    node.expanded = false;
                }
            }
            return self.rebuild(cx);
        };
        self.credentials.insert(
            server.to_owned(),
            Credentials {
                login: login.login.clone(),
                password: login.password.clone(),
            },
        );
        if login.remember
            && let Some(reg) = self.known.get(server).cloned()
        {
            let reg = Registration {
                login: login.login,
                password: login.password,
                remember_password: true,
                ..reg
            };
            // Known first, so the registry change does not count as an edit
            // that starts the tree over.
            self.known.insert(server.to_owned(), reg.clone());
            let saved = self.registry.update(cx, |registry, cx| {
                let saved = registry.save(Some(server), reg);
                if saved.is_ok() {
                    cx.notify();
                }
                saved
            });
            if let Err(err) = saved {
                window.push_notification(Notification::error(err), cx);
            }
        }
        for id in waiting {
            self.load(id, window, cx);
        }
    }

    fn row_clicked(
        &mut self,
        ix: usize,
        id: &SharedString,
        click: Click,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match click {
            Click::Select(modifiers) => {
                self.end_quick(cx);
                let mut selection = self.selected_ids(cx);
                if modifiers.secondary() {
                    if let Some(pos) = selection.iter().position(|s| s == id) {
                        selection.remove(pos);
                        let last = selection
                            .last()
                            .and_then(|last| self.tree.read(cx).index_of(last));
                        self.select_row(last, window, cx);
                    } else {
                        selection.push(id.clone());
                        self.select_row(Some(ix), window, cx);
                    }
                    self.anchor = Some(id.clone());
                } else if modifiers.shift {
                    let tree = self.tree.read(cx);
                    let anchor = self
                        .anchor
                        .as_ref()
                        .and_then(|anchor| tree.index_of(anchor))
                        .or(tree.selected_index())
                        .unwrap_or(ix);
                    selection = (anchor.min(ix)..=anchor.max(ix))
                        .filter_map(|row| tree.entry(row).map(|entry| entry.item().id.clone()))
                        .collect();
                    self.select_row(Some(ix), window, cx);
                } else {
                    if selection.len() > 1 && selection.contains(id) {
                        self.pressed = Some(id.clone());
                    } else {
                        selection = vec![id.clone()];
                    }
                    self.anchor = Some(id.clone());
                    self.select_row(Some(ix), window, cx);
                }
                self.selection = selection;
                if std::mem::take(&mut self.right_clicked) {
                    self.rebuild(cx);
                }
                cx.notify();
            }
            Click::Release => {
                if self.pressed.take_if(|pressed| pressed == id).is_some() {
                    self.selection = vec![id.clone()];
                    cx.notify();
                }
            }
            Click::Toggle(expand) => {
                self.set_expanded(id, expand, window, cx);
                self.rebuild(cx);
            }
            Click::Open => {}
        }
    }

    /// Reads the node's children again; on a leaf, a "Loading…" or an
    /// error row, its parent's.
    fn refresh(&mut self, _: &Refresh, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selected) = self.tree.read(cx).selected_item() else {
            return;
        };
        let id: SharedString = match selected.id.strip_suffix(NOTE) {
            Some(parent) => parent.to_owned().into(),
            None => selected.id.clone(),
        };
        let leaf = self.root.find(&id).is_some_and(|node| {
            let leaf = matches!(&node.kind, Kind::Catalog { node, .. } if node.is_leaf());
            (leaf || node.empty) && node.children.is_empty()
        });
        let id = match self.root.parent_of(&id) {
            Some(parent) if leaf => parent.id.clone(),
            _ => id,
        };
        self.reload_id(id, window, cx);
    }

    /// Reads the node's children again, and those of them that were open.
    /// An open node shows what it listed until then.
    fn reload_id(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.root.find_mut(&id) else {
            return;
        };
        if node.expanded && !node.empty && matches!(node.load, Load::Loaded) {
            return self.load(id, window, cx);
        }
        node.reset();
        if node.expanded {
            self.load(id, window, cx);
        } else {
            self.rebuild(cx);
        }
    }

    /// Expands the server and its databases, logging in when needed.
    pub fn connect(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.root.find_catalog(name, &Node::Server) else {
            return;
        };
        self.set_expanded(&id, true, window, cx);
        if let Some(databases) = self.root.find_catalog(name, &Node::Databases) {
            self.set_expanded(&databases, true, window, cx);
        }
        self.rebuild(cx);
    }

    /// Asks for the login of `server` when it has none yet; `done` runs once
    /// it has one, not when the prompt is cancelled, and never inside this
    /// call.
    pub fn log_in(
        &mut self,
        server: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let Some(reg) = self.known.get(server).cloned() else {
            return;
        };
        if self.credentials_for(&reg).is_some() {
            return window.defer(cx, done);
        }
        let panel = cx.entity().downgrade();
        let server = server.to_owned();
        login_dialog::open(&reg, None, window, cx, move |login, window, cx| {
            let logged_in = login.is_some();
            let _ = panel.update(cx, |this, cx| this.logged_in(&server, login, window, cx));
            if logged_in {
                done(window, cx);
            }
        });
    }

    pub fn reconnect(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect(name, cx);
        self.connect(name, window, cx);
    }

    /// What the server and its driver say about themselves, and the first
    /// value of `sql`, a query for the server's own description.
    pub fn server_info(
        &mut self,
        server: &str,
        sql: Option<&'static str>,
    ) -> impl Future<Output = Result<(ServerInfo, Option<String>), String>> + use<> {
        let database = self
            .known
            .get(server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default();
        let job = self.connection_job(server, &database, move |conn, reg| {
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

    /// Closes the tree's connections to the server and closes its node,
    /// in whatever group it is.
    pub fn disconnect(&mut self, name: &str, cx: &mut Context<Self>) {
        self.close_sessions(name);
        let Some(id) = self.root.find_catalog(name, &Node::Server) else {
            return self.rebuild(cx);
        };
        if let Some(node) = self.root.find_mut(&id) {
            node.reset();
            node.expanded = false;
        }
        // What was selected inside it is gone: the server is selected.
        self.hidden_selection = None;
        self.rebuild(cx);
        self.tree.update(cx, |tree, cx| {
            let ix = tree.index_of(&id);
            tree.set_selected_index(ix, cx);
        });
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut looks = HashMap::new();
        let options = cx.global::<Options>();
        let naming: Naming = self
            .known
            .iter()
            .filter_map(|(name, reg)| {
                let dialect = catalog_for(reg)?;
                Some((name.clone(), (dialect, options.quote(dialect))))
            })
            .collect();
        let root = to_item(&self.root, &naming, &mut looks);
        self.looks = Rc::new(looks);
        let selected = self
            .tree
            .read(cx)
            .selected_item()
            .map(|item| item.id.clone());
        let selected = selected.or_else(|| self.hidden_selection.take());
        self.hidden_selection = self.tree.update(cx, |tree, cx| {
            tree.set_items(vec![root], cx);
            let id = selected?;
            match tree.index_of(&id) {
                Some(ix) => {
                    tree.set_selected_index(Some(ix), cx);
                    None
                }
                None => Some(id),
            }
        });
        cx.notify();
    }
}

/// The group a group is in; "" for none.
pub(crate) fn parent_group(group: &str) -> &str {
    group.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn catalog_for(reg: &Registration) -> Option<Dialect> {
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

/// Each server's dialect, and how its names are quoted.
type Naming = HashMap<String, (Dialect, Quote)>;

fn to_item(node: &TreeNode, naming: &Naming, looks: &mut HashMap<SharedString, Look>) -> TreeItem {
    looks.insert(node.id.clone(), look(node, naming));
    let children: Vec<TreeItem> = match &node.load {
        Load::Loaded | Load::Rereading(_) => node
            .children
            .iter()
            .map(|child| to_item(child, naming, looks))
            .collect(),
        // A placeholder child makes the node expandable before it is loaded.
        Load::NotLoaded | Load::Loading(_) => {
            vec![note(node, "Loading…", AppIcon::Loader, false, looks)]
        }
        Load::Failed(err) => vec![note(
            node,
            readable(err),
            AppIcon::TriangleAlert,
            true,
            looks,
        )],
    };
    TreeItem::new(node.id.clone(), node.label.clone())
        .expanded(node.expanded)
        .children(children)
}

const THREAD_STOPPED: &str = "The connection thread stopped unexpectedly.";

/// First line, without the Java exception class.
fn readable(err: &str) -> &str {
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

fn note(
    parent: &TreeNode,
    text: &str,
    icon: AppIcon,
    error: bool,
    looks: &mut HashMap<SharedString, Look>,
) -> TreeItem {
    let id: SharedString = format!("{}{NOTE}", parent.id).into();
    looks.insert(
        id.clone(),
        Look {
            icon,
            error,
            text: None,
            server: None,
            group: None,
            after: None,
        },
    );
    TreeItem::new(id, text.to_owned())
}

fn look(node: &TreeNode, naming: &Naming) -> Look {
    let icon = match &node.kind {
        Kind::Root => AppIcon::ServerCog,
        Kind::Group(_) if node.expanded => AppIcon::FolderOpen,
        Kind::Group(_) => AppIcon::FolderClosed,
        Kind::Catalog { node, .. } => match node {
            Node::Server => AppIcon::Server,
            Node::Database { .. } => AppIcon::Database,
            Node::Schema { .. } => AppIcon::Layers,
            Node::Databases
            | Node::Folder { .. }
            | Node::Roles { .. }
            | Node::Tablespaces
            | Node::TablePart { .. }
            | Node::ReferencedBy { .. }
            | Node::KeyColumns { .. }
            | Node::Members { .. } => AppIcon::FolderClosed,
            Node::Member { function: true, .. } => AppIcon::SquareFunction,
            Node::Member {
                function: false, ..
            } => AppIcon::SquareTerminal,
            Node::Item { kind, .. } => item_icon(*kind),
            Node::Object { folder, .. } => object_icon(*folder),
            Node::Role { login: true, .. } => AppIcon::User,
            Node::Role { login: false, .. } => AppIcon::Users,
            Node::Storage => AppIcon::HardDrive,
            Node::Tablespace { .. } => AppIcon::Container,
            Node::Management => AppIcon::Wrench,
            Node::CurrentActivity => AppIcon::Activity,
            Node::ProcessInfo => AppIcon::ScanSearch,
            Node::Process { .. } => AppIcon::Cpu,
            Node::Security => AppIcon::Shield,
        },
    };
    let text = match &node.kind {
        Kind::Catalog { server, node } => naming
            .get(server)
            .and_then(|(dialect, quote)| dialect.sql_name(node, *quote)),
        _ => None,
    }
    .map_or_else(|| node.label.clone(), Into::into);
    let server = match &node.kind {
        Kind::Catalog {
            server,
            node: Node::Server,
        } => Some(server.into()),
        _ => None,
    };
    let group = match &node.kind {
        Kind::Root => Some("".into()),
        Kind::Group(path) => Some(path.into()),
        Kind::Catalog { .. } => None,
    };
    Look {
        icon,
        error: false,
        text: Some(text),
        server,
        group,
        after: node.note.clone(),
    }
}

pub(crate) fn item_icon(kind: CatalogKind) -> AppIcon {
    match kind {
        CatalogKind::Column | CatalogKind::KeyColumn => AppIcon::Columns3,
        CatalogKind::Constraint => AppIcon::KeyRound,
        CatalogKind::Index => AppIcon::ListTree,
        CatalogKind::Rule => AppIcon::ScrollText,
        CatalogKind::Trigger => AppIcon::Zap,
        CatalogKind::Table => AppIcon::Table,
        CatalogKind::View => AppIcon::Eye,
        CatalogKind::MaterializedView => AppIcon::TableProperties,
        CatalogKind::Sequence => AppIcon::ListOrdered,
        CatalogKind::Type => AppIcon::Type,
        CatalogKind::Domain => AppIcon::Box,
        CatalogKind::Function => AppIcon::SquareFunction,
        CatalogKind::Procedure => AppIcon::SquareTerminal,
        CatalogKind::Synonym => AppIcon::ArrowRightLeft,
        CatalogKind::Parameter => AppIcon::Variable,
        CatalogKind::Partition => AppIcon::Rows3,
        CatalogKind::Entry => AppIcon::ScrollText,
        CatalogKind::Other => AppIcon::Dot,
    }
}

fn object_icon(folder: Folder) -> AppIcon {
    match folder {
        Folder::Tables | Folder::SystemTables => AppIcon::Table,
        Folder::MaterializedViews => AppIcon::TableProperties,
        Folder::Views | Folder::SystemViews => AppIcon::Eye,
        Folder::Synonyms => AppIcon::ArrowRightLeft,
        Folder::Sequences => AppIcon::ListOrdered,
        Folder::Constraints => AppIcon::KeyRound,
        Folder::Indexes | Folder::SystemIndexes => AppIcon::ListTree,
        Folder::Triggers | Folder::DatabaseTriggers => AppIcon::Zap,
        Folder::Procedures | Folder::SystemProcedures => AppIcon::SquareTerminal,
        Folder::Functions | Folder::SystemFunctions => AppIcon::SquareFunction,
        Folder::Languages => AppIcon::Languages,
        Folder::Aggregates | Folder::SystemAggregates => AppIcon::Sigma,
        Folder::Operators | Folder::SystemOperators => AppIcon::Diff,
        Folder::Rules => AppIcon::ScrollText,
        Folder::Defaults => AppIcon::Variable,
        Folder::Domains => AppIcon::Box,
        Folder::Datatypes => AppIcon::Type,
        Folder::Packages => AppIcon::Package,
        Folder::Events => AppIcon::CalendarTime,
        Folder::Tablespaces => AppIcon::Container,
        Folder::Processes => AppIcon::Cpu,
        Folder::Users | Folder::Roles => AppIcon::Shield,
        Folder::Schemas | Folder::SystemSchemas => AppIcon::Schema,
        Folder::Databases => AppIcon::Database,
        Folder::DatabaseLinks => AppIcon::LayersLinked,
        Folder::Datafiles => AppIcon::FileCog,
        Folder::Directories => AppIcon::Files,
        Folder::RedoLogs => AppIcon::Rotate2,
        Folder::Profiles => AppIcon::UserCog,
        Folder::Jobs => AppIcon::CalendarTime,
        Folder::Locks => AppIcon::Lock,
        Folder::Assemblies => AppIcon::Binary,
        Folder::XmlSchemaCollections => AppIcon::FileTypeXml,
        Folder::AsymmetricKeys => AppIcon::LockShare,
        Folder::Certificates => AppIcon::Certificate,
        Folder::SymmetricKeys => AppIcon::Lock,
        Folder::AuditSpecifications => AppIcon::ReportSearch,
        Folder::Snapshots => AppIcon::Layers,
        Folder::BackupDevices => AppIcon::HardDrive,
        Folder::ServerTriggers => AppIcon::Zap,
        Folder::AgentLogs | Folder::ServerLogs => AppIcon::ScrollText,
        Folder::Agent => AppIcon::ServerCog,
        Folder::AgentAlerts => AppIcon::TriangleAlert,
        Folder::AgentOperators => AppIcon::User,
        Folder::LinkedServers => AppIcon::LayersLinked,
        Folder::RemoteServers => AppIcon::Server,
        Folder::Nicknames => AppIcon::Table2,
        Folder::Modules => AppIcon::Box,
        Folder::Variables => AppIcon::Variable,
        Folder::BufferPools => AppIcon::Layers,
        Folder::Wrappers => AppIcon::PlugZap,
        Folder::Groups => AppIcon::Users,
        Folder::ServerAudits | Folder::ServerAuditSpecifications => AppIcon::ReportSearch,
    }
}

impl Render for ServersPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let looks = self.looks.clone();
        let selected = self.selected_ids(cx);
        if selected.len() == 1 {
            self.selection.clear();
        }
        let dragged = selected
            .iter()
            .filter_map(|id| looks.get(id)?.text.clone())
            .collect::<Vec<_>>()
            .join(", ");
        // The root stays where it is.
        let moved_group = |look: &Look| look.group.clone().filter(|g| !g.is_empty());
        let dragged = DraggedObjects {
            text: dragged.into(),
            servers: selected
                .iter()
                .filter_map(|id| looks.get(id)?.server.clone())
                .collect(),
            groups: selected
                .iter()
                .filter_map(|id| moved_group(looks.get(id)?))
                .collect(),
            file: None,
        };
        let selected: Rc<HashSet<SharedString>> = Rc::new(selected.into_iter().collect());
        let panel = cx.entity().downgrade();
        let clicks = panel.clone();
        let tree = self.tree.clone();
        let focus_handle = self.focus_handle.clone();
        v_flex()
            .size_full()
            .key_context(menus::SERVER_TREE)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::refresh))
            .on_key_down(cx.listener(Self::quick_search))
            .child(
                Tree::new(&self.tree, move |ix, entry, _, _, cx| {
                    let item = entry.item();
                    let look = looks.get(&item.id).cloned().unwrap_or(Look {
                        icon: AppIcon::FolderClosed,
                        error: false,
                        text: None,
                        server: None,
                        group: None,
                        after: None,
                    });
                    let is_selected = selected.contains(&item.id);
                    // A selected row drags the whole selection.
                    let drag = look.text.clone().map(|text| {
                        if is_selected && selected.len() > 1 {
                            dragged.clone()
                        } else {
                            DraggedObjects {
                                text,
                                servers: look.server.clone().into_iter().collect(),
                                groups: moved_group(&look).into_iter().collect(),
                                file: None,
                            }
                        }
                    });
                    let drop = look.group.clone().map(|group| {
                        let panel = clicks.clone();
                        Rc::new(
                            move |drag: &DraggedObjects, window: &mut Window, cx: &mut App| {
                                let _ = panel.update(cx, |this, cx| {
                                    this.move_servers(&drag.servers, &group, window, cx);
                                    this.move_groups(&drag.groups, &group, window, cx);
                                });
                            },
                        ) as OnDrop
                    });
                    let theme = cx.theme();
                    let (icon_color, text_color) = if look.error {
                        (theme.danger, theme.danger)
                    } else {
                        (theme.muted_foreground, theme.foreground)
                    };
                    let content = h_flex()
                        .gap_1p5()
                        .text_sm()
                        .text_color(text_color)
                        .child(Icon::new(look.icon).small().text_color(icon_color))
                        .child(item.label.clone())
                        .children(look.after.clone().map(|after| {
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!("({after})"))
                        }));
                    let (id, panel) = (item.id.clone(), clicks.clone());
                    let on_click = move |click, window: &mut Window, cx: &mut App| {
                        let _ = panel
                            .update(cx, |this, cx| this.row_clicked(ix, &id, click, window, cx));
                    };
                    tree_row(ix, entry, is_selected, content, drag, drop, on_click, cx)
                })
                .context_menu(move |ix, entry, menu, window, cx| {
                    // Right-click selects, so the commands act on this row.
                    tree.update(cx, |tree, cx| tree.set_selected_index(Some(ix), cx));
                    let Some(panel) = panel.upgrade() else {
                        return menu;
                    };
                    panel.update(cx, |this, _| this.right_clicked = true);
                    let id = &entry.item().id;
                    let menu = menu.action_context(focus_handle.clone());
                    if let Some(Kind::Group(_)) = panel.read(cx).root.find(id).map(|n| &n.kind) {
                        return tree_menu::group_menu(false, menu);
                    }
                    let target = panel.read(cx).menu_target(id);
                    tree_menu::build(target.as_ref(), menu, window, cx)
                })
                .flex_1(),
            )
            .children(self.quick.render(cx))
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
