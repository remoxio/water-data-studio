//! Tools › SQL Script: steps that choose a database, the script (a file, or
//! SQL of its own) and how it commits. It opens in a Query Analyzer, or
//! saves as a task file that `wds task` runs.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_servers::registry::ServerRegistry;
use wds_service::task::{self, Run, Task};

use crate::data_compare::Services;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::register_dialog::{field, section};
use crate::servers::{ServerId, id_of, name_of};
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, picked};
use crate::task_file;
use crate::text_file::TextFile;
use crate::wizard::{self, Card, Moves};
use crate::work_area::{Document, DocumentEvent};

pub const TITLE: &str = "SQL Script";

const STEPS: [Card; 3] = [
    Card {
        title: "Database",
        purpose: "Choose where it runs",
        picture: AppIcon::Database,
    },
    Card {
        title: "Script",
        purpose: "Choose a file or write SQL",
        picture: AppIcon::FileCode,
    },
    Card {
        title: "Options",
        purpose: "Set how it commits",
        picture: AppIcon::Settings,
    },
];

const RUNS: [(Run, &str, &str); 3] = [
    (
        Run::Each,
        "Each statement commits",
        "A statement that fails stops the script; those before it stay.",
    ),
    (
        Run::Transaction,
        "All in one transaction",
        "Committed when every statement succeeds, else rolled back.",
    ),
    (
        Run::Check,
        "Check only",
        "Run in a transaction that is always rolled back: what would fail.",
    ),
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    pub server: ServerId,
    pub database: String,
    /// The script's file; else `sql`.
    pub file: Option<PathBuf>,
    pub sql: String,
    pub run: Run,
    /// A line holding only this ends a batch; empty for the Settings'.
    pub separator: String,
}

/// The settings of the task at `path`.
pub fn settings(
    task: &task::Sql,
    path: &Path,
    registry: &ServerRegistry,
    missing: &mut Vec<String>,
) -> Settings {
    Settings {
        server: task_file::server(registry, &task.at, missing),
        database: task.database.clone(),
        file: task.file_at(path),
        sql: task.sql.clone().unwrap_or_default(),
        run: task.run,
        separator: task.separator.clone().unwrap_or_default(),
    }
}

/// The task saved at `path`: its file named from there.
fn task(settings: &Settings, at: task::Connection, path: &Path) -> Task {
    Task::Sql(task::Sql {
        at,
        database: settings.database.clone(),
        file: settings
            .file
            .as_deref()
            .map(|file| task::relative(file, path)),
        sql: settings.file.is_none().then(|| settings.sql.clone()),
        run: settings.run,
        separator: (!settings.separator.is_empty()).then(|| settings.separator.clone()),
    })
}

/// Opens the steps with `settings`, saved in `file` when they came from one.
pub fn open(
    services: Services,
    settings: Settings,
    file: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    let workspace = services.workspace.clone();
    let view = cx.new(|cx| SqlDialog::new(services, settings, file, window, cx));
    wizard::open(workspace, view, window, cx);
}

struct SqlDialog {
    services: Services,
    server: Choice,
    database: Choice,
    from_file: bool,
    path: Entity<InputState>,
    sql: Entity<EditorState>,
    run: Run,
    separator: Entity<InputState>,
    /// The task file the steps came from or were saved in.
    file: Option<PathBuf>,
    moves: Moves,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl SqlDialog {
    fn new(
        services: Services,
        settings: Settings,
        file: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let servers: Vec<SharedString> = services
            .registry
            .read(cx)
            .servers()
            .iter()
            .map(|reg| reg.name.clone().into())
            .collect();
        let name = name_of(&services.registry, &settings.server, cx);
        let databases: Vec<SharedString> = (!settings.database.is_empty())
            .then(|| settings.database.clone().into())
            .into_iter()
            .collect();
        let server = choice(&servers, &name, window, cx);
        let database = choice(&databases, &settings.database, window, cx);
        let path = settings
            .file
            .as_ref()
            .map(|f| f.display().to_string())
            .unwrap_or_default();
        let path = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("The script's file")
                .default_value(path)
        });
        let sql = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, None, cx);
            editor.set_value(settings.sql.clone(), window, cx);
            editor
        });
        let separator = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("The Settings'")
                .default_value(settings.separator.clone())
        });
        let subscriptions = vec![cx.subscribe_in(
            &server,
            window,
            |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                this.load_databases(window, cx)
            },
        )];
        let this = Self {
            services,
            server,
            database,
            from_file: settings.file.is_some() || settings.sql.is_empty(),
            path,
            sql,
            run: settings.run,
            separator,
            file,
            moves: Moves::default(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        if !settings.server.is_empty() {
            // Once shown, so a login prompt opens above the dialog.
            cx.defer_in(window, |this, window, cx| this.load_databases(window, cx));
        }
        this
    }

    fn server_id(&self, cx: &App) -> ServerId {
        id_of(&self.services.registry, &picked(&self.server, cx), cx)
    }

    /// Logs in to the server when needed, then lists its databases.
    fn load_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server_id(cx);
        let this = cx.entity().downgrade();
        let _ = self.services.servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.read_databases(window, cx));
            })
        });
    }

    fn read_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server_id(cx);
        let current = picked(&self.database, cx);
        let default = self
            .services
            .registry
            .read(cx)
            .get(&server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default();
        let Ok(done) = self
            .services
            .servers
            .update(cx, |servers, _| servers.databases(&server))
        else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let databases = match result {
                    Ok(databases) => databases,
                    Err(err) => return Message::error(TITLE, err).show(window, cx),
                };
                let items: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
                let wanted = [current, default]
                    .into_iter()
                    .find(|name| items.iter().any(|item| item.as_ref() == name));
                this.database.update(cx, |select, cx| {
                    select.set_items(items, window, cx);
                    if let Some(name) = wanted {
                        select.set_selected_value(&SharedString::from(name), window, cx);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn settings(&self, cx: &App) -> Settings {
        let path = self.path.read(cx).value().trim().to_owned();
        Settings {
            server: self.server_id(cx),
            database: picked(&self.database, cx),
            file: (self.from_file && !path.is_empty()).then(|| PathBuf::from(path)),
            sql: self.sql.read(cx).value().to_string(),
            run: self.run,
            separator: self.separator.read(cx).value().trim().to_owned(),
        }
    }

    /// What the steps before `step` still lack.
    fn missing(&self, step: usize, settings: &Settings) -> Option<&'static str> {
        if step > 0 && (settings.server.is_empty() || settings.database.is_empty()) {
            return Some("Choose the server and the database.");
        }
        if step > 1 {
            match &settings.file {
                Some(file) if !file.is_file() => return Some("The script's file is not there."),
                None if self.from_file => return Some("Choose the script's file."),
                None if settings.sql.trim().is_empty() => return Some("Write the SQL."),
                _ => {}
            }
        }
        None
    }

    fn go(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.missing(step, &self.settings(cx)) {
            return Message::warning(TITLE, text).show(window, cx);
        }
        self.moves.go(step);
        cx.notify();
    }

    fn ready(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Settings> {
        let settings = self.settings(cx);
        match self.missing(STEPS.len(), &settings) {
            Some(text) => {
                Message::warning(TITLE, text).show(window, cx);
                None
            }
            None => Some(settings),
        }
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let text = path.display().to_string();
                this.path
                    .update(cx, |input, cx| input.set_value(text, window, cx));
            });
        })
        .detach();
    }

    /// Opens the script in a Query Analyzer on the database; a file's is
    /// saved back to it.
    fn open_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.ready(window, cx) else {
            return;
        };
        let (file, text) = match &settings.file {
            Some(path) => match TextFile::read(path, None) {
                Ok((file, text)) => (Some(file), text),
                Err(err) => return Message::error(TITLE, err).show(window, cx),
            },
            None => (None, settings.sql.clone()),
        };
        let _ = self.services.workspace.update(cx, |workspace, cx| {
            let query = workspace.open_query(
                &settings.server,
                settings.database.clone(),
                None,
                &text,
                window,
                cx,
            );
            if let (Some(query), Some(file)) = (query, file) {
                query.update(cx, |query, cx| query.set_file(file, cx));
            }
        });
        wizard::done(&self.services.workspace, None, window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.ready(window, cx) else {
            return;
        };
        let at = task_file::connection(self.services.registry.read(cx), &settings.server);
        task_file::save(
            self.file.as_deref(),
            TITLE,
            // The file's path is made relative to where the task goes.
            move |path| task(&settings, at, path),
            |this, path, _, cx| {
                this.file = Some(path);
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn render_database(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(440.))
            .gap_2()
            .child(section("Where it runs", cx))
            .child(field("Server:", Select::new(&self.server)))
            .child(field("Database:", Select::new(&self.database)))
    }

    fn render_script(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let from_file = self.from_file;
        v_flex()
            .size_full()
            .gap_2()
            .child(
                // Kept its own height on a page that fills the step.
                div().flex_none().child(
                    RadioGroup::horizontal("source")
                        .child(Radio::new("from-file").label("A script file"))
                        .child(Radio::new("from-sql").label("SQL written here"))
                        .selected_index(Some(!from_file as usize))
                        .on_click(cx.listener(|this, ix: &usize, _, cx| {
                            this.from_file = *ix == 0;
                            cx.notify();
                        })),
                ),
            )
            .map(|page| match from_file {
                true => {
                    page.child(field(
                        "File:",
                        h_flex()
                            .gap_1()
                            .child(div().flex_1().min_w_0().child(Input::new(&self.path)))
                            .child(Button::new("browse").outline().label("Browse…").on_click(
                                cx.listener(|this, _, window, cx| this.browse(window, cx)),
                            )),
                    ))
                }
                false => page.child(Editor::new(&self.sql).flex_1().w_full()),
            })
    }

    fn render_options(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let selected = RUNS.iter().position(|(run, _, _)| *run == self.run);
        let radios = RUNS
            .iter()
            .enumerate()
            .fold(RadioGroup::vertical("run"), |group, (ix, (_, label, _))| {
                group.child(Radio::new(("run", ix)).label(*label))
            });
        let about = selected.map(|ix| RUNS[ix].2).unwrap_or_default();
        h_flex()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .gap_2()
                    .child(section("How it commits", cx))
                    .child(radios.selected_index(selected).on_click(cx.listener(
                        |this, ix: &usize, _, cx| {
                            this.run = RUNS[*ix].0;
                            cx.notify();
                        },
                    )))
                    .child(div().text_sm().text_color(muted).child(about))
                    .child(div().text_sm().text_color(muted).child(
                        "wds task runs it so; in the Query Analyzer it runs as you run it there.",
                    )),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_2()
                    .child(section("Batches", cx))
                    .child(field("Separator:", Input::new(&self.separator).w(px(160.)))),
            )
    }
}

impl Render for SqlDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let page = match self.moves.current {
            0 => self.render_database(cx).into_any_element(),
            1 => self.render_script(cx).into_any_element(),
            _ => self.render_options(cx).into_any_element(),
        };
        let go: wizard::Go<Self> = |this, step, window, cx| this.go(step, window, cx);
        let header = wizard::header(&STEPS, self.moves, false, go, cx);
        let [back, next] = wizard::back_next(self.moves, STEPS.len(), false, go, cx);
        let status = div()
            .text_sm()
            .text_color(muted)
            .truncate()
            .children(self.file.as_ref().map(|file| file.display().to_string()));
        let last = self.moves.at_last(STEPS.len());
        let buttons = vec![
            back.into_any_element(),
            next.into_any_element(),
            Button::new("save")
                .outline()
                .label("Save…")
                .min_w(px(80.))
                .disabled(!last)
                .tooltip("Save as a task, to open again or run with wds task")
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                .into_any_element(),
            Button::new("open")
                .primary()
                .label("Open")
                .min_w(px(80.))
                .disabled(!last)
                .tooltip("Open in a Query Analyzer on the database")
                .on_click(cx.listener(|this, _, window, cx| this.open_query(window, cx)))
                .into_any_element(),
            wizard::cancel(false, cx).into_any_element(),
        ];
        let moves = self.moves;
        wizard::frame(
            header,
            page,
            moves,
            false,
            status,
            buttons,
            border,
            &self.focus,
        )
    }
}

impl EventEmitter<DocumentEvent> for SqlDialog {}

impl Focusable for SqlDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for SqlDialog {
    fn title(&self, _: &App) -> SharedString {
        wizard::title(TITLE, self.file.as_deref())
    }

    fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    fn file_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        wizard::file_moved(&mut self.file, from, to);
        cx.notify();
    }
}
