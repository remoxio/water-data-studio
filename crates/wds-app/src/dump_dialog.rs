//! Back Up and Restore with a client's tools on this computer: pg_dump,
//! pg_restore and psql; mysqldump or mariadb-dump and their clients.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use futures::channel::{mpsc, oneshot};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{
    ActiveTheme, Disableable, IndexPath, Sizable, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use wds_catalog::admin::Client;
use wds_catalog::forms::NewDatabase;

use crate::client_tools::{self, Found, Heard};
use crate::db_admin::{self, Place, Run, Task, footer, launch, muted, progress_row, query, read};
use crate::dumps::{self, Content, Dump, Endpoint, Format, Load};
use crate::message::Message;
use crate::options::{self, Options};
use crate::options_dialog;
use crate::register_dialog::{field, section};
use crate::servers::Registration;
use crate::servers_panel::error_text;
use crate::session::{self, Session};

/// Where the last backup went.
const FOLDER: &str = "backups.folder";

const CONTENTS: [&str; 3] = ["Schema and data", "Schema only", "Data only"];
const FORMATS: [&str; 2] = ["Custom", "Plain SQL"];

pub fn backup(place: Place, client: Client, window: &mut Window, cx: &mut App) {
    prepare(
        place,
        client,
        "Back Up",
        true,
        window,
        cx,
        move |place, session, found, window, cx| {
            let title = format!("Back Up {}", place.database);
            let view = cx.new(|cx| DumpDialog::new(place, session, client, found, window, cx));
            db_admin::show(title, view, window, cx);
        },
    );
}

pub fn restore(place: Place, client: Client, window: &mut Window, cx: &mut App) {
    prepare(
        place,
        client,
        "Restore",
        false,
        window,
        cx,
        move |place, session, found, window, cx| {
            let title = match place.database.as_str() {
                "" => "Restore Database".to_owned(),
                database => format!("Restore {database}"),
            };
            let view = cx.new(|cx| LoadDialog::new(place, session, client, found, window, cx));
            db_admin::show(title, view, window, cx);
        },
    );
}

/// Finds the client's tools, and with `backing_up` checks pg_dump is not
/// older than the server; says what is wrong, else opens what `then` makes.
fn prepare(
    place: Place,
    client: Client,
    title: &'static str,
    backing_up: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(Place, Session, Found, &mut Window, &mut App) + 'static,
) {
    let session = Session::new();
    let version = read(
        &session,
        place.reg.clone(),
        vec![query(place.dialect.version())],
    );
    let folder = cx.global::<Options>().text(client_tools::key(client));
    let finding = cx.background_spawn(async move { client_tools::find(client, &folder) });
    window
        .spawn(cx, async move |cx| {
            let found = finding.await;
            let described = match version.await {
                Ok(Ok(rows)) => rows[0]
                    .first()
                    .and_then(|row| row.first().cloned().flatten())
                    .unwrap_or_default(),
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error(title, err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let _ = cx.update(|window, cx| {
                let found = match found {
                    Ok(found) => found,
                    Err(reason) => {
                        let text = format!(
                            "{} databases are backed up and restored with {}'s client tools. {reason}\n\n{}\n\nThey are found once installed; or set their folder in Settings › General › Client Tools.",
                            client.name(),
                            client.name(),
                            client_tools::install_hint(client),
                        );
                        return to_settings(title, text, window, cx);
                    }
                };
                let server = client_tools::server_version(client, &described);
                if backing_up
                    && let Some(server) = server
                    && client_tools::too_old(client, &found.version, &server)
                {
                    let text = format!(
                        "{} {} cannot back up {} {server}: a server takes a {} of its own version or newer.\n\n{}\n\nSet the folder of a newer one in Settings › General › Client Tools.",
                        client_tools::dump_program(client),
                        found.version,
                        client.name(),
                        client_tools::dump_program(client),
                        client_tools::install_hint(client),
                    );
                    return to_settings(title, text, window, cx);
                }
                then(place, session, found, window, cx);
            });
        })
        .detach();
}

/// Says what is wrong with the tools, offering Settings.
fn to_settings(title: &'static str, text: String, window: &mut Window, cx: &mut App) {
    Message::warning(title, text)
        .buttons(&["Open Settings", "Cancel"], 0)
        .ask(window, cx, |answer, window, cx| {
            if answer == Some(0) {
                options_dialog::open(options::CLIENT_TOOLS, window, cx);
            }
        });
}

/// The folder the last backup went to, else the home folder.
fn last_folder(cx: &App) -> PathBuf {
    match cx.global::<Options>().kept(FOLDER) {
        Some(Value::String(folder)) => Some(PathBuf::from(folder)),
        _ => None,
    }
    .filter(|folder| folder.is_dir())
    .or_else(dirs::home_dir)
    .unwrap_or_else(|| PathBuf::from("."))
}

fn keep_folder(path: &Path, cx: &mut App) {
    if let Some(folder) = path.parent() {
        let options = cx.global_mut::<Options>();
        options.keep(FOLDER, Value::from(folder.to_string_lossy().as_ref()));
        let _ = options.save();
    }
}

/// Which program runs, and where it was found.
fn runs(program: &Path, found: &Found) -> String {
    let name = program
        .file_stem()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    format!(
        "Runs {name} {} from {}.",
        found.version,
        found.folder.display()
    )
}

/// The command a task runs, to copy and run in a terminal.
fn show_command(command: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| CommandView { command });
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(300.);
        dialog
            .title("Command")
            .width(px(640.))
            .margin_top((free / 2.).max(px(16.)))
            .child(view.clone())
    });
}

struct CommandView {
    command: String,
}

impl Render for CommandView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let command = self.command.clone();
        v_flex()
            .w_full()
            .gap_3()
            .child(muted(
                "The command, to run in a terminal; it asks for the password.",
                cx,
            ))
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .text_sm()
                    .font_family(theme.mono_font_family.clone())
                    .child(self.command.clone()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1())
                    .child(
                        Button::new("command-copy")
                            .primary()
                            .label("Copy")
                            .min_w(px(80.))
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("command-close")
                            .outline()
                            .label("Close")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}

/// Runs `job` on the dialog's session thread, telling the dialog.
fn run_job<F: FnOnce() + Send + 'static>(
    session: &Session,
    job: client_tools::Job,
    before: Option<(Registration, String)>,
    after_failing: F,
) -> impl FnOnce(Arc<AtomicBool>, mpsc::UnboundedSender<Heard>) -> oneshot::Receiver<Result<(), String>>
+ use<F> {
    let session = session.clone();
    move |stop, heard| {
        session.run(move |conn| {
            if let Some((reg, sql)) = before {
                session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))?;
                let conn = conn.as_ref().expect("connected above");
                for result in conn
                    .execute(&sql, None)
                    .map_err(|err| error_text(&err.to_string()))?
                {
                    if let wds_jdbc::StatementResult::Error(message) = result {
                        return Err(error_text(&message.message));
                    }
                }
            }
            let result = client_tools::run(&job, &stop, |news| {
                let _ = heard.unbounded_send(news);
            });
            if result.is_err() {
                after_failing();
            }
            result
        })
    }
}

// Back Up.

struct DumpDialog {
    place: Place,
    session: Session,
    client: Client,
    found: Found,
    path: Entity<InputState>,
    /// pg_dump's: custom or plain SQL.
    format: Entity<SelectState<Vec<SharedString>>>,
    content: Entity<SelectState<Vec<SharedString>>>,
    /// The options the checkboxes set.
    dump: Dump,
    run: Run,
    _formatted: Subscription,
}

impl Task for DumpDialog {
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

impl DumpDialog {
    fn new(
        place: Place,
        session: Session,
        client: Client,
        found: Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let custom = client == Client::Postgres;
        let extension = if custom { "dump" } else { "sql" };
        let day = chrono::Local::now().format("%Y%m%d");
        let name = format!("{}-{day}.{extension}", place.database);
        let path = last_folder(cx).join(name).display().to_string();
        let path = cx.new(|cx| InputState::new(window, cx).default_value(path));
        let list = |items: &[&str]| items.iter().map(|&item| item.into()).collect::<Vec<_>>();
        let format =
            cx.new(|cx| SelectState::new(list(&FORMATS), Some(IndexPath::new(0)), window, cx));
        let content =
            cx.new(|cx| SelectState::new(list(&CONTENTS), Some(IndexPath::new(0)), window, cx));
        let formatted =
            cx.subscribe_in(&format, window, |this: &mut Self, _, event, window, cx| {
                if let SelectEvent::Confirm(Some(_)) = event {
                    this.reformat(window, cx);
                }
            });
        Self {
            place,
            session,
            client,
            found,
            path,
            format,
            content,
            dump: Dump {
                custom,
                ..Dump::default()
            },
            run: Run::default(),
            _formatted: formatted,
        }
    }

    fn custom(&self, cx: &App) -> bool {
        self.client == Client::Postgres
            && self.format.read(cx).selected_value().map(|v| v.as_ref()) == Some(FORMATS[0])
    }

    /// The file's extension follows the format.
    fn reformat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let custom = self.custom(cx);
        self.dump.custom = custom;
        let path = self.path.read(cx).value().to_string();
        let (from, to) = if custom {
            (".sql", ".dump")
        } else {
            (".dump", ".sql")
        };
        if let Some(stem) = path.strip_suffix(from) {
            let path = format!("{stem}{to}");
            self.path
                .update(cx, |input, cx| input.set_value(path, window, cx));
        }
        cx.notify();
    }

    fn dump(&self, cx: &App) -> Dump {
        let content = match self.content.read(cx).selected_value().map(|v| v.as_ref()) {
            Some(text) if text == CONTENTS[1] => Content::Schema,
            Some(text) if text == CONTENTS[2] => Content::Data,
            _ => Content::All,
        };
        Dump {
            database: self.place.database.clone(),
            path: self.path.read(cx).value().trim().to_owned(),
            content,
            custom: self.custom(cx),
            ..self.dump.clone()
        }
    }

    fn job(&self, cx: &App) -> client_tools::Job {
        let endpoint = Endpoint::of(&self.place.own);
        dumps::backup(self.client, &self.found, &endpoint, &self.dump(cx))
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.path.read(cx).value().as_ref());
        let folder = path
            .parent()
            .map(Path::to_path_buf)
            .filter(|folder| folder.is_dir())
            .unwrap_or_else(|| last_folder(cx));
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let picked = cx.prompt_for_new_path(&folder, name.as_deref());
        let input = self.path.clone();
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(picked))) = picked.await {
                let _ = input.update_in(cx, |input, window, cx| {
                    input.set_value(picked.display().to_string(), window, cx)
                });
            }
        })
        .detach();
    }

    fn back_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dump = self.dump(cx);
        if dump.path.is_empty() {
            return Message::error("Back Up", "Type where the backup goes.").show(window, cx);
        }
        if Path::new(&dump.path).exists() {
            let this = cx.entity().downgrade();
            let question = format!("{} is there already. Replace it?", dump.path);
            return Message::question("Back Up", question).ask(
                window,
                cx,
                move |answer, window, cx| {
                    if answer == Some(0) {
                        let _ = this.update(cx, |this, cx| this.run_backup(window, cx));
                    }
                },
            );
        }
        self.run_backup(window, cx);
    }

    fn run_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dump = self.dump(cx);
        let path = PathBuf::from(&dump.path);
        keep_folder(&path, cx);
        let told = format!("Backed up {} to {}.", dump.database, dump.path);
        // What a failed run wrote is no backup.
        let job = run_job(&self.session, self.job(cx), None, move || {
            let _ = std::fs::remove_file(&path);
        });
        launch(self, "Back Up", told, window, cx, |_, _, _| {}, job);
    }

    fn check(
        &self,
        id: &'static str,
        label: &'static str,
        value: fn(&mut Dump) -> &mut bool,
        cx: &mut Context<Self>,
    ) -> Checkbox {
        let mut dump = self.dump.clone();
        Checkbox::new(id)
            .label(label)
            .checked(*value(&mut dump))
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                *value(&mut this.dump) = *checked;
                cx.notify();
            }))
    }
}

impl Render for DumpDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let postgres = self.client == Client::Postgres;
        let plain = !self.custom(cx);
        let options = match postgres {
            true => v_flex()
                .gap_2()
                .child(self.check(
                    "dump-owners",
                    "Keep who owns each object",
                    |d| &mut d.owners,
                    cx,
                ))
                .child(self.check(
                    "dump-privileges",
                    "Keep privileges (GRANT and REVOKE)",
                    |d| &mut d.privileges,
                    cx,
                ))
                .when(plain, |el| {
                    el.child(self.check(
                        "dump-drops",
                        "Drop each object before creating it",
                        |d| &mut d.drops,
                        cx,
                    ))
                    .child(self.check(
                        "dump-create",
                        "Create the database and connect to it",
                        |d| &mut d.create_database,
                        cx,
                    ))
                }),
            false => v_flex()
                .gap_2()
                .child(self.check(
                    "dump-consistent",
                    "One consistent snapshot of InnoDB tables, without locking them",
                    |d| &mut d.consistent,
                    cx,
                ))
                .child(self.check(
                    "dump-routines",
                    "Stored procedures and functions",
                    |d| &mut d.routines,
                    cx,
                ))
                .child(self.check("dump-events", "Events", |d| &mut d.events, cx))
                .child(self.check("dump-triggers", "Triggers", |d| &mut d.triggers, cx))
                .child(self.check(
                    "dump-drops",
                    "Drop each table before creating it",
                    |d| &mut d.drops,
                    cx,
                ))
                .child(self.check(
                    "dump-create",
                    "Create the database and use it",
                    |d| &mut d.create_database,
                    cx,
                )),
        };
        let runs = runs(&self.found.dump, &self.found);
        v_flex()
            .w_full()
            .gap_2()
            .child(field(
                "Database",
                div().text_sm().child(self.place.database.clone()),
            ))
            .when(postgres, |el| {
                el.child(field("Format", Select::new(&self.format).small()))
            })
            .child(field("Content", Select::new(&self.content).small()))
            .child(section("Destination", cx))
            .child(muted("Back up to a file of this computer:", cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.path).small()))
                    .child(
                        Button::new("dump-browse")
                            .outline()
                            .small()
                            .label("…")
                            .tooltip("Browse")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .child(section("Options", cx))
            .child(options)
            .child(muted(runs, cx))
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Back Up",
                true,
                |this, window, cx| {
                    let command = this.job(cx).command();
                    show_command(command, window, cx)
                },
                |this, window, cx| this.back_up(window, cx),
                cx,
            ))
    }
}

// Restore.

struct LoadDialog {
    place: Place,
    session: Session,
    client: Client,
    found: Found,
    source: Entity<InputState>,
    target: Entity<InputState>,
    /// The backup's, once it is a file.
    format: Option<Format>,
    load: Load,
    run: Run,
    _subscriptions: Vec<Subscription>,
}

impl Task for LoadDialog {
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

impl LoadDialog {
    fn new(
        place: Place,
        session: Session,
        client: Client,
        found: Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = cx.new(|cx| InputState::new(window, cx));
        let target = cx.new(|cx| InputState::new(window, cx).default_value(place.database.clone()));
        let picked = cx.subscribe_in(&source, window, |this: &mut Self, _, event, _, cx| {
            if let InputEvent::Change = event {
                this.sniff(cx);
            }
        });
        Self {
            place,
            session,
            client,
            found,
            source,
            target,
            format: None,
            load: Load {
                database: String::new(),
                path: String::new(),
                format: Format::Sql,
                clean: false,
                owners: true,
                privileges: true,
                single_transaction: false,
                stop_on_error: true,
            },
            run: Run::default(),
            _subscriptions: vec![picked],
        }
    }

    /// The backup's format, once its path is a file or folder.
    fn sniff(&mut self, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.source.read(cx).value().trim());
        self.format = path.exists().then(|| Format::of(self.client, &path));
        cx.notify();
    }

    fn load(&self, cx: &App) -> Load {
        Load {
            database: self.target.read(cx).value().trim().to_owned(),
            path: self.source.read(cx).value().trim().to_owned(),
            format: self.format.unwrap_or(Format::Sql),
            ..self.load.clone()
        }
    }

    fn job(&self, cx: &App) -> client_tools::Job {
        let endpoint = Endpoint::of(&self.place.reg);
        dumps::restore(self.client, &self.found, &endpoint, &self.load(cx))
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Restore".into()),
        });
        let input = self.source.clone();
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
    }

    /// Asks before writing over a database that is there; one that is not
    /// is created first.
    fn start_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let load = self.load(cx);
        if load.database.is_empty() || load.path.is_empty() {
            let text = "Pick the backup and type the database it restores to.";
            return Message::error("Restore", text).show(window, cx);
        }
        if !Path::new(&load.path).exists() {
            let text = format!("{} is not there.", load.path);
            return Message::error("Restore", text).show(window, cx);
        }
        let exists = read(
            &self.session,
            self.place.reg.clone(),
            vec![(
                self.place.admin().exists().to_owned(),
                vec![load.database.clone()],
            )],
        );
        cx.spawn_in(window, async move |this, cx| {
            let exists = match exists.await {
                Ok(Ok(rows)) => !rows[0].is_empty(),
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error("Restore", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !exists {
                    return this.run_restore(false, window, cx);
                }
                let question = format!(
                    "Restore {} into {}? What the backup holds is written over what {} has; this cannot be undone.",
                    load.path, load.database, load.database
                );
                let this = cx.entity().downgrade();
                Message::question("Restore", question).ask(window, cx, move |answer, window, cx| {
                    if answer == Some(0) {
                        let _ = this.update(cx, |this, cx| this.run_restore(true, window, cx));
                    }
                });
            });
        })
        .detach();
    }

    fn run_restore(&mut self, exists: bool, window: &mut Window, cx: &mut Context<Self>) {
        let load = self.load(cx);
        let create = (!exists).then(|| {
            let database = NewDatabase {
                name: load.database.clone(),
                ..NewDatabase::default()
            };
            let sql = self
                .place
                .dialect
                .forms()
                .create_database(&database, self.place.quote(cx));
            (self.place.reg.clone(), sql)
        });
        let told = format!("Restored {} from {}.", load.database, load.path);
        let job = run_job(&self.session, self.job(cx), create, || {});
        // What is restored over loses the tree's connection first.
        let mut place = self.place.clone();
        place.database = load.database.clone();
        let closing = place.closing(cx);
        cx.spawn_in(window, async move |this, cx| {
            closing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                launch(
                    this,
                    "Restore",
                    told,
                    window,
                    cx,
                    |place, window, cx| place.reload(window, cx),
                    job,
                )
            });
        })
        .detach();
    }

    fn check(
        &self,
        id: &'static str,
        label: &'static str,
        value: fn(&mut Load) -> &mut bool,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Checkbox {
        let mut load = self.load.clone();
        Checkbox::new(id)
            .label(label)
            .checked(*value(&mut load))
            .disabled(disabled)
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                *value(&mut this.load) = *checked;
                cx.notify();
            }))
    }
}

impl Render for LoadDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let archive = matches!(
            self.format,
            Some(Format::Custom | Format::Tar | Format::Directory)
        );
        let postgres = self.client == Client::Postgres;
        let whole = self.load.single_transaction;
        let options = v_flex()
            .gap_2()
            .when(archive, |el| {
                el.child(self.check(
                    "load-clean",
                    "Drop the backup's objects before restoring them",
                    |l| &mut l.clean,
                    false,
                    cx,
                ))
                .child(self.check(
                    "load-owners",
                    "Restore who owns each object",
                    |l| &mut l.owners,
                    false,
                    cx,
                ))
                .child(self.check(
                    "load-privileges",
                    "Restore privileges (GRANT and REVOKE)",
                    |l| &mut l.privileges,
                    false,
                    cx,
                ))
            })
            .when(postgres, |el| {
                el.child(self.check(
                    "load-transaction",
                    "Restore in one transaction: all of it or nothing",
                    |l| &mut l.single_transaction,
                    false,
                    cx,
                ))
            })
            .child(
                self.check(
                    "load-stop",
                    "Stop at the first error",
                    |l| &mut l.stop_on_error,
                    postgres && whole,
                    cx,
                )
                .when(postgres && whole, |el| el.checked(true)),
            );
        let program = match (self.format, &self.found.restore) {
            (Some(Format::Custom | Format::Tar | Format::Directory), Some(pg_restore)) => {
                pg_restore
            }
            _ => &self.found.sql,
        };
        let runs = runs(program, &self.found);
        v_flex()
            .w_full()
            .gap_2()
            .child(section("Source", cx))
            .child(muted("The backup file, on this computer:", cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.source).small()))
                    .child(
                        Button::new("load-browse")
                            .outline()
                            .small()
                            .label("…")
                            .tooltip("Browse")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .children(
                self.format
                    .filter(|_| postgres)
                    .map(|format| field("Format", div().text_sm().child(format.label()))),
            )
            .child(section("Destination", cx))
            .child(field("Database", Input::new(&self.target).small()))
            .child(muted("A database that is not there yet is created.", cx))
            .child(section("Options", cx))
            .child(options)
            .child(muted(runs, cx))
            .children(progress_row(&self.run, cx))
            .child(footer(
                self,
                "Restore",
                true,
                |this, window, cx| {
                    let command = this.job(cx).command();
                    show_command(command, window, cx)
                },
                |this, window, cx| this.start_restore(window, cx),
                cx,
            ))
    }
}
