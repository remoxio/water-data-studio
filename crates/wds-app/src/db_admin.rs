//! A database's Tasks: Take Offline, Bring Online, Shrink Database, Shrink
//! Files, Back Up and Restore, as the dialect's [`Admin`] gives them; a
//! client's tools back up and restore in [`crate::dump_dialog`], export
//! jobs in [`crate::pump_dialog`], and Detach and Attach are in
//! [`crate::detach_dialog`]. Each dialog works on a connection of its own,
//! so a long backup leaves the tree free; a database going offline or
//! restored over loses the tree's connection first.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IndexPath, Sizable, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{line_over, ok_cancel};
use wds_catalog::admin::{
    self, Admin, Backup, BackupFile, BackupKind, BackupSet, DatabaseFile, FileShrink, Files,
    Restore,
};
use wds_catalog::{Dialect, Node, Row};

use crate::client_tools::Heard;
use crate::connections::{Connections, error_text};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::servers::{Registration, ServerId};
use crate::session::{self, Session};
use crate::tree_menu::Target as TreeTarget;
use crate::value_viewer::size_text;
use crate::workspace::Workspace;
use crate::{dump_dialog, pump_dialog};

const WIDTH: f32 = 600.;

/// Where a task works.
#[derive(Clone)]
pub struct Place {
    pub server: ServerId,
    /// "" where it is still to be named: Restore on the Databases folder.
    /// A schema, where the dialect's tasks are a schema's.
    pub database: String,
    /// The tree's database holding it: itself, or a schema's.
    pub db: String,
    pub dialect: Dialect,
    /// Logged in, in the database its connection opens: the server's other
    /// one for what a database cannot do to itself.
    pub reg: Registration,
    /// The database's own registration, for what runs in it.
    pub own: Registration,
    pub workspace: WeakEntity<Workspace>,
    pub servers: WeakEntity<Connections>,
    /// The window the task was started from, which its outcome goes to.
    pub main: Main,
}

impl Place {
    pub(crate) fn admin(&self) -> &'static dyn Admin {
        self.dialect
            .admin()
            .expect("only dialects with tasks offer them")
    }

    pub(crate) fn quote(&self, cx: &App) -> wds_catalog::Quote {
        cx.global::<Options>().quote(self.dialect)
    }

    /// The statements in a new Query Analyzer, to change or run.
    pub(crate) fn script(&self, statements: &[String], window: &mut Window, cx: &mut App) {
        let separator = cx.global::<Options>().separator_for(Some(self.dialect));
        let sql = wds_catalog::script(statements, &separator);
        let (server, database) = (self.server.clone(), self.reg.database.clone());
        dialog_window::close(window, cx);
        let workspace = self.workspace.clone();
        self.main.run(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.open_query(&server, database, None, &sql, window, cx);
            });
        });
    }

    /// Closes the tree's connection to the database, then reads the
    /// server's databases again once `done` is.
    pub(crate) fn closing(&self, cx: &mut App) -> impl Future<Output = ()> + use<> {
        let closed = self
            .servers
            .update(cx, |servers, _| {
                servers.close_database(&self.server, &self.database)
            })
            .ok();
        async move {
            if let Some(closed) = closed {
                closed.await;
            }
        }
    }

    /// Reads the server's databases again, or the schemas.
    pub(crate) fn reload(&self, cx: &mut App) {
        let server = self.server.clone();
        let node = match self.admin().exports() {
            true => self.dialect.schemas_node(&self.db),
            false => wds_catalog::Node::Databases,
        };
        let _ = self
            .servers
            .update(cx, |servers, cx| servers.reload(&server, &node, cx));
    }
}

/// A read and its parameters.
pub(crate) type Query = (String, Vec<String>);

pub(crate) fn query(sql: impl Into<String>) -> Query {
    (sql.into(), Vec::new())
}

/// Reads on a connection of the dialog's own.
pub(crate) fn read(
    session: &Session,
    reg: Registration,
    queries: Vec<Query>,
) -> oneshot::Receiver<Result<Vec<Vec<Row>>, String>> {
    session.run(move |conn| {
        session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))?;
        let conn = conn.as_ref().expect("connected above");
        queries
            .iter()
            .map(|(sql, params)| {
                let params: Vec<&str> = params.iter().map(String::as_str).collect();
                conn.query(sql, &params)
                    .map(|table| table.rows)
                    .map_err(|err| error_text(&err.to_string()))
            })
            .collect()
    })
}

/// Runs `statements`, each message to `heard`, until `stop` is set; as
/// updates with `update`. What fails in a statement's rows is told once
/// all ran.
fn execute(
    session: &Session,
    reg: Registration,
    statements: Vec<String>,
    update: bool,
    stop: Arc<AtomicBool>,
    heard: mpsc::UnboundedSender<Heard>,
    admin: &'static dyn Admin,
) -> oneshot::Receiver<Result<(), String>> {
    session.run(move |conn| {
        session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))?;
        let conn = conn.as_ref().expect("connected above");
        let stepped = admin.stepped() && statements.len() > 1;
        let mut failed = Vec::new();
        for (ix, sql) in statements.iter().enumerate() {
            if stop.load(Ordering::Acquire) {
                return Err("Stopped.".into());
            }
            if stepped {
                let percent = (ix * 100 / statements.len()) as u8;
                let _ = heard.unbounded_send(Heard::Percent(percent));
                let _ = heard.unbounded_send(Heard::Said(sql.clone()));
            }
            if update {
                conn.execute_update(sql)
                    .map_err(|err| error_text(&err.to_string()))?;
                continue;
            }
            let results = conn
                .execute_stoppable(
                    sql,
                    None,
                    |message| {
                        if let Some(percent) = admin.progress(&message) {
                            let _ = heard.unbounded_send(Heard::Percent(percent));
                        }
                        let _ = heard.unbounded_send(Heard::Said(message));
                    },
                    &stop,
                )
                .map_err(|err| error_text(&err.to_string()))?;
            for result in results {
                match result {
                    wds_jdbc::StatementResult::Error(message) => {
                        return Err(error_text(&message.message));
                    }
                    wds_jdbc::StatementResult::Rows(table) => {
                        failed.extend(admin.failed(&table.rows));
                    }
                    _ => {}
                }
            }
        }
        match failed.is_empty() {
            true => Ok(()),
            false => Err(failed.join("\n")),
        }
    })
}

/// A task running: its progress and how to stop it.
#[derive(Default)]
pub(crate) struct Run {
    running: bool,
    progress: Option<u8>,
    status: Option<String>,
    stop: Arc<AtomicBool>,
}

pub(crate) trait Task: Render + Sized + 'static {
    fn place(&self) -> &Place;
    fn session(&self) -> &Session;
    fn run(&self) -> &Run;
    fn run_mut(&mut self) -> &mut Run;
}

/// Starts `statements` on the dialog's connection, its progress shown;
/// once they ran, closes the dialog, tells `told` and does `after`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start<T: Task>(
    this: &mut T,
    title: &'static str,
    statements: Vec<String>,
    update: bool,
    told: String,
    window: &mut Window,
    cx: &mut Context<T>,
    after: impl FnOnce(&Place, &mut Window, &mut App) + 'static,
) {
    let session = this.session().clone();
    let (reg, admin) = (this.place().reg.clone(), this.place().admin());
    launch(this, title, told, window, cx, after, move |stop, heard| {
        execute(&session, reg, statements, update, stop, heard, admin)
    });
}

/// Starts `job`, given the stop flag and where it tells its progress, its
/// progress shown; once it ran, closes the dialog, tells `told` and does
/// `after`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn launch<T: Task>(
    this: &mut T,
    title: &'static str,
    told: String,
    window: &mut Window,
    cx: &mut Context<T>,
    after: impl FnOnce(&Place, &mut Window, &mut App) + 'static,
    job: impl FnOnce(
        Arc<AtomicBool>,
        mpsc::UnboundedSender<Heard>,
    ) -> oneshot::Receiver<Result<(), String>>,
) {
    let stop = Arc::new(AtomicBool::new(false));
    *this.run_mut() = Run {
        running: true,
        progress: None,
        status: None,
        stop: stop.clone(),
    };
    cx.notify();
    let place = this.place().clone();
    let (heard, mut messages) = mpsc::unbounded();
    let done = job(stop.clone(), heard);
    cx.spawn_in(window, async move |this, cx| {
        while let Some(heard) = messages.next().await {
            let _ = this.update(cx, |this, cx| {
                match heard {
                    Heard::Percent(percent) => this.run_mut().progress = Some(percent),
                    Heard::Said(said) => this.run_mut().status = Some(said),
                }
                cx.notify();
            });
        }
        let result = done
            .await
            .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
        let stopped = stop.load(Ordering::Acquire);
        let _ = this.update(cx, |this, cx| {
            this.run_mut().running = false;
            cx.notify();
        });
        let _ = cx.update(|window, cx| match result {
            Ok(()) => {
                dialog_window::close(window, cx);
                let main = place.main;
                main.run(cx, move |window, cx| {
                    window.push_notification(Notification::success(told), cx);
                    after(&place, window, cx);
                });
            }
            Err(_) if stopped => {
                window.push_notification(Notification::info("Stopped."), cx);
            }
            Err(err) => Message::error(title, err).show(window, cx),
        });
    })
    .detach();
}

/// `build`'s task view in a dialog, its own window where dialogs are.
pub(crate) fn show<V: Render>(
    title: String,
    window: &mut Window,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) {
    let build = move |_, window: &mut Window, cx: &mut App| build(window, cx);
    let size = size(px(WIDTH), px(440.));
    dialog_window::show(title, size, window, cx, build, |_, _, _| false);
}

/// Progress, or what a running task said last.
pub(crate) fn progress_row(run: &Run, cx: &App) -> Option<AnyElement> {
    run.running.then(|| {
        v_flex()
            .gap_1()
            .child(
                Progress::new("task-progress")
                    .value(run.progress.map_or(0., f32::from))
                    .loading(run.progress.is_none()),
            )
            .children(run.status.clone().map(|status| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(status)
            }))
            .into_any_element()
    })
}

/// Script on the left; the task's own button and Cancel, or Stop while it
/// runs, on the right.
pub(crate) fn footer<T: Task>(
    this: &T,
    ok: &'static str,
    ok_enabled: bool,
    script: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
    run: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) -> impl IntoElement {
    let running = this.run().running;
    line_over(gpui_look::dialogs::footer(cx), px(12.), cx)
        .child(
            Button::new("task-script")
                .outline()
                .label("Script")
                .disabled(running)
                .on_click(cx.listener(move |this, _, window, cx| script(this, window, cx))),
        )
        .child(div().flex_1())
        .children(ok_cancel(
            Button::new("task-ok")
                .primary()
                .label(ok)
                .disabled(running || !ok_enabled)
                .on_click(cx.listener(move |this, _, window, cx| run(this, window, cx))),
            match running {
                true => Button::new("task-stop")
                    .outline()
                    .label("Stop")
                    .min_w(px(80.))
                    .on_click(cx.listener(|this: &mut T, _, _, cx| {
                        this.run().stop.store(true, Ordering::Release);
                        cx.notify();
                    })),
                false => Button::new("task-cancel")
                    .outline()
                    .label("Cancel")
                    .min_w(px(80.))
                    .on_click(|_, window, cx| dialog_window::close(window, cx)),
            },
        ))
}

pub(crate) fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// `1 234.5 MB`.
fn megabytes(value: f64) -> String {
    format!("{value:.2} MB")
}

// Take Offline and Bring Online.

pub fn take_offline(place: Place, window: &mut Window, cx: &mut App) {
    let session = Session::new();
    let sessions = (
        place.admin().sessions().to_owned(),
        vec![place.database.clone()],
    );
    let read = read(&session, place.reg.clone(), vec![sessions]);
    window
        .spawn(cx, async move |cx| {
            let others = match read.await {
                Ok(Ok(rows)) => rows[0]
                    .first()
                    .and_then(|row| row.first().cloned().flatten())
                    .and_then(|count| count.parse::<u32>().ok())
                    .unwrap_or(0),
                Ok(Err(err)) => {
                    let _ = cx
                        .update(|window, cx| Message::error("Take Offline", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let _ = cx.update(|window, cx| {
                let title = format!("Take {} Offline", place.database);
                show(title, window, cx, move |_, cx| {
                    cx.new(|_| OfflineDialog {
                        place,
                        session,
                        others,
                        close: false,
                        run: Run::default(),
                    })
                });
            });
        })
        .detach();
}

struct OfflineDialog {
    place: Place,
    session: Session,
    others: u32,
    close: bool,
    run: Run,
}

impl Task for OfflineDialog {
    fn place(&self) -> &Place {
        &self.place
    }
    fn session(&self) -> &Session {
        &self.session
    }
    fn run(&self) -> &Run {
        &self.run
    }
    fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }
}

impl OfflineDialog {
    fn statements(&self, cx: &App) -> Vec<String> {
        let place = &self.place;
        place
            .admin()
            .take_offline(&place.database, self.close, place.quote(cx))
    }

    fn take_offline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let statements = self.statements(cx);
        let told = format!("{} is offline.", self.place.database);
        let closing = self.place.closing(cx);
        let this = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                closing.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    start(
                        this,
                        "Take Offline",
                        statements,
                        false,
                        told,
                        window,
                        cx,
                        |place, _, cx| place.reload(cx),
                    )
                });
            })
            .detach();
    }
}

impl Render for OfflineDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let others = match self.others {
            0 => "No one else is connected to it.".to_owned(),
            1 => "1 other session is connected to it.".to_owned(),
            n => format!("{n} other sessions are connected to it."),
        };
        v_flex()
            .w_full()
            .gap_3()
            .child(div().text_sm().child(format!(
                "{} will be offline: no one can use it until it is brought online.",
                self.place.database
            )))
            .child(muted(others, cx))
            .child(
                Checkbox::new("offline-close")
                    .label("Close existing connections, rolling back their work")
                    .checked(self.close)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.close = *checked;
                        cx.notify();
                    })),
            )
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Take Offline",
                true,
                |this, window, cx| {
                    let statements = this.statements(cx);
                    this.place.script(&statements, window, cx)
                },
                |this, window, cx| this.take_offline(window, cx),
                cx,
            ))
    }
}

pub fn bring_online(place: Place, window: &mut Window, cx: &mut App) {
    let statements = place.admin().bring_online(&place.database, place.quote(cx));
    let session = Session::new();
    let (heard, _) = mpsc::unbounded();
    let done = execute(
        &session,
        place.reg.clone(),
        statements,
        false,
        Arc::default(),
        heard,
        place.admin(),
    );
    window
        .spawn(cx, async move |cx| {
            let result = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            drop(session);
            let _ = cx.update(|window, cx| match result {
                Ok(()) => {
                    let told = format!("{} is online.", place.database);
                    window.push_notification(Notification::success(told), cx);
                    place.reload(cx);
                }
                Err(err) => Message::error("Bring Online", err).show(window, cx),
            });
        })
        .detach();
}

// Shrink Database.

pub fn shrink_database(place: Place, window: &mut Window, cx: &mut App) {
    let session = Session::new();
    let files = place.admin().files();
    let read = (!files.is_empty()).then(|| read(&session, place.own.clone(), vec![query(files)]));
    window
        .spawn(cx, async move |cx| {
            let files = match read {
                Some(read) => match read.await {
                    Ok(Ok(rows)) => Some(admin::database_files(&rows[0])),
                    Ok(Err(err)) => {
                        let _ =
                            cx.update(|window, cx| Message::error("Shrink", err).show(window, cx));
                        return;
                    }
                    Err(_) => return,
                },
                None => None,
            };
            let _ = cx.update(|window, cx| {
                let title = format!("Shrink Database {}", place.database);
                show(title, window, cx, move |window, cx| {
                    let free = cx.new(|cx| InputState::new(window, cx).default_value("0"));
                    let place = Place {
                        reg: place.own.clone(),
                        ..place
                    };
                    cx.new(|_| ShrinkDialog {
                        place,
                        session,
                        files,
                        reorganize: false,
                        free,
                        run: Run::default(),
                    })
                });
            });
        })
        .detach();
}

struct ShrinkDialog {
    place: Place,
    session: Session,
    files: Option<Vec<DatabaseFile>>,
    reorganize: bool,
    /// The free space left in percent, reorganizing.
    free: Entity<InputState>,
    run: Run,
}

impl Task for ShrinkDialog {
    fn place(&self) -> &Place {
        &self.place
    }
    fn session(&self) -> &Session {
        &self.session
    }
    fn run(&self) -> &Run {
        &self.run
    }
    fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }
}

impl ShrinkDialog {
    fn statements(&self, cx: &App) -> Vec<String> {
        let percent = self.free.read(cx).value().trim().parse::<u8>().unwrap_or(0);
        let place = &self.place;
        place.admin().shrink_database(
            &place.database,
            self.reorganize.then_some(percent),
            self.files.as_deref().unwrap_or_default(),
            place.quote(cx),
        )
    }
}

/// What a dialect's shrink does, where it is not SQL Server's.
fn shrink_note(dialect: Dialect) -> &'static str {
    match dialect {
        Dialect::Sqlite => "VACUUM rebuilds the database file, giving its free pages back.",
        Dialect::Postgres => {
            "VACUUM FULL rewrites every table of the database, giving their free space back. Each table is locked while it is rewritten."
        }
        Dialect::MySql | Dialect::MariaDb => {
            "OPTIMIZE TABLE rebuilds each table of the database, giving its free space back; the free space shown is the server's estimate. InnoDB tables stay in use while they are rebuilt, MyISAM ones are locked, and each rebuild needs free disk space about the table's size."
        }
        _ => {
            "Shrinking moves pages about and fragments indexes: it suits a one-off clean-up after a large delete, not a routine."
        }
    }
}

impl Render for ShrinkDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tasks = self.place.admin().tasks();
        let space = self.files.as_ref().map(|files| {
            let size: f64 = files.iter().map(|f| f.megabytes).sum();
            let used: f64 = files.iter().map(|f| f.used_megabytes).sum();
            let free = (size - used).max(0.);
            let percent = if size > 0. { free / size * 100. } else { 0. };
            v_flex()
                .gap_1()
                .child(field(
                    "Allocated space",
                    div().text_sm().child(megabytes(size)),
                ))
                .child(field(
                    "Free space",
                    div()
                        .text_sm()
                        .child(format!("{} ({percent:.0} %)", megabytes(free))),
                ))
        });
        v_flex()
            .w_full()
            .gap_3()
            .child(field(
                "Database",
                div().text_sm().child(self.place.database.clone()),
            ))
            .children(space)
            .when(tasks.reorganize, |el| {
                el.child(
                    Checkbox::new("shrink-reorganize")
                        .label("Reorganize files before releasing unused space")
                        .checked(self.reorganize)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.reorganize = *checked;
                            cx.notify();
                        })),
                )
                .child(field(
                    "Free space left (%)",
                    div()
                        .w(px(140.))
                        .child(NumberInput::new(&self.free).disabled(!self.reorganize)),
                ))
            })
            .child(muted(shrink_note(self.place.dialect), cx))
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Shrink",
                true,
                |this, window, cx| {
                    let statements = this.statements(cx);
                    this.place.script(&statements, window, cx)
                },
                |this, window, cx| {
                    let statements = this.statements(cx);
                    let told = format!("Shrank {}.", this.place.database);
                    start(
                        this,
                        "Shrink",
                        statements,
                        false,
                        told,
                        window,
                        cx,
                        |_, _, _| {},
                    )
                },
                cx,
            ))
    }
}

// Shrink File.

pub fn shrink_files(place: Place, window: &mut Window, cx: &mut App) {
    let session = Session::new();
    let read = read(
        &session,
        place.own.clone(),
        vec![query(place.admin().files())],
    );
    window
        .spawn(cx, async move |cx| {
            let files = match read.await {
                Ok(Ok(rows)) => admin::database_files(&rows[0]),
                Ok(Err(err)) => {
                    let _ =
                        cx.update(|window, cx| Message::error("Shrink File", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let _ = cx.update(|window, cx| {
                let title = format!("Shrink File of {}", place.database);
                show(title, window, cx, move |window, cx| {
                    let names: Vec<SharedString> =
                        files.iter().map(|f| f.name.clone().into()).collect();
                    let file =
                        cx.new(|cx| SelectState::new(names, Some(IndexPath::new(0)), window, cx));
                    let target = cx.new(|cx| InputState::new(window, cx));
                    let place = Place {
                        reg: place.own.clone(),
                        ..place
                    };
                    cx.new(|cx| {
                        let picked = cx.subscribe_in(
                            &file,
                            window,
                            |this: &mut ShrinkFileDialog, _, event, window, cx| {
                                if let SelectEvent::Confirm(Some(name)) = event {
                                    this.pick(name, window, cx);
                                }
                            },
                        );
                        let mut dialog = ShrinkFileDialog {
                            place,
                            session,
                            files,
                            file,
                            chosen: 0,
                            how: 0,
                            target,
                            run: Run::default(),
                            _picked: picked,
                        };
                        let first = dialog
                            .files
                            .first()
                            .map(|f| SharedString::from(f.name.clone()));
                        if let Some(first) = first {
                            dialog.pick(&first, window, cx);
                        }
                        dialog
                    })
                });
            });
        })
        .detach();
}

struct ShrinkFileDialog {
    place: Place,
    session: Session,
    files: Vec<DatabaseFile>,
    file: Entity<SelectState<Vec<SharedString>>>,
    chosen: usize,
    /// Release, reorganize to a size, or empty.
    how: usize,
    /// The size to shrink to, in megabytes.
    target: Entity<InputState>,
    run: Run,
    _picked: Subscription,
}

impl Task for ShrinkFileDialog {
    fn place(&self) -> &Place {
        &self.place
    }
    fn session(&self) -> &Session {
        &self.session
    }
    fn run(&self) -> &Run {
        &self.run
    }
    fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }
}

impl ShrinkFileDialog {
    fn pick(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.files.iter().position(|f| f.name == name) else {
            return;
        };
        self.chosen = ix;
        let used = self.files[ix].used_megabytes.ceil() as u64;
        self.target.update(cx, |input, cx| {
            input.set_value(used.to_string(), window, cx)
        });
        if self.files[ix].log && self.how == 2 {
            self.how = 0;
        }
        cx.notify();
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let file = &self.files[self.chosen];
        let how = match self.how {
            1 => FileShrink::Reorganize(
                self.target
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .unwrap_or(file.used_megabytes.ceil() as u64),
            ),
            2 => FileShrink::Empty,
            _ => FileShrink::Release,
        };
        self.place.admin().shrink_file(&file.name, how)
    }
}

impl Render for ShrinkFileDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let file = &self.files[self.chosen];
        let free = (file.megabytes - file.used_megabytes).max(0.);
        let percent = if file.megabytes > 0. {
            free / file.megabytes * 100.
        } else {
            0.
        };
        let kind = if file.log { "Log" } else { "Data" };
        let filegroup = if file.filegroup.is_empty() {
            "—".to_owned()
        } else {
            file.filegroup.clone()
        };
        let minimum = format!(
            "Shrink file to (MB; at least {:.0})",
            file.used_megabytes.ceil()
        );
        let log = file.log;
        v_flex()
            .w_full()
            .gap_2()
            .child(field("File", Select::new(&self.file).small()))
            .child(field("Type", div().text_sm().child(kind)))
            .child(field("Filegroup", div().text_sm().child(filegroup)))
            .child(field("Path", div().text_sm().child(file.path.clone())))
            .child(field(
                "Allocated space",
                div().text_sm().child(megabytes(file.megabytes)),
            ))
            .child(field(
                "Free space",
                div()
                    .text_sm()
                    .child(format!("{} ({percent:.0} %)", megabytes(free))),
            ))
            .child(section("Shrink action", cx))
            .child(
                RadioGroup::vertical("shrink-how")
                    .child(Radio::new("shrink-release").label("Release unused space"))
                    .child(
                        Radio::new("shrink-reorganize")
                            .label("Reorganize pages before releasing unused space"),
                    )
                    .child(
                        Radio::new("shrink-empty")
                            .label("Empty the file, moving its data to the filegroup's other files")
                            .disabled(log),
                    )
                    .selected_index(Some(self.how))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.how = *ix;
                        cx.notify();
                    })),
            )
            .child(field(
                minimum,
                div()
                    .w(px(140.))
                    .child(NumberInput::new(&self.target).disabled(self.how != 1)),
            ))
            .child(muted(shrink_note(self.place.dialect), cx))
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Shrink",
                true,
                |this, window, cx| {
                    let statements = this.statements(cx);
                    this.place.script(&statements, window, cx)
                },
                |this, window, cx| {
                    let statements = this.statements(cx);
                    let told = format!("Shrank {}.", this.files[this.chosen].name);
                    start(
                        this,
                        "Shrink File",
                        statements,
                        false,
                        told,
                        window,
                        cx,
                        |_, _, _| {},
                    )
                },
                cx,
            ))
    }
}

// Back Up.

pub fn backup(place: Place, window: &mut Window, cx: &mut App) {
    let admin = place.admin();
    if let Some(client) = admin.client() {
        return dump_dialog::backup(place, client, window, cx);
    }
    if admin.exports() {
        return pump_dialog::backup(place, window, cx);
    }
    let session = Session::new();
    let mut queries = Vec::new();
    let local = admin.backup_files() == Files::Local;
    if !local {
        queries.push(query(admin.folders()));
        if let Some(model) = admin.recovery_model() {
            queries.push((model.to_owned(), vec![place.database.clone()]));
        }
    }
    let read = read(&session, place.reg.clone(), queries);
    window
        .spawn(cx, async move |cx| {
            let rows = match read.await {
                Ok(Ok(rows)) => rows,
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error("Back Up", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let text = |set: usize, column: usize| {
                rows.get(set)
                    .and_then(|rows| rows.first())
                    .and_then(|row| row.get(column).cloned().flatten())
                    .unwrap_or_default()
            };
            let folder = match local {
                true => PathBuf::from(&place.own.database)
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                false => text(0, 0),
            };
            let logs = !local && !text(1, 0).eq_ignore_ascii_case("SIMPLE") && rows.len() > 1;
            let _ = cx.update(|window, cx| {
                let title = format!("Back Up {}", place.database);
                show(title, window, cx, move |window, cx| {
                    let name = match local {
                        true => {
                            let stem = PathBuf::from(&place.own.database)
                                .file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| place.database.clone());
                            let day = chrono::Local::now().format("%Y%m%d");
                            format!("{stem}-backup-{day}.db")
                        }
                        false => format!("{}.bak", place.database),
                    };
                    let path = admin::join(&folder, &name);
                    let path = cx.new(|cx| InputState::new(window, cx).default_value(path));
                    let mut kinds: Vec<SharedString> = vec!["Full".into()];
                    if !local {
                        kinds.push("Differential".into());
                        if logs {
                            kinds.push("Transaction Log".into());
                        }
                    }
                    let kind =
                        cx.new(|cx| SelectState::new(kinds, Some(IndexPath::new(0)), window, cx));
                    cx.new(|_| BackupDialog {
                        place,
                        session,
                        local,
                        kind,
                        path,
                        copy_only: false,
                        overwrite: false,
                        verify: true,
                        checksum: false,
                        compress: false,
                        run: Run::default(),
                    })
                });
            });
        })
        .detach();
}

struct BackupDialog {
    place: Place,
    session: Session,
    local: bool,
    kind: Entity<SelectState<Vec<SharedString>>>,
    path: Entity<InputState>,
    copy_only: bool,
    overwrite: bool,
    verify: bool,
    checksum: bool,
    compress: bool,
    run: Run,
}

impl Task for BackupDialog {
    fn place(&self) -> &Place {
        &self.place
    }
    fn session(&self) -> &Session {
        &self.session
    }
    fn run(&self) -> &Run {
        &self.run
    }
    fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }
}

impl BackupDialog {
    fn backup(&self, cx: &App) -> Backup {
        let kind = match self.kind.read(cx).selected_value().map(|v| v.as_ref()) {
            Some("Differential") => BackupKind::Differential,
            Some("Transaction Log") => BackupKind::Log,
            _ => BackupKind::Full,
        };
        Backup {
            database: self.place.database.clone(),
            kind,
            path: self.path.read(cx).value().trim().to_owned(),
            copy_only: self.copy_only,
            overwrite: self.overwrite,
            compress: self.compress,
            checksum: self.checksum,
            verify: self.verify,
        }
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let place = &self.place;
        place.admin().backup(&self.backup(cx), place.quote(cx))
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.read(cx).value().to_string();
        let input = self.path.clone();
        if self.local {
            let folder = PathBuf::from(&path)
                .parent()
                .map(PathBuf::from)
                .filter(|folder| folder.is_dir())
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| PathBuf::from("."));
            let name = PathBuf::from(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            let picked = cx.prompt_for_new_path(&folder, name.as_deref());
            cx.spawn_in(window, async move |_, cx| {
                if let Ok(Ok(Some(picked))) = picked.await {
                    let _ = input.update_in(cx, |input, window, cx| {
                        input.set_value(picked.display().to_string(), window, cx)
                    });
                }
            })
            .detach();
            return;
        }
        let place = self.place.clone();
        let session = self.session.clone();
        ServerFiles::open(
            place,
            session,
            path,
            true,
            window,
            cx,
            move |picked, window, cx| {
                input.update(cx, |input, cx| input.set_value(picked, window, cx));
            },
        );
    }

    fn back_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backup = self.backup(cx);
        if backup.path.is_empty() {
            return Message::error("Back Up", "Type where the backup goes.").show(window, cx);
        }
        // VACUUM INTO writes only a file that is not there.
        if self.local && PathBuf::from(&backup.path).exists() {
            let path = backup.path.clone();
            let this = cx.entity().downgrade();
            let question = format!("{path} is there already. Replace it?");
            return Message::question("Back Up", question).ask(
                window,
                cx,
                move |answer, window, cx| {
                    if answer != Some(0) {
                        return;
                    }
                    if let Err(err) = std::fs::remove_file(&path) {
                        let text = format!("{path} could not be replaced: {err}");
                        return Message::error("Back Up", text).show(window, cx);
                    }
                    let _ = this.update(cx, |this, cx| this.run_backup(window, cx));
                },
            );
        }
        self.run_backup(window, cx);
    }

    fn run_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backup = self.backup(cx);
        let statements = self.statements(cx);
        let told = format!("Backed up {} to {}.", backup.database, backup.path);
        start(
            self,
            "Back Up",
            statements,
            false,
            told,
            window,
            cx,
            |_, _, _| {},
        );
    }
}

impl Render for BackupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let server = !self.local;
        let destination = match self.local {
            true => "Back up to a file of this computer:",
            false => "Back up to a file on the server, as the server sees its disks:",
        };
        v_flex()
            .w_full()
            .gap_2()
            .child(field(
                "Database",
                div().text_sm().child(self.place.database.clone()),
            ))
            .when(server, |el| {
                el.child(field("Backup type", Select::new(&self.kind).small()))
                    .child(
                        Checkbox::new("backup-copy-only")
                            .label("Copy-only backup, which leaves the backup chain as it is")
                            .checked(self.copy_only)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.copy_only = *checked;
                                cx.notify();
                            })),
                    )
            })
            .child(section("Destination", cx))
            .child(muted(destination, cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.path).small()))
                    .child(
                        Button::new("backup-browse")
                            .outline()
                            .small()
                            .label("…")
                            .tooltip("Browse")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .when(server, |el| {
                el.child(section("Options", cx))
                    .child(
                        Checkbox::new("backup-overwrite")
                            .label(
                                "Overwrite the backups the file holds, rather than adding to them",
                            )
                            .checked(self.overwrite)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.overwrite = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("backup-verify")
                            .label("Verify the backup when finished")
                            .checked(self.verify)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.verify = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("backup-checksum")
                            .label("Perform checksum before writing to media")
                            .checked(self.checksum)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.checksum = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("backup-compress")
                            .label("Compress the backup")
                            .checked(self.compress)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.compress = *checked;
                                cx.notify();
                            })),
                    )
            })
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Back Up",
                true,
                |this, window, cx| {
                    let statements = this.statements(cx);
                    this.place.script(&statements, window, cx)
                },
                |this, window, cx| this.back_up(window, cx),
                cx,
            ))
    }
}

// Restore.

pub fn restore(place: Place, window: &mut Window, cx: &mut App) {
    let admin = place.admin();
    if let Some(client) = admin.client() {
        return dump_dialog::restore(place, client, window, cx);
    }
    if admin.exports() {
        return pump_dialog::restore(place, window, cx);
    }
    let session = Session::new();
    let local = admin.backup_files() == Files::Local;
    let queries = match local {
        true => Vec::new(),
        false => vec![query(admin.folders())],
    };
    let read = read(&session, place.reg.clone(), queries);
    window
        .spawn(cx, async move |cx| {
            let rows = match read.await {
                Ok(Ok(rows)) => rows,
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error("Restore", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let folder = |column: usize| {
                rows.first()
                    .and_then(|rows| rows.first())
                    .and_then(|row| row.get(column).cloned().flatten())
                    .unwrap_or_default()
            };
            let folders = [folder(0), folder(1), folder(2)];
            let _ = cx.update(|window, cx| {
                let title = match place.database.as_str() {
                    "" => "Restore Database".to_owned(),
                    database => format!("Restore {database}"),
                };
                show(title, window, cx, move |window, cx| {
                    let source = match (local, place.database.is_empty()) {
                        (true, _) => String::new(),
                        (false, true) => admin::join(&folders[0], ""),
                        (false, false) => {
                            admin::join(&folders[0], &format!("{}.bak", place.database))
                        }
                    };
                    let source = cx.new(|cx| InputState::new(window, cx).default_value(source));
                    let target = cx.new(|cx| {
                        InputState::new(window, cx).default_value(place.database.clone())
                    });
                    cx.new(|cx| {
                        let renamed = cx.subscribe_in(
                            &target,
                            window,
                            |this: &mut RestoreDialog, _, event, window, cx| {
                                if let InputEvent::Change = event {
                                    this.relocate(window, cx);
                                }
                            },
                        );
                        RestoreDialog {
                            place,
                            session,
                            local,
                            folders,
                            source,
                            target,
                            sets: Vec::new(),
                            set: None,
                            files: Vec::new(),
                            moves: Vec::new(),
                            replace: false,
                            close: true,
                            recovery: true,
                            reading: false,
                            run: Run::default(),
                            _renamed: renamed,
                        }
                    })
                });
            });
        })
        .detach();
}

struct RestoreDialog {
    place: Place,
    session: Session,
    local: bool,
    /// The server's folders for backups, data and logs.
    folders: [String; 3],
    source: Entity<InputState>,
    target: Entity<InputState>,
    sets: Vec<BackupSet>,
    set: Option<usize>,
    files: Vec<BackupFile>,
    /// Where each file goes.
    moves: Vec<Entity<InputState>>,
    replace: bool,
    close: bool,
    recovery: bool,
    reading: bool,
    run: Run,
    _renamed: Subscription,
}

impl Task for RestoreDialog {
    fn place(&self) -> &Place {
        &self.place
    }
    fn session(&self) -> &Session {
        &self.session
    }
    fn run(&self) -> &Run {
        &self.run
    }
    fn run_mut(&mut self) -> &mut Run {
        &mut self.run
    }
}

impl RestoreDialog {
    fn target(&self, cx: &App) -> String {
        self.target.read(cx).value().trim().to_owned()
    }

    /// Reads the backup sets the file holds, and the files of the last one.
    fn read_sets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.source.read(cx).value().trim().to_owned();
        if path.is_empty() || self.local {
            return;
        }
        self.reading = true;
        cx.notify();
        let admin = self.place.admin();
        let read = read(
            &self.session,
            self.place.reg.clone(),
            vec![query(admin.backup_sets(&path))],
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = read
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = false;
                match result {
                    Ok(rows) => {
                        this.sets = admin.read_backup_sets(&rows[0]);
                        let last = this.sets.len().checked_sub(1);
                        if let Some(ix) = last {
                            this.pick_set(ix, window, cx);
                        }
                    }
                    Err(err) => {
                        this.sets.clear();
                        this.files.clear();
                        this.moves.clear();
                        Message::error("Restore", err).show(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_set(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set = Some(ix);
        let Some(set) = self.sets.get(ix).cloned() else {
            return;
        };
        if self.target(cx).is_empty() {
            self.target.update(cx, |input, cx| {
                input.set_value(set.database.clone(), window, cx)
            });
        }
        let path = self.source.read(cx).value().trim().to_owned();
        let admin = self.place.admin();
        let read = read(
            &self.session,
            self.place.reg.clone(),
            vec![query(admin.backup_set_files(&path, set.position))],
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = read
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(rows) => {
                    this.files = admin.read_backup_set_files(&rows[0]);
                    this.moves = this
                        .files
                        .iter()
                        .map(|_| cx.new(|cx| InputState::new(window, cx)))
                        .collect();
                    this.relocate(window, cx);
                }
                Err(err) => Message::error("Restore", err).show(window, cx),
            });
        })
        .detach();
    }

    /// The files where the database backed up had them, or, restored under
    /// another name, renamed after it.
    fn relocate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target(cx);
        let Some(set) = self.set.and_then(|ix| self.sets.get(ix)) else {
            return;
        };
        let places: Vec<String> = match target == set.database {
            true => self.files.iter().map(|f| f.physical.clone()).collect(),
            false => admin::relocated(&self.files, &target, &self.folders[1], &self.folders[2])
                .into_iter()
                .map(|(_, path)| path)
                .collect(),
        };
        for (input, place) in self.moves.iter().zip(places) {
            input.update(cx, |input, cx| input.set_value(place, window, cx));
        }
        cx.notify();
    }

    fn restore(&self, cx: &App) -> Restore {
        let position = self
            .set
            .and_then(|ix| self.sets.get(ix))
            .map_or(1, |set| set.position);
        Restore {
            database: self.target(cx),
            path: self.source.read(cx).value().trim().to_owned(),
            position,
            files: self
                .files
                .iter()
                .zip(&self.moves)
                .map(|(file, input)| {
                    (
                        file.logical.clone(),
                        input.read(cx).value().trim().to_owned(),
                    )
                })
                .collect(),
            replace: self.replace,
            recovery: self.recovery,
            close_connections: self.close,
        }
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let place = &self.place;
        place.admin().restore(&self.restore(cx), place.quote(cx))
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.source.read(cx).value().to_string();
        let input = self.source.clone();
        if self.local {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Restore".into()),
            });
            cx.spawn_in(window, async move |_, cx| {
                if let Ok(Ok(Some(paths))) = picked.await
                    && let Some(picked) = paths.into_iter().next()
                {
                    let _ = input.update_in(cx, |input, window, cx| {
                        input.set_value(picked.display().to_string(), window, cx)
                    });
                }
            })
            .detach();
            return;
        }
        let this = cx.entity().downgrade();
        let (place, session) = (self.place.clone(), self.session.clone());
        ServerFiles::open(
            place,
            session,
            path,
            false,
            window,
            cx,
            move |picked, window, cx| {
                input.update(cx, |input, cx| input.set_value(picked, window, cx));
                let _ = this.update(cx, |this, cx| this.read_sets(window, cx));
            },
        );
    }

    fn start_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let restore = self.restore(cx);
        if restore.database.is_empty() || restore.path.is_empty() {
            let text = "Pick the backup and type the database it restores to.";
            return Message::error("Restore", text).show(window, cx);
        }
        if !self.local && self.set.is_none() {
            return Message::error("Restore", "Read the backup and pick a backup set.")
                .show(window, cx);
        }
        let statements = self.statements(cx);
        let told = format!("Restored {} from {}.", restore.database, restore.path);
        // What is restored over loses the tree's connection first.
        let mut place = self.place.clone();
        place.database = restore.database.clone();
        let closing = place.closing(cx);
        let local = self.local;
        let this = cx.entity().downgrade();
        let run = move |window: &mut Window, cx: &mut App| {
            window
                .spawn(cx, async move |cx| {
                    closing.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        start(
                            this,
                            "Restore",
                            statements,
                            local,
                            told,
                            window,
                            cx,
                            |place, _, cx| place.reload(cx),
                        )
                    });
                })
                .detach();
        };
        if local {
            let question = format!(
                "Replace everything in {} with {}? This cannot be undone.",
                restore.database, restore.path
            );
            return Message::question("Restore", question).ask(
                window,
                cx,
                move |answer, window, cx| {
                    if answer == Some(0) {
                        run(window, cx);
                    }
                },
            );
        }
        run(window, cx);
    }
}

impl Render for RestoreDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let sets = self.sets.iter().enumerate().map(|(ix, set)| {
            ListItem::new(("restore-set", ix))
                .selected(self.set == Some(ix))
                .on_click(cx.listener(move |this, _, window, cx| this.pick_set(ix, window, cx)))
                .child(
                    h_flex()
                        .gap_3()
                        .text_sm()
                        .child(div().w(px(24.)).child(set.position.to_string()))
                        .child(div().w(px(110.)).child(set.kind.label()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_ellipsis()
                                .child(set.database.clone()),
                        )
                        .child(div().w(px(150.)).child(set.finished.clone()))
                        .child(div().w(px(70.)).child(size_text(set.bytes as usize))),
                )
        });
        let files = self.files.iter().zip(&self.moves).map(|(file, input)| {
            field(
                format!(
                    "{} ({})",
                    file.logical,
                    if file.log { "Log" } else { "Data" }
                ),
                Input::new(input).small(),
            )
        });
        let server = !self.local;
        let source = match self.local {
            true => "The backup file, on this computer:",
            false => "The backup file on the server, as the server sees its disks:",
        };
        v_flex()
            .w_full()
            .gap_2()
            .child(section("Source", cx))
            .child(muted(source, cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.source).small()))
                    .child(
                        Button::new("restore-browse")
                            .outline()
                            .small()
                            .label("…")
                            .tooltip("Browse")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    )
                    .when(server, |el| {
                        el.child(
                            Button::new("restore-read")
                                .outline()
                                .small()
                                .label("Read")
                                .loading(self.reading)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.read_sets(window, cx)),
                                ),
                        )
                    }),
            )
            .when(server, |el| {
                el.child(
                    div()
                        .h(px(110.))
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .child(
                            v_flex()
                                .id("restore-sets")
                                .size_full()
                                .p_1()
                                .overflow_y_scrollbar()
                                .children(sets),
                        ),
                )
            })
            .child(section("Destination", cx))
            .child(field("Database", Input::new(&self.target).small()))
            .when(server, |el| {
                el.children(files)
                    .child(section("Options", cx))
                    .child(
                        Checkbox::new("restore-replace")
                            .label("Overwrite the existing database")
                            .checked(self.replace)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.replace = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("restore-close")
                            .label("Close existing connections to it")
                            .checked(self.close)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.close = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        RadioGroup::vertical("restore-recovery")
                            .child(
                                Radio::new("restore-ready")
                                    .label("Leave the database ready to use (RECOVERY)"),
                            )
                            .child(Radio::new("restore-more").label(
                                "Leave it restoring, to restore more backups after (NORECOVERY)",
                            ))
                            .selected_index(Some(if self.recovery { 0 } else { 1 }))
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.recovery = *ix == 0;
                                cx.notify();
                            })),
                    )
            })
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Restore",
                true,
                |this, window, cx| {
                    let statements = this.statements(cx);
                    this.place.script(&statements, window, cx)
                },
                |this, window, cx| this.start_restore(window, cx),
                cx,
            ))
    }
}

// The server's folders, to pick a backup file from.

type Picked = Box<dyn FnOnce(String, &mut Window, &mut App)>;

pub(crate) struct ServerFiles {
    place: Place,
    session: Session,
    folder: Entity<InputState>,
    name: Entity<InputState>,
    entries: Vec<(String, bool)>,
    /// Picking where a backup goes: a new file's name may be typed.
    saving: bool,
    error: Option<String>,
    picked: Option<Picked>,
}

impl ServerFiles {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        place: Place,
        session: Session,
        path: String,
        saving: bool,
        window: &mut Window,
        cx: &mut App,
        picked: impl FnOnce(String, &mut Window, &mut App) + 'static,
    ) {
        let (folder, name) = match path.ends_with(['/', '\\']) || !path.contains(['/', '\\']) {
            true => (path.clone(), String::new()),
            false => {
                let folder = admin::parent(&path).to_owned();
                let name = path[folder.len()..]
                    .trim_start_matches(['/', '\\'])
                    .to_owned();
                (folder, name)
            }
        };
        // The opener's window takes the path, after this dialog closed.
        let main = Main::of(window);
        let picked: Picked =
            Box::new(move |path, _, cx| main.run(cx, move |window, cx| picked(path, window, cx)));
        let build = move |_, window: &mut Window, cx: &mut App| {
            let folder_input = cx.new(|cx| InputState::new(window, cx).default_value(folder));
            let name_input = cx.new(|cx| InputState::new(window, cx).default_value(name));
            cx.new(|cx| {
                let mut files = ServerFiles {
                    place,
                    session,
                    folder: folder_input,
                    name: name_input,
                    entries: Vec::new(),
                    saving,
                    error: None,
                    picked: Some(picked),
                };
                files.list(window, cx);
                files
            })
        };
        let size = size(px(WIDTH), px(460.));
        dialog_window::show("Server Files".into(), size, window, cx, build, |_, _, _| {
            false
        });
    }

    fn list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.folder.read(cx).value().trim().to_owned();
        let admin = self.place.admin();
        let read = read(
            &self.session,
            self.place.reg.clone(),
            vec![query(admin.folder(&folder))],
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = read
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(rows) => {
                        let mut entries = admin.read_folder(&rows[0]);
                        entries.sort_by_key(|(name, file)| (*file, name.to_lowercase()));
                        this.entries = entries;
                        this.error = None;
                    }
                    Err(err) => {
                        this.entries.clear();
                        this.error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn go(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        self.folder
            .update(cx, |input, cx| input.set_value(folder, window, cx));
        self.list(window, cx);
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.folder.read(cx).value().trim().to_owned();
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let path = admin::join(&folder, &name);
        if let Some(picked) = self.picked.take() {
            dialog_window::close(window, cx);
            picked(path, window, cx);
        }
    }
}

impl Render for ServerFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let rows = self.entries.iter().enumerate().map(|(ix, (name, file))| {
            let (label, name, file) = (name.clone(), name.clone(), *file);
            let icon = if file {
                AppIcon::File
            } else {
                AppIcon::FolderClosed
            };
            ListItem::new(("server-file", ix))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        if file {
                            this.name
                                .update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                            if event.click_count == 2 {
                                this.choose(window, cx);
                            }
                        } else if event.click_count == 2 {
                            let folder = this.folder.read(cx).value().to_string();
                            this.go(admin::join(&folder, &name), window, cx);
                        }
                    }),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .text_sm()
                        .child(Icon::new(icon).small().text_color(theme.muted_foreground))
                        .child(label),
                )
        });
        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.folder).small()))
                    .child(
                        Button::new("server-files-go")
                            .outline()
                            .small()
                            .label("Go")
                            .on_click(cx.listener(|this, _, window, cx| this.list(window, cx))),
                    )
                    .child(
                        Button::new("server-files-up")
                            .outline()
                            .small()
                            .icon(AppIcon::ArrowUp)
                            .tooltip("Up")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let folder = this.folder.read(cx).value().to_string();
                                let parent = admin::parent(&folder).to_owned();
                                if !parent.is_empty() {
                                    this.go(parent, window, cx);
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .h(px(280.))
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .child(match &self.error {
                        Some(err) => div()
                            .p_3()
                            .text_sm()
                            .text_color(theme.danger)
                            .child(err.clone())
                            .into_any_element(),
                        None => v_flex()
                            .id("server-files")
                            .size_full()
                            .p_1()
                            .overflow_y_scrollbar()
                            .children(rows)
                            .into_any_element(),
                    }),
            )
            .child(field("File name", Input::new(&self.name).small()))
            .child(
                line_over(gpui_look::dialogs::footer(cx), px(12.), cx).children(ok_cancel(
                    Button::new("server-files-ok")
                        .primary()
                        .label(if self.saving { "Save Here" } else { "Open" })
                        .min_w(px(80.))
                        .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
                    Button::new("server-files-cancel")
                        .outline()
                        .label("Cancel")
                        .min_w(px(80.))
                        .on_click(|_, window, cx| dialog_window::close(window, cx)),
                )),
            )
    }
}

/// A database's task, on the database selected in the tree, or the
/// schema where the dialect's tasks are a schema's; Restore and Attach
/// also on the folder listing them.
pub fn run_task(
    target: Option<TreeTarget>,
    task: fn(Place, &mut Window, &mut App),
    on_folder: bool,
    servers: &Entity<Connections>,
    workspace: WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    let schemas = target
        .as_ref()
        .and_then(|t| t.dialect())
        .and_then(|d| d.admin())
        .is_some_and(|admin| admin.exports());
    let place = match target.as_ref().map(|t| &t.node) {
        Some(Node::Database { db }) if !schemas => Some((db.clone(), db.clone())),
        Some(Node::Databases) if on_folder && !schemas => Some((String::new(), String::new())),
        Some(Node::Schema { db, schema }) if schemas => Some((schema.clone(), db.clone())),
        Some(Node::Folder {
            db,
            folder: wds_catalog::Folder::Schemas,
            ..
        }) if on_folder && schemas => Some((String::new(), db.clone())),
        _ => None,
    };
    let (Some(target), Some((database, db))) = (target, place) else {
        let text = match schemas {
            true => "Select a schema in the Servers panel first.",
            false => "Select a database in the Servers panel first.",
        };
        return window.push_notification(Notification::info(text), cx);
    };
    let Some(dialect) = target.dialect().filter(|d| d.admin().is_some()) else {
        return;
    };
    let Some(registered) = servers.read(cx).registration(&target.server).cloned() else {
        return;
    };
    let other = dialect
        .forms()
        .other_database(&registered.database, &database);
    // A schema's tasks run in its database.
    let own = if database.is_empty() || schemas {
        &other
    } else {
        &database
    };
    let regs = servers.update(cx, |servers, _| {
        (
            servers.registration_for(&target.server, &other),
            servers.registration_for(&target.server, own),
        )
    });
    let (Some(reg), Some(own)) = regs else {
        let text = format!(
            "Not connected to {}; expand it in the Servers panel first.",
            servers.read(cx).name(&target.server).unwrap_or_default()
        );
        return window.push_notification(Notification::info(text), cx);
    };
    let place = Place {
        server: target.server,
        database,
        db,
        dialect,
        reg,
        own,
        workspace,
        servers: servers.downgrade(),
        main: Main::of(window),
    };
    task(place, window, cx);
}
