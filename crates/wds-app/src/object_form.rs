//! What the forms of a schema's objects share: the object, Create's schema
//! list, Alter's read, and Drop that asks first.

use gpui_kit::*;
use wds_catalog::forms::Forms;
use wds_catalog::scripts::Reads;
use wds_catalog::{Dialect, Folder, Node, Quote, Row};

use crate::connections::Connections;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::servers::ServerId;
use crate::tree_menu::Target;
use crate::work_area::{Document, WorkArea};

/// An object, or the folder that lists them.
pub struct ObjectTarget {
    pub server: ServerId,
    pub dialect: Dialect,
    pub db: String,
    pub folder: Folder,
    pub schema: String,
    pub name: Option<String>,
}

impl ObjectTarget {
    pub fn of<F: ObjectForm>(target: Target) -> Option<Self> {
        let dialect = target.dialect().filter(|d| F::has(d.forms()))?;
        let (db, schema, folder, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder,
                name,
                ..
            } if F::FOLDERS.contains(&folder) => (db, schema, folder, Some(name)),
            Node::Folder { db, schema, folder } if F::FOLDERS.contains(&folder) => {
                (db, schema, folder, None)
            }
            _ => return None,
        };
        Some(Self {
            server: target.server,
            dialect,
            db,
            folder,
            schema,
            name,
        })
    }

    pub fn noun(&self) -> &'static str {
        self.folder.singular()
    }

    /// The noun in questions and errors.
    fn what(&self) -> String {
        match self.folder {
            Folder::Datatypes => "type".into(),
            folder => folder.singular().to_lowercase(),
        }
    }
}

/// A form that creates and alters the objects of `FOLDERS`.
pub trait ObjectForm: Document + Sized {
    type Def: 'static;
    const FOLDERS: &'static [Folder];
    /// Whether Alter reads the roles, for its Permissions page.
    const ROLES: bool;

    fn has(forms: &dyn Forms) -> bool;
    fn reads(target: &ObjectTarget, name: &str) -> Reads;
    fn def(target: &ObjectTarget, name: &str, rows: &[Vec<Row>]) -> Option<Self::Def>;
    fn new(
        target: ObjectTarget,
        original: Option<Self::Def>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<Connections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self;
    /// Properties: shown, not altered.
    fn shown_only(self, cx: &mut Context<Self>) -> Self;
    fn drop(target: ObjectTarget, servers: Entity<Connections>, window: &mut Window, cx: &mut App);
}

pub fn reload(target: &ObjectTarget, servers: &WeakEntity<Connections>, cx: &mut App) {
    let (db, folder) = (target.db.clone(), target.folder);
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            move |node| matches!(node, Node::Folder { db: d, folder: f, .. } if *d == db && *f == folder),
            cx,
        )
    });
}

/// Reads the schemas, then opens the form.
pub fn create<F: ObjectForm>(
    target: ObjectTarget,
    servers: Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let queries = target.dialect.forms().table_lists(&target.schema)[..1].to_vec();
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => {
                        let title = format!("Create {}", target.noun());
                        return Message::error(title, err).show(window, cx);
                    }
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form =
                    cx.new(|cx| F::new(target, None, schemas, Vec::new(), servers, window, cx));
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

/// Alter's form, or read only Properties.
pub fn open<F: ObjectForm>(
    target: ObjectTarget,
    servers: Entity<Connections>,
    work_area: &Entity<WorkArea>,
    read_only: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let weak = servers.downgrade();
    let work_area = work_area.downgrade();
    let title = if read_only {
        format!("{} Properties", target.noun())
    } else {
        format!("Alter {}", target.noun())
    };
    read::<F>(
        target,
        &servers,
        title,
        F::ROLES,
        window,
        cx,
        move |target, def, roles, window, cx| {
            let schemas = vec![target.schema.clone().into()];
            let form = cx.new(|cx| {
                let form = F::new(target, Some(def), schemas, roles, weak, window, cx);
                if read_only { form.shown_only(cx) } else { form }
            });
            let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
        },
    );
}

/// Reads the object, and the roles with `roles`, then hands them over;
/// tells when it is gone. Roles are names with whether they log in.
pub fn read<F: ObjectForm>(
    target: ObjectTarget,
    servers: &Entity<Connections>,
    title: String,
    roles: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(ObjectTarget, F::Def, Vec<(SharedString, bool)>, &mut Window, &mut App) + 'static,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let mut queries = F::reads(&target, &name);
    let reads = queries.len();
    if roles {
        let forms = target.dialect.forms();
        queries.push(forms.table_lists(&target.schema).swap_remove(2));
    }
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let Some(def) = F::def(&target, &name, &rows[..reads]) else {
                    let text = format!(
                        "The {} {}.{name} no longer exists.",
                        target.what(),
                        target.schema
                    );
                    return Message::error(title, text).show(window, cx);
                };
                let text = wds_catalog::tree::text;
                let roles = rows[reads..]
                    .iter()
                    .flatten()
                    .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                    .collect();
                then(target, def, roles, window, cx);
            });
        })
        .detach();
}

/// Asks, then runs the DROP `sql` makes of the name.
pub fn drop(
    target: ObjectTarget,
    servers: WeakEntity<Connections>,
    sql: impl FnOnce(&ObjectTarget, &str, Quote) -> String + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let question = format!(
        "Are you sure you want to DROP the {} {}.{name}?",
        target.what(),
        target.schema
    );
    let sql = move |target: &ObjectTarget, quote| sql(target, &name, quote);
    ask_drop(target, servers, question, sql, reload, window, cx);
}

/// Asks `question`, then runs `sql` and reloads what lists the object.
pub fn ask_drop(
    target: ObjectTarget,
    servers: WeakEntity<Connections>,
    question: String,
    sql: impl FnOnce(&ObjectTarget, Quote) -> String + 'static,
    reload: fn(&ObjectTarget, &WeakEntity<Connections>, &mut App),
    window: &mut Window,
    cx: &mut App,
) {
    let title = format!("Drop {}", target.noun());
    Message::question(title, question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(target.dialect);
        let sql = sql(&target, quote);
        let (server, db) = (target.server.clone(), target.db.clone());
        let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql)) else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => reload(&target, &servers, cx),
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}
