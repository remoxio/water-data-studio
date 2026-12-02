//! Back Up and Restore a schema with export and import jobs running on the
//! server: Oracle's Data Pump. The files stay in one of the server's
//! directories; a job's log is read back once it ends, to tell what did
//! not go through.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::{mpsc, oneshot};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, IndexPath, Sizable, v_flex};
use gpui_kit::*;
use serde_json::{Value, json};
use wds_catalog::admin::{Admin, Existing, Export, Import, Job};

use crate::client_tools::Heard;
use crate::connections::error_text;
use crate::db_admin::{self, Place, Run, Task, footer, launch, muted, progress_row, read};
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::servers::Registration;
use crate::session::{self, Session};
use crate::value_viewer::size_text;

/// The directory and file of the last backup.
const LAST: &str = "backups.export";

const CONTENTS: [&str; 2] = ["Definitions and data", "Definitions only"];
const EXISTING: [&str; 4] = [
    "Replace them",
    "Empty them and load the backup's rows",
    "Add the backup's rows to them",
    "Leave them as they are",
];

pub fn backup(place: Place, window: &mut Window, cx: &mut App) {
    prepare(
        place,
        "Back Up",
        window,
        cx,
        |place, session, directories, window, cx| {
            let title = format!("Back Up {}", place.database);
            db_admin::show(title, window, cx, move |window, cx| {
                cx.new(|cx| ExportDialog::new(place, session, directories, window, cx))
            });
        },
    );
}

pub fn restore(place: Place, window: &mut Window, cx: &mut App) {
    prepare(
        place,
        "Restore",
        window,
        cx,
        |place, session, directories, window, cx| {
            let title = match place.database.as_str() {
                "" => "Restore Schema".to_owned(),
                schema => format!("Restore {schema}"),
            };
            db_admin::show(title, window, cx, move |window, cx| {
                cx.new(|cx| ImportDialog::new(place, session, directories, window, cx))
            });
        },
    );
}

/// Reads the directories the login may use; says so where there are none.
fn prepare(
    place: Place,
    title: &'static str,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(Place, Session, Vec<(String, String)>, &mut Window, &mut App) + 'static,
) {
    let session = Session::new();
    let read = read(
        &session,
        place.reg.clone(),
        vec![db_admin::query(place.admin().directories())],
    );
    window
        .spawn(cx, async move |cx| {
            let directories: Vec<(String, String)> = match read.await {
                Ok(Ok(rows)) => rows[0]
                    .iter()
                    .map(|row| {
                        let cell = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
                        (cell(0), cell(1))
                    })
                    .collect(),
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error(title, err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let _ = cx.update(|window, cx| {
                if directories.is_empty() {
                    let text = format!(
                        "{} may use none of the server's directories, where Data Pump writes its files. A DBA can grant one:\n\nGRANT READ, WRITE ON DIRECTORY DATA_PUMP_DIR TO {};",
                        place.reg.login, place.reg.login
                    );
                    return Message::warning(title, text).show(window, cx);
                }
                then(place, session, directories, window, cx);
            });
        })
        .detach();
}

/// A job's name, by the time to the millisecond: WDS_EXPORT_….
fn job_name(operation: &str) -> String {
    let now = chrono::Local::now().format("%y%m%d%H%M%S%3f");
    format!("WDS_{operation}_{now}")
}

/// The log beside a file: `HYDRO.dmp` logs to `HYDRO.log`, or with
/// `suffix` to `HYDRO_restore.log`.
fn log_of(file: &str, suffix: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    format!("{stem}{suffix}.log")
}

/// What a job's log tells did not go through, at most the first few.
fn problems_text(problems: &[String], log: &str, directory: &str) -> String {
    const SHOWN: usize = 12;
    let mut text = String::from("Data Pump finished, but not everything went through:\n\n");
    for problem in problems.iter().take(SHOWN) {
        text.push_str(problem);
        text.push('\n');
    }
    if problems.len() > SHOWN {
        text.push_str(&format!("… and {} more.\n", problems.len() - SHOWN));
    }
    text.push_str(&format!(
        "\nThe whole story is in its log, {log} in {directory}."
    ));
    text
}

/// The job's work, run on the dialog's session: started, then watched
/// until it ends, and stopped on the server when stopped. Its log's
/// problems go to `problems`.
#[allow(clippy::too_many_arguments)]
fn run_job(
    session: &Session,
    reg: Registration,
    admin: &'static dyn Admin,
    job: Job,
    name: String,
    directory: String,
    log: String,
    problems: Arc<Mutex<Vec<String>>>,
) -> impl FnOnce(Arc<AtomicBool>, mpsc::UnboundedSender<Heard>) -> oneshot::Receiver<Result<(), String>>
+ use<> {
    let session = session.clone();
    move |stop, heard| {
        session.run(move |conn| {
            let failed = |err: wds_jdbc::Error| error_text(&err.to_string());
            session::connect(conn, &reg).map_err(failed)?;
            let conn = conn.as_ref().expect("connected above");
            let say = |text: &str| {
                let _ = heard.unbounded_send(Heard::Said(text.to_owned()));
            };
            say("Starting the job on the server…");
            for result in conn.execute(&job.start, None).map_err(failed)? {
                if let wds_jdbc::StatementResult::Error(message) = result {
                    return Err(error_text(&message.message));
                }
            }
            say("Running on the server; Data Pump tells how it went once it ends.");
            // Watched rather than waited for, so stopping needs no call
            // cancelled, which would keep the session tied to the job.
            let ended = loop {
                if stop.load(Ordering::Acquire) {
                    say("Stopping the job…");
                    let _ = conn.execute(&admin.stop_job(&name), None);
                    return Err("Stopped.".into());
                }
                let state = conn
                    .query(admin.job_state(), &[&name])
                    .map_err(failed)?
                    .rows
                    .into_iter()
                    .next()
                    .and_then(|row| row.into_iter().next().flatten());
                match state.as_deref() {
                    None => break true,
                    Some("NOT RUNNING" | "UNDEFINED") => break false,
                    _ => std::thread::sleep(Duration::from_secs(1)),
                }
            };
            say("Reading the job's log…");
            let text = conn
                .query(admin.file_text(), &[&directory, &log])
                .ok()
                .and_then(|table| table.rows.into_iter().next())
                .and_then(|row| row.into_iter().next().flatten())
                .unwrap_or_default();
            let found = admin.log_problems(&text);
            if !ended {
                // What it left behind goes too.
                let _ = conn.execute(&admin.stop_job(&name), None);
                return Err(match found.is_empty() {
                    true => format!(
                        "The job stopped before it finished; its log is {log} in {directory}."
                    ),
                    false => problems_text(&found, &log, &directory).replacen(
                        "Data Pump finished, but",
                        "The job stopped before it finished, and",
                        1,
                    ),
                });
            }
            *problems.lock().expect("problems") = found;
            Ok(())
        })
    }
}

/// Once a job ran: what its log tells did not go through.
fn tell_problems(
    title: &'static str,
    problems: &Mutex<Vec<String>>,
    log: &str,
    directory: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let problems = problems.lock().expect("problems");
    if !problems.is_empty() {
        Message::warning(title, problems_text(&problems, log, directory)).show(window, cx);
    }
}

fn select(
    items: Vec<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectState<Vec<SharedString>>> {
    cx.new(|cx| SelectState::new(items, Some(IndexPath::new(0)), window, cx))
}

fn directory_select(
    directories: &[(String, String)],
    chosen: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectState<Vec<SharedString>>> {
    let names: Vec<SharedString> = directories
        .iter()
        .map(|(name, _)| name.clone().into())
        .collect();
    let ix = chosen
        .and_then(|chosen| directories.iter().position(|(name, _)| name == chosen))
        .unwrap_or(0);
    cx.new(|cx| SelectState::new(names, Some(IndexPath::new(ix)), window, cx))
}

fn chosen(state: &Entity<SelectState<Vec<SharedString>>>, cx: &App) -> String {
    state
        .read(cx)
        .selected_value()
        .map(|value| value.to_string())
        .unwrap_or_default()
}

/// The directory's path on the server.
fn path_of<'a>(directories: &'a [(String, String)], name: &str) -> &'a str {
    directories
        .iter()
        .find(|(directory, _)| directory == name)
        .map_or("", |(_, path)| path.as_str())
}

/// The last backup's directory and file.
fn last(cx: &App) -> Option<(String, String)> {
    let last = cx.global::<Options>().kept(LAST)?;
    let text = |key: &str| last.get(key).and_then(Value::as_str).map(str::to_owned);
    Some((text("directory")?, text("file")?))
}

// Back Up.

struct ExportDialog {
    place: Place,
    session: Session,
    directories: Vec<(String, String)>,
    directory: Entity<SelectState<Vec<SharedString>>>,
    file: Entity<InputState>,
    content: Entity<SelectState<Vec<SharedString>>>,
    consistent: bool,
    run: Run,
    _chosen: Subscription,
}

impl Task for ExportDialog {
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

impl ExportDialog {
    fn new(
        place: Place,
        session: Session,
        directories: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let last = last(cx).map(|(directory, _)| directory);
        let directory = directory_select(&directories, last.as_deref(), window, cx);
        let day = chrono::Local::now().format("%Y%m%d");
        let file = format!("{}-{day}.dmp", place.database);
        let file = cx.new(|cx| InputState::new(window, cx).default_value(file));
        let content = select(CONTENTS.iter().map(|&c| c.into()).collect(), window, cx);
        let chosen = cx.subscribe(
            &directory,
            |_, _, _: &SelectEvent<Vec<SharedString>>, cx| cx.notify(),
        );
        Self {
            place,
            session,
            directories,
            directory,
            file,
            content,
            consistent: true,
            run: Run::default(),
            _chosen: chosen,
        }
    }

    fn export(&self, cx: &App) -> Export {
        let file = self.file.read(cx).value().trim().to_owned();
        Export {
            job: job_name("EXPORT"),
            schema: self.place.database.clone(),
            directory: chosen(&self.directory, cx),
            log: log_of(&file, ""),
            file,
            definitions_only: chosen(&self.content, cx) == CONTENTS[1],
            consistent: self.consistent,
        }
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let job = self.place.admin().export(&self.export(cx));
        job.map(|job| vec![job.start, job.wait]).unwrap_or_default()
    }

    /// Asks before writing over a file of the name.
    fn back_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let export = self.export(cx);
        if export.file.is_empty() {
            return Message::error("Back Up", "Type the backup file's name.").show(window, cx);
        }
        let size = read(
            &self.session,
            self.place.reg.clone(),
            vec![(
                self.place.admin().file_size().to_owned(),
                vec![export.directory.clone(), export.file.clone()],
            )],
        );
        cx.spawn_in(window, async move |this, cx| {
            let there = match size.await {
                Ok(Ok(rows)) => rows[0]
                    .first()
                    .is_some_and(|row| row.first().is_some_and(Option::is_some)),
                Ok(Err(err)) => {
                    let _ = cx.update(|window, cx| Message::error("Back Up", err).show(window, cx));
                    return;
                }
                Err(_) => return,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !there {
                    return this.run_backup(export, window, cx);
                }
                let question = format!(
                    "{} is in {} already. Replace it?",
                    export.file, export.directory
                );
                let this = cx.entity().downgrade();
                Message::question("Back Up", question).ask(
                    window,
                    cx,
                    move |answer, window, cx| {
                        if answer == Some(0) {
                            let _ = this.update(cx, |this, cx| this.run_backup(export, window, cx));
                        }
                    },
                );
            });
        })
        .detach();
    }

    fn run_backup(&mut self, export: Export, window: &mut Window, cx: &mut Context<Self>) {
        let admin = self.place.admin();
        let Some(job) = admin.export(&export) else {
            return;
        };
        let options = cx.global_mut::<Options>();
        options.keep(
            LAST,
            json!({ "directory": export.directory, "file": export.file }),
        );
        let _ = options.save();
        let told = format!(
            "Backed up {} to {} in {}.",
            export.schema, export.file, export.directory
        );
        let problems = Arc::default();
        let job = run_job(
            &self.session,
            self.place.reg.clone(),
            admin,
            job,
            export.job.clone(),
            export.directory.clone(),
            export.log.clone(),
            Arc::clone(&problems),
        );
        let (log, directory) = (export.log, export.directory);
        launch(
            self,
            "Back Up",
            told,
            window,
            cx,
            move |_, window, cx| tell_problems("Back Up", &problems, &log, &directory, window, cx),
            job,
        );
    }
}

impl Render for ExportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let directory = chosen(&self.directory, cx);
        let path = path_of(&self.directories, &directory).to_owned();
        let log = log_of(self.file.read(cx).value().trim(), "");
        v_flex()
            .w_full()
            .gap_2()
            .child(field(
                "Schema",
                div().text_sm().child(self.place.database.clone()),
            ))
            .child(field("Content", Select::new(&self.content).small()))
            .child(section("Destination", cx))
            .child(muted(
                "Data Pump runs on the server and writes the backup to one of its directories:",
                cx,
            ))
            .child(field("Directory", Select::new(&self.directory).small()))
            .child(field("", muted(path, cx)))
            .child(field("File name", Input::new(&self.file).small()))
            .child(field("", muted(format!("Its log goes to {log}."), cx)))
            .child(section("Options", cx))
            .child(
                Checkbox::new("export-consistent")
                    .label("The rows as they are when the backup starts, for all tables")
                    .checked(self.consistent)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.consistent = *checked;
                        cx.notify();
                    })),
            )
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

/// What the backup file is, as read while it is typed.
#[derive(Clone, PartialEq)]
enum About {
    Nothing,
    Reading,
    Missing,
    /// Its size, and the schemas it holds.
    Found(u64, Holds),
    Failed(String),
}

#[derive(Clone, PartialEq)]
enum Holds {
    Reading,
    Schemas(String),
    /// They could not be read.
    Unknown,
}

struct ImportDialog {
    place: Place,
    session: Session,
    directories: Vec<(String, String)>,
    directory: Entity<SelectState<Vec<SharedString>>>,
    file: Entity<InputState>,
    /// The schema in the backup.
    from: Entity<InputState>,
    into: Entity<InputState>,
    existing: Entity<SelectState<Vec<SharedString>>>,
    about: About,
    /// Counts the file's changes, so only the last one is read.
    asked: u64,
    /// The schema in the backup was typed, not read.
    typed: bool,
    /// Setting the schema read, which is not typing.
    filling: bool,
    run: Run,
    _subscriptions: Vec<Subscription>,
}

impl Task for ImportDialog {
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

impl ImportDialog {
    fn new(
        place: Place,
        session: Session,
        directories: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (last_directory, last_file) = last(cx).unzip();
        let directory = directory_select(&directories, last_directory.as_deref(), window, cx);
        let file =
            cx.new(|cx| InputState::new(window, cx).default_value(last_file.unwrap_or_default()));
        let from = cx.new(|cx| InputState::new(window, cx));
        let into = cx.new(|cx| InputState::new(window, cx).default_value(place.database.clone()));
        let existing = select(EXISTING.iter().map(|&e| e.into()).collect(), window, cx);
        let subscriptions = vec![
            cx.subscribe_in(&file, window, |this: &mut Self, _, event, window, cx| {
                if let InputEvent::Change = event {
                    this.look(window, cx);
                }
            }),
            cx.subscribe_in(
                &directory,
                window,
                |this: &mut Self, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.look(window, cx)
                },
            ),
            cx.subscribe(&from, |this: &mut Self, _, event, _| {
                if let InputEvent::Change = event
                    && !this.filling
                {
                    this.typed = true;
                }
            }),
        ];
        let mut dialog = Self {
            place,
            session,
            directories,
            directory,
            file,
            from,
            into,
            existing,
            about: About::Nothing,
            asked: 0,
            typed: false,
            filling: false,
            run: Run::default(),
            _subscriptions: subscriptions,
        };
        dialog.look(window, cx);
        dialog
    }

    fn file(&self, cx: &App) -> String {
        self.file.read(cx).value().trim().to_owned()
    }

    /// Reads the file's size once typing pauses, then the schemas it
    /// holds, which takes a job of its own on the server.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        let (directory, file) = (chosen(&self.directory, cx), self.file(cx));
        if file.is_empty() {
            self.about = About::Nothing;
            return cx.notify();
        }
        let admin = self.place.admin();
        let (session, reg) = (self.session.clone(), self.place.reg.clone());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let current = this.update(cx, |this, cx| {
                let current = this.asked == asked;
                if current {
                    this.about = About::Reading;
                    cx.notify();
                }
                current
            });
            if !matches!(current, Ok(true)) {
                return;
            }
            let params = vec![directory, file];
            let size = read(
                &session,
                reg.clone(),
                vec![(admin.file_size().to_owned(), params.clone())],
            );
            let about = match size.await {
                Ok(Ok(rows)) => match rows[0]
                    .first()
                    .and_then(|row| row.first().cloned().flatten())
                {
                    Some(size) => About::Found(size.parse().unwrap_or(0), Holds::Reading),
                    None => About::Missing,
                },
                Ok(Err(err)) => About::Failed(err),
                Err(_) => return,
            };
            let found = matches!(about, About::Found(..));
            let set = |about: About, cx: &mut AsyncWindowContext| {
                this.update_in(cx, |this, window, cx| {
                    if this.asked == asked {
                        this.learn(about, window, cx);
                    }
                })
            };
            let _ = set(about.clone(), cx);
            if !found {
                return;
            }
            let schemas = read(
                &session,
                reg,
                vec![(admin.file_schemas().to_owned(), params)],
            );
            if let About::Found(bytes, _) = about {
                let holds = match schemas.await {
                    Ok(Ok(rows)) => rows[0]
                        .first()
                        .and_then(|row| row.first().cloned().flatten())
                        .filter(|schemas| !schemas.is_empty())
                        .map_or(Holds::Unknown, Holds::Schemas),
                    _ => Holds::Unknown,
                };
                let _ = set(About::Found(bytes, holds), cx);
            }
        })
        .detach();
    }

    /// Takes what was read of the file: the schema it holds fills in
    /// what was not typed.
    fn learn(&mut self, about: About, window: &mut Window, cx: &mut Context<Self>) {
        if let About::Found(_, Holds::Schemas(schemas)) = &about {
            let first = schemas.split(',').next().unwrap_or_default().to_owned();
            if !self.typed {
                self.filling = true;
                self.from
                    .update(cx, |input, cx| input.set_value(first.clone(), window, cx));
                self.filling = false;
            }
            if self.into.read(cx).value().trim().is_empty() {
                self.into
                    .update(cx, |input, cx| input.set_value(first, window, cx));
            }
        }
        self.about = about;
        cx.notify();
    }

    fn import(&self, cx: &App) -> Import {
        let file = self.file(cx);
        let existing = match chosen(&self.existing, cx) {
            text if text == EXISTING[1] => Existing::Truncate,
            text if text == EXISTING[2] => Existing::Append,
            text if text == EXISTING[3] => Existing::Skip,
            _ => Existing::Replace,
        };
        Import {
            job: job_name("IMPORT"),
            directory: chosen(&self.directory, cx),
            log: log_of(&file, "_restore"),
            file,
            from: self.from.read(cx).value().trim().to_owned(),
            into: self.into.read(cx).value().trim().to_owned(),
            existing,
        }
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let job = self.place.admin().import(&self.import(cx));
        job.map(|job| vec![job.start, job.wait]).unwrap_or_default()
    }

    /// Asks before restoring into a schema that is there.
    fn start_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let import = self.import(cx);
        if import.file.is_empty() || import.from.is_empty() || import.into.is_empty() {
            let text = "Type the backup file, the schema it holds and the schema it restores to.";
            return Message::error("Restore", text).show(window, cx);
        }
        if self.about == About::Missing {
            let text = format!("{} is not in {}.", import.file, import.directory);
            return Message::error("Restore", text).show(window, cx);
        }
        let exists = read(
            &self.session,
            self.place.reg.clone(),
            vec![(
                self.place.admin().exists().to_owned(),
                vec![import.into.clone()],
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
                    return this.run_restore(import, window, cx);
                }
                let tables = match import.existing {
                    Existing::Replace => "are replaced by the backup's",
                    Existing::Truncate => "are emptied and get the backup's rows",
                    Existing::Append => "get the backup's rows added",
                    Existing::Skip => "are left as they are",
                };
                let question = format!(
                    "Restore {} into {}? Its tables the backup holds {tables}, and its other objects are made again; this cannot be undone.",
                    import.file, import.into
                );
                let this = cx.entity().downgrade();
                Message::question("Restore", question).ask(window, cx, move |answer, window, cx| {
                    if answer == Some(0) {
                        let _ = this.update(cx, |this, cx| this.run_restore(import, window, cx));
                    }
                });
            });
        })
        .detach();
    }

    fn run_restore(&mut self, import: Import, window: &mut Window, cx: &mut Context<Self>) {
        let admin = self.place.admin();
        let Some(job) = admin.import(&import) else {
            return;
        };
        let told = format!("Restored {} from {}.", import.into, import.file);
        let problems = Arc::default();
        let job = run_job(
            &self.session,
            self.place.reg.clone(),
            admin,
            job,
            import.job.clone(),
            import.directory.clone(),
            import.log.clone(),
            Arc::clone(&problems),
        );
        let (log, directory) = (import.log, import.directory);
        launch(
            self,
            "Restore",
            told,
            window,
            cx,
            move |place, window, cx| {
                place.reload(cx);
                tell_problems("Restore", &problems, &log, &directory, window, cx);
            },
            job,
        );
    }
}

impl Render for ImportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let directory = chosen(&self.directory, cx);
        let path = path_of(&self.directories, &directory).to_owned();
        let about = match &self.about {
            About::Nothing => None,
            About::Reading => Some(muted("Reading the backup…", cx)),
            About::Missing => Some(
                div()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(format!("Not in {directory}.")),
            ),
            About::Found(bytes, holds) => {
                let size = size_text(*bytes as usize);
                Some(muted(
                    match holds {
                        Holds::Reading => format!("{size}; reading which schemas it holds…"),
                        Holds::Schemas(schemas) => format!("{size}, holding {schemas}."),
                        Holds::Unknown => format!("{size}."),
                    },
                    cx,
                ))
            }
            About::Failed(err) => Some(div().text_sm().text_color(theme.danger).child(err.clone())),
        };
        v_flex()
            .w_full()
            .gap_2()
            .child(section("Source", cx))
            .child(muted(
                "The backup file in one of the server's directories:",
                cx,
            ))
            .child(field("Directory", Select::new(&self.directory).small()))
            .child(field("", muted(path, cx)))
            .child(field("File name", Input::new(&self.file).small()))
            .children(about.map(|about| field("", about)))
            .child(field("Schema in it", Input::new(&self.from).small()))
            .child(section("Destination", cx))
            .child(field("Schema", Input::new(&self.into).small()))
            .child(field(
                "",
                muted(
                    "A schema that is not there is made, where the backup holds its user, as a DBA's backup does.",
                    cx,
                ),
            ))
            .child(field("Its tables", Select::new(&self.existing).small()))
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

#[cfg(test)]
mod tests {
    use super::{log_of, problems_text};

    #[test]
    fn logs_beside_their_files() {
        assert_eq!(log_of("HYDRO-20261025.dmp", ""), "HYDRO-20261025.log");
        assert_eq!(log_of("hydro", "_restore"), "hydro_restore.log");
        let problems: Vec<String> = (0..14).map(|n| format!("ORA-{n}")).collect();
        let text = problems_text(&problems, "x.log", "DATA_PUMP_DIR");
        assert!(text.contains("ORA-11\n… and 2 more."));
        assert!(text.ends_with("x.log in DATA_PUMP_DIR."));
    }
}
