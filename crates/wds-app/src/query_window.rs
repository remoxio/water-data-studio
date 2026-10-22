//! Query Analyzer: toolbars, an SQL editor, and the results of a run.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{HandleEdge, resize_handle};
use gpui_kit::component::animation::ease_in_out_cubic;

use gpui_kit::component::button::{Button, ButtonVariants, Toggle, ToggleVariants};
use gpui_kit::component::input::{
    Copy, Cut, Editor, EditorState, Input, InputEvent, InputState, NumberInput, Paste, Position,
    Redo, Replace, Search, SelectAll, Undo,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{DataTable, TableDelegate, TableState};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{
    ActiveTheme, Icon, IndexPath, Sizable, WindowExt, h_flex, resize_handle_appearance, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::{Dialect, ServerOutput};
use wds_jdbc::{Connection, ResultTable, StatementResult};

use crate::completion::{Location, SqlCompletions};
use crate::icons::AppIcon;
use crate::menus::{
    CopyWithHeaders, Execute, Pending, QUERY_WINDOW, RefreshAutoSchema, ResultsGrid, ResultsHidden,
    ResultsText, ResultsToggle, ToLowerCase, ToUpperCase, ToggleAutoComplete,
};
use crate::message::Message;
use crate::options::{self, Options};
use crate::output_text::{self, OutputText};
use crate::result_grid::{self, ResultGrid};
use crate::servers::Registration;
use crate::servers_panel::{ServersPanel, error_text};
use crate::session::{self, Session};
use crate::sql_highlighter;
use crate::toolbar::{self, separator, toolbar};
use crate::tree_row::DraggedObjects;
use crate::work_area::{Document, DocumentEvent};

enum Tool {
    Button {
        icon: AppIcon,
        tint: Tint,
        label: &'static str,
        action: Box<dyn Action>,
        /// Key context of the action's shortcut.
        context: Option<&'static str>,
    },
    /// A button that stays pressed while `on`.
    Toggle {
        icon: AppIcon,
        tint: Tint,
        label: &'static str,
        action: Box<dyn Action>,
        on: bool,
    },
    Separator,
}

impl Tool {
    fn tint(mut self, to: Tint) -> Self {
        if let Tool::Button { tint, .. } | Tool::Toggle { tint, .. } = &mut self {
            *tint = to;
        }
        self
    }
}

/// The colour of a tool's icon, from the theme; Neutral keeps the
/// foreground.
#[derive(Clone, Copy)]
enum Tint {
    Neutral,
    Blue,
    Cyan,
    Green,
    Red,
    Orange,
    BlueGreen,
    Amber,
    Purple,
}

impl Tint {
    fn color(self, cx: &App) -> Option<Hsla> {
        let theme = cx.theme();
        let hue = |color: Hsla, degrees: f32| Hsla {
            h: degrees / 360.,
            ..color
        };
        Some(match self {
            Tint::Neutral => return None,
            Tint::Blue => theme.blue,
            Tint::Cyan => theme.cyan,
            Tint::Green => theme.green,
            Tint::Red => theme.red,
            Tint::Orange => hue(theme.yellow, 30.),
            Tint::BlueGreen => hue(theme.cyan, 165.),
            Tint::Amber => theme.yellow,
            Tint::Purple => hue(theme.magenta, 270.),
        })
    }
}

fn tool(icon: AppIcon, label: &'static str, action: impl Action) -> Tool {
    Tool::Button {
        icon,
        tint: Tint::Neutral,
        label,
        action: Box::new(action),
        context: None,
    }
}

/// An editor action, bound in the editor's key context.
fn edit(icon: AppIcon, label: &'static str, action: impl Action) -> Tool {
    Tool::Button {
        icon,
        tint: Tint::Neutral,
        label,
        action: Box::new(action),
        context: Some("Input"),
    }
}

/// The menu bar's item `menu › item`, so it shows the same shortcut.
fn pending(icon: AppIcon, label: &'static str, menu: &'static str, item: &'static str) -> Tool {
    tool(
        icon,
        label,
        Pending {
            menu: menu.into(),
            item: item.into(),
        },
    )
}

fn first_row() -> Vec<Tool> {
    use AppIcon as I;
    use Tint::*;
    use Tool::Separator as Sep;
    vec![
        pending(I::FilePlus, "New Query", "File", "New in Current Window").tint(Blue),
        pending(
            I::FolderOpen,
            "Open Script",
            "File",
            "Open in Current Window",
        ),
        pending(I::Save, "Save Query", "File", "Save"),
        pending(I::FileExport, "Save Query As", "File", "Save As..."),
        pending(I::FileDown, "Save Results", "File", "Save Results").tint(Cyan),
        Sep,
        pending(I::Printer, "Print", "File", "Print"),
        Sep,
        pending(
            I::SelectAll,
            "Select Block",
            "Query Analyzer",
            "Select Block",
        )
        .tint(Blue),
        edit(I::Scissors, "Cut", Cut),
        edit(I::Copy, "Copy", Copy),
        edit(I::ClipboardText, "Paste", Paste),
        Sep,
        edit(I::Undo2, "Undo", Undo),
        tool(I::Redo2, "Redo", Redo),
        Sep,
        tool(I::Search, "Find", Search),
        tool(I::Replace, "Replace", Replace).tint(Blue),
        Sep,
        tool(I::CaseLower, "To Lower Case", ToLowerCase).tint(Orange),
        tool(I::CaseUpper, "To Upper Case", ToUpperCase).tint(Orange),
    ]
}

fn second_row(auto_complete: bool) -> Vec<Tool> {
    use AppIcon as I;
    use Tint::*;
    use Tool::Separator as Sep;
    vec![
        pending(I::Brackets, "Parse", "Query", "Parse").tint(Blue),
        tool(I::Play, "Execute", Execute).tint(Green),
        pending(
            I::PlayerSkipForward,
            "Execute Current",
            "Query",
            "Execute Current",
        )
        .tint(Green),
        pending(I::FilePen, "Execute Edit", "Query", "Execute Edit").tint(Green),
        pending(I::BinaryTree, "Execute Explain", "Query", "Execute Explain").tint(Cyan),
        pending(I::PlayerStop, "Stop", "Query", "Stop").tint(Red),
        Sep,
        pending(I::Bolt, "Auto Commit", "Query", "Auto Commit").tint(BlueGreen),
        pending(I::CircleCheck, "Commit", "Query", "Commit").tint(Green),
        pending(I::Rotate2, "Rollback", "Query", "Rollback").tint(Orange),
        Sep,
        pending(I::RefreshCw, "Reconnect", "Query", "Reconnect").tint(Blue),
        pending(I::PlugOff, "Disconnect", "Query", "Disconnect").tint(Red),
        pending(
            I::Database,
            "Change Server Connection",
            "Query",
            "Change Server",
        )
        .tint(Blue),
        Sep,
        Tool::Toggle {
            icon: I::Wand,
            tint: Cyan,
            label: "Auto Complete",
            action: Box::new(ToggleAutoComplete),
            on: auto_complete,
        },
        pending(
            I::LayersLinked,
            "Auto Complete On All Schemas",
            "Query",
            "Auto On All Schemas",
        )
        .tint(Cyan),
        tool(I::Schema, "Refresh Auto Schema", RefreshAutoSchema).tint(Blue),
        Sep,
        pending(
            I::Variable,
            "Parameterized Script",
            "Query Analyzer",
            "Parameterized Script",
        )
        .tint(Blue),
        Sep,
        pending(I::ShieldLock, "Data Masking", "Tools", "Data Masking").tint(Amber),
        Sep,
        pending(
            I::Sparkles,
            "Generate SQL With AI",
            "Query Analyzer",
            "Generate SQL With AI",
        )
        .tint(Purple),
    ]
}

enum Outcome {
    Rows {
        table: ResultTable,
        millis: u128,
    },
    Count {
        count: i64,
        millis: u128,
    },
    Error {
        message: String,
    },
    /// A notice, a PRINT, a warning.
    Message {
        text: String,
    },
}

/// A result's Export, its menu right-aligned under it.
fn export_button(ix: usize, window: WeakEntity<QueryWindow>) -> impl IntoElement {
    let button = px((toolbar::ICON / 0.75).round());
    Button::new(("export", ix))
        .ghost()
        .with_size(gpui_kit::component::Size::Size(button))
        .icon(Icon::new(AppIcon::FileExport))
        .tooltip("Export")
        .dropdown_menu(move |menu, _, _| {
            let item = |label: &'static str, format: Format| {
                let window = window.clone();
                PopupMenuItem::new(label).on_click(move |_, win, cx| {
                    let _ = window.update(cx, |this, cx| this.export(ix, format, win, cx));
                })
            };
            menu.item(item("Export to CSV…", Format::Csv))
                .item(item("Export to Excel…", Format::Excel))
                .item(item("Export to JSON…", Format::Json))
                .item(item("Export to XML…", Format::Xml))
        })
        .anchor(Anchor::TopRight)
}

/// The selected cells as text, onto the clipboard.
fn copy(grid: &Entity<TableState<ResultGrid>>, headers: bool, cx: &mut App) {
    if let Some(text) = result_grid::selected_text(grid.read(cx), headers, cx) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}

/// What runs once the databases are listed.
type Then = Box<dyn FnOnce(&mut QueryWindow, &mut Window, &mut Context<QueryWindow>)>;

/// A file a result is exported as.
#[derive(Clone, Copy)]
enum Format {
    Csv,
    Excel,
    Json,
    Xml,
}

/// How results show: not at all, as grids, or as text.
#[derive(Clone, Copy, PartialEq)]
enum Output {
    Hidden,
    Grid,
    Text,
}

/// In the switch's order.
const OUTPUTS: [Output; 3] = [Output::Hidden, Output::Grid, Output::Text];

/// How long the results take to slide in or out.
const SLIDE: Duration = Duration::from_millis(220);
/// The results' height, kept for the next window.
const RESULTS_HEIGHT: &str = "query.results_height";
const DEFAULT_RESULTS_HEIGHT: f32 = 320.;
const MIN_RESULTS: f32 = 80.;
const MIN_EDITOR: f32 = 80.;

/// What the results' resize handle drags; it draws nothing.
#[derive(Clone)]
struct ResizeResults;

impl Render for ResizeResults {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The rows a grid of several shows before it scrolls.
const STACKED_ROWS: usize = 10;

/// What the servers keep for themselves, not to open a window in.
const SYSTEM_DATABASES: [&str; 4] = ["information_schema", "mysql", "performance_schema", "sys"];

/// The database every server of the dialect has; empty where there is none
/// to pick: MySQL's schemas, Oracle's one service.
fn own_database(dialect: Option<Dialect>) -> &'static str {
    match dialect {
        Some(Dialect::SqlServer) => "master",
        Some(Dialect::Postgres) => "postgres",
        Some(Dialect::Sqlite) => "main",
        _ => "",
    }
}

struct ResultView {
    /// What follows the record count: `(more available) [Time: 12ms]`.
    timing: String,
    grid: Entity<TableState<ResultGrid>>,
    /// Shows the rows with a value that has its text.
    filter: Entity<InputState>,
    _filtering: Subscription,
}

impl ResultView {
    fn summary(&self, cx: &App) -> String {
        let (shown, total) = self.grid.read(cx).delegate().counts();
        match shown == total {
            true => format!("{total} record(s){}", self.timing),
            false => format!("{shown} of {total} record(s){}", self.timing),
        }
    }
}

pub struct QueryWindow {
    title: String,
    servers: WeakEntity<ServersPanel>,
    server: String,
    database: String,
    schema: Option<String>,
    login: String,
    /// Set when the window logs in as another user than the Servers panel.
    password: Option<String>,
    /// The server's databases; picking one connects the next run to it.
    databases: Entity<SelectState<Vec<SharedString>>>,
    editor: Entity<EditorState>,
    max_results: Entity<InputState>,
    /// The window's own connection, opened on the first run.
    session: Option<Session>,
    running: bool,
    status: Option<SharedString>,
    results: Vec<ResultView>,
    /// The Messages tab's lines, with whether each tells of an error.
    messages: Vec<(String, bool)>,
    /// Results as text instead of grids, all in one page with the messages.
    output: Output,
    /// Grid or Text, as last shown: what showing the hidden results shows.
    shown: Output,
    /// How tall the results are when shown; every window starts as the
    /// last was left.
    results_height: f32,
    /// The results are being resized by their handle.
    resizing: Rc<Cell<bool>>,
    /// The split's height when last drawn, which the results leave the
    /// editor room in.
    split_height: Rc<Cell<f32>>,
    /// Each show or hide slides the results anew.
    slides: usize,
    /// Hidden, and slid out of sight: not drawn at all.
    results_gone: bool,
    /// Where a result was exported last.
    export_folder: Option<PathBuf>,
    messages_text: OutputText,
    results_text: OutputText,
    /// Results (0) or Messages (1).
    result_tab: usize,
    /// The server's SQL; `None` for servers WDS cannot browse yet.
    dialect: Option<Dialect>,
    completions: Option<Rc<SqlCompletions>>,
    _subscriptions: [Subscription; 3],
}

impl QueryWindow {
    /// Text inserted before the editor first draws is not highlighted, so
    /// the initial text comes here.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        servers: WeakEntity<ServersPanel>,
        server: String,
        title: String,
        login: String,
        database: String,
        schema: Option<String>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dialect = servers
            .upgrade()
            .and_then(|servers| servers.read(cx).server_type(&server).map(str::to_owned))
            .and_then(|ty| crate::servers::dialect(&ty));
        // Never none: the registered one, else the one every such server has.
        let database = match database {
            database if !database.is_empty() => database,
            _ => servers
                .upgrade()
                .and_then(|servers| servers.read(cx).registered_database(&server))
                .filter(|registered| !registered.is_empty())
                .unwrap_or_else(|| own_database(dialect).to_owned()),
        };
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                .default_value(text.to_owned());
            sql_highlighter::install(&mut editor, dialect, cx);
            editor.set_cursor_position(Position::new(0, 0), window, cx);
            editor
        });
        let changes = cx.subscribe(&editor, |_, _, event, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        let completions = dialect.map(|dialect| {
            let completions = Rc::new(SqlCompletions::new(
                servers.clone(),
                dialect,
                Location {
                    server: server.clone(),
                    database: database.clone(),
                    schema: schema.clone(),
                },
            ));
            completions.preload(cx);
            editor.update(cx, |editor, _| {
                let lsp = editor.lsp_mut();
                lsp.completion_provider = Some(completions.clone());
                lsp.completion_menu.max_width = px(360.);
            });
            completions
        });
        let options = cx.observe_global::<Options>(|_, cx| cx.notify());
        let current: SharedString = database.clone().into();
        let databases = cx
            .new(|cx| SelectState::new(vec![current.clone()], Some(IndexPath::new(0)), window, cx));
        let picked = cx.subscribe(&databases, |this, _, event, cx| {
            if let SelectEvent::Confirm(Some(database)) = event {
                this.use_database(database.to_string(), cx);
            }
        });
        Self {
            title,
            servers,
            server,
            database,
            schema,
            login,
            password: None,
            databases,
            editor,
            max_results: cx.new(|cx| InputState::new(window, cx).placeholder("Max Results")),
            session: None,
            running: false,
            status: None,
            results: Vec::new(),
            messages: Vec::new(),
            output: Output::Grid,
            shown: Output::Grid,
            results_height: cx
                .global::<Options>()
                .number(RESULTS_HEIGHT)
                .map_or(DEFAULT_RESULTS_HEIGHT, |h| h as f32),
            resizing: Rc::new(Cell::new(false)),
            split_height: Rc::new(Cell::new(0.)),
            slides: 0,
            results_gone: false,
            export_folder: None,
            messages_text: OutputText::new(window, cx),
            results_text: OutputText::new(window, cx),
            result_tab: 0,
            dialect,
            completions,
            _subscriptions: [changes, picked, options],
        }
    }

    /// Runs as `self.login` with `password` instead of the Servers panel's
    /// login, on `session`, which is logged in already.
    pub fn run_as(&mut self, password: String, session: Session) {
        self.password = Some(password);
        self.session = Some(session);
    }

    /// Lists the server's databases, asking for its login first when `ask`
    /// and it has none; `then` runs once they are listed, or cannot be.
    pub(crate) fn load_databases(
        &mut self,
        ask: bool,
        then: Option<Then>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !ask {
            return self.read_databases(then, window, cx);
        }
        let (this, server) = (cx.entity().downgrade(), self.server.clone());
        let _ = self.servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.read_databases(then, window, cx));
            })
        });
    }

    /// Fills the Database list; with none chosen yet, the first database
    /// that is not the server's own is.
    fn read_databases(&mut self, then: Option<Then>, window: &mut Window, cx: &mut Context<Self>) {
        let listed = self
            .servers
            .update(cx, |servers, _| servers.databases(&self.server));
        let Ok(listed) = listed else {
            if let Some(then) = then {
                then(self, window, cx);
            }
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let names = listed.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Ok(mut names) = names {
                    if this.database.is_empty() {
                        let first = names
                            .iter()
                            .find(|name| !SYSTEM_DATABASES.contains(&name.to_lowercase().as_str()))
                            .or(names.first());
                        if let Some(first) = first.cloned() {
                            this.use_database(first, cx);
                        }
                    }
                    if !this.database.is_empty() && !names.contains(&this.database) {
                        names.push(this.database.clone());
                    }
                    let names: Vec<SharedString> = names.into_iter().map(Into::into).collect();
                    let current = SharedString::from(this.database.clone());
                    this.databases.update(cx, |select, cx| {
                        select.set_items(names, window, cx);
                        select.set_selected_value(&current, window, cx);
                    });
                }
                if let Some(then) = then {
                    then(this, window, cx);
                }
            });
        })
        .detach();
    }

    /// The schema belongs to the old database, and the connection too.
    fn use_database(&mut self, database: String, cx: &mut Context<Self>) {
        if database != self.database {
            if let Some(completions) = &self.completions {
                completions.set_database(database.clone(), cx);
            }
            self.database = database;
            self.schema = None;
            self.session = None;
            cx.notify();
        }
    }

    /// Runs the whole script, as Execute does.
    pub(crate) fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.execute(&Execute, window, cx);
    }

    /// Runs the selection, or the whole script, batch by batch.
    fn execute(&mut self, _: &Execute, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let editor = self.editor.read(cx);
        let text = editor.value();
        let selected = editor.selected_range();
        let script = match text.get(selected) {
            Some(selection) if !selection.trim().is_empty() => selection.to_owned(),
            _ => text.to_string(),
        };
        let separator = cx.global::<Options>().separator_for(self.dialect);
        let mut batches = wds_catalog::batches(&script, &separator);
        if let Some(dialect) = self.dialect {
            batches = batches.iter().flat_map(|b| dialect.statements(b)).collect();
        }
        if batches.is_empty() {
            return;
        }
        let max_rows = self
            .max_results
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|rows| *rows > 0);
        let (server, database) = (self.server.clone(), self.database.clone());
        let reg = self
            .servers
            .update(cx, |servers, _| match &self.password {
                Some(password) => {
                    servers.registration_as(&server, &database, &self.login, password)
                }
                None => servers.registration_for(&server, &database),
            })
            .ok()
            .flatten();
        // Without a login yet, asked for, then run.
        let Some(reg) = reg else {
            let run: Then = Box::new(|this, window, cx| this.execute(&Execute, window, cx));
            return self.load_databases(true, Some(run), window, cx);
        };
        let started = chrono::Local::now();
        let output = self.dialect.and_then(Dialect::server_output);
        let done = self
            .session
            .get_or_insert_with(Session::new)
            .run(move |conn| run_script(conn, &reg, batches, max_rows, output));
        self.running = true;
        self.status = Some("Executing…".into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcomes = done.await.unwrap_or_else(|_| {
                vec![Outcome::Error {
                    message: "The connection thread stopped unexpectedly.".into(),
                }]
            });
            let _ = this.update_in(cx, |this, window, cx| {
                this.show(started, outcomes, window, cx)
            });
        })
        .detach();
    }

    fn show(
        &mut self,
        started: chrono::DateTime<chrono::Local>,
        outcomes: Vec<Outcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.running = false;
        let total = (chrono::Local::now() - started).num_milliseconds();
        let stamp = started.format("%Y-%m-%d %H:%M:%S");
        let errors = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Outcome::Error { .. }))
            .count();
        let summary = match errors {
            0 => "No Errors".to_owned(),
            n => format!("{n} Error(s)"),
        };
        self.status =
            Some(format!("[{stamp}] Script executed - {summary} [Time: {total}ms]").into());
        self.results.clear();
        self.messages.clear();
        // The text page: each result as text, between the messages.
        let mut text: Vec<(String, bool)> = Vec::new();
        for outcome in outcomes {
            match outcome {
                Outcome::Rows { table, millis } => {
                    let count = table.rows.len();
                    let more = if table.truncated {
                        " (more available)"
                    } else {
                        ""
                    };
                    let told = format!("{count} record(s) selected{more} [Time: {millis}ms]");
                    text.extend(
                        output_text::table_lines(&table)
                            .into_iter()
                            .map(|l| (l, false)),
                    );
                    text.push((String::new(), false));
                    text.push((told.clone(), false));
                    text.push((String::new(), false));
                    self.messages.push((told, false));
                    let grid = cx.new(|cx| {
                        TableState::new(ResultGrid::new(table), window, cx).cell_selectable(true)
                    });
                    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
                    let filtered = grid.clone();
                    let filtering = cx.subscribe(&filter, move |_, filter, event, cx| {
                        if let InputEvent::Change = event {
                            let text = filter.read(cx).value().to_string();
                            filtered.update(cx, |grid, cx| {
                                grid.clear_selection(cx);
                                grid.delegate_mut().set_filter(&text);
                                grid.refresh(cx);
                            });
                            cx.notify();
                        }
                    });
                    self.results.push(ResultView {
                        timing: format!("{more} [Time: {millis}ms]"),
                        grid,
                        filter,
                        _filtering: filtering,
                    });
                }
                Outcome::Count { count, millis } => {
                    let told = format!("{count} record(s) affected [Time: {millis}ms]");
                    text.push((told.clone(), false));
                    text.push((String::new(), false));
                    self.messages.push((told, false));
                }
                Outcome::Error { message } => {
                    for line in message.lines() {
                        text.push((line.to_owned(), true));
                    }
                    text.push((String::new(), false));
                    self.messages.push((message, true));
                }
                Outcome::Message { text: told } => {
                    text.push((told.clone(), false));
                    self.messages.push((told, false));
                    continue;
                }
            }
            self.messages.push((String::new(), false));
        }
        let executed = format!("[Executed: {stamp}] [Execution: {total}ms]");
        text.push((executed.clone(), false));
        self.messages.push((executed, false));
        // An error's lines are red each, as they are shown.
        let messages: Vec<(String, bool)> = self
            .messages
            .iter()
            .flat_map(|(message, error)| {
                let lines: Vec<(String, bool)> = match message.as_str() {
                    "" => vec![(String::new(), false)],
                    message => message.lines().map(|l| (l.to_owned(), *error)).collect(),
                };
                lines
            })
            .collect();
        self.messages_text.set(&messages, window, cx);
        self.results_text.set(&text, window, cx);
        self.result_tab = if errors > 0 && self.results.is_empty() {
            1
        } else {
            0
        };
        cx.notify();
    }

    fn render_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        if self.messages.is_empty() {
            return div().size_full().bg(theme.muted).into_any_element();
        }
        let text = |output: &OutputText| {
            div()
                .flex_1()
                .min_h_0()
                .child(Editor::new(&output.editor).readonly(true).size_full())
                .into_any_element()
        };
        let as_text = self.output == Output::Text;
        let page = match (as_text, self.result_tab) {
            (true, _) => text(&self.results_text),
            (false, 0) => self.render_grids(cx),
            (false, _) => text(&self.messages_text),
        };
        let tabs: &[&str] = if as_text {
            &["Results"]
        } else {
            &["Results", "Messages"]
        };
        v_flex()
            .size_full()
            .child(
                TabBar::new("results")
                    .underline()
                    .small()
                    .px_2()
                    .selected_index(if as_text { 0 } else { self.result_tab })
                    .children(tabs.iter().map(|label| Tab::new().label(*label)))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.result_tab = *ix;
                        cx.notify();
                    })),
            )
            .child(page)
            .into_any_element()
    }

    /// The result sets one below the other, each grid as tall as its rows up
    /// to [`STACKED_ROWS`]; one alone fills the page.
    fn render_grids(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let alone = self.results.len() == 1;
        let row = gpui_kit::component::Size::Small.table_row_height();
        let grids = self.results.iter().enumerate().map(|(ix, result)| {
            let rows = result
                .grid
                .read(cx)
                .delegate()
                .rows_count(cx)
                .clamp(1, STACKED_ROWS);
            let grid = DataTable::new(&result.grid)
                .stripe(true)
                .column_lines(true)
                .small();
            v_flex()
                .when(alone, |result| result.flex_1().min_h_0())
                // Framed apart, so its own scrollbar is not the page's.
                .when(!alone, |result| {
                    result
                        .flex_none()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .overflow_hidden()
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &Copy, _, cx| copy(&grid, false, cx)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &CopyWithHeaders, _, cx| copy(&grid, true, cx)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &SelectAll, _, cx| grid.update(cx, result_grid::select_all)
                })
                .child(
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .when(!alone, |summary| {
                            summary
                                .bg(theme.muted)
                                .border_b_1()
                                .border_color(theme.border)
                        })
                        .child(div().flex_1().child(result.summary(cx)))
                        .child(
                            div()
                                .w(px(200.))
                                .child(Input::new(&result.filter).small().cleanable(true)),
                        )
                        .child(export_button(ix, cx.entity().downgrade())),
                )
                .child(if alone {
                    grid.into_any_element()
                } else {
                    // The header, the rows and room for the scrollbar.
                    div()
                        .flex_none()
                        .h(row * (rows + 1) as f32 + px(16.))
                        .child(grid)
                        .into_any_element()
                })
        });
        let page = v_flex().id("grids").flex_1().min_h_0();
        if alone {
            page.children(grids).into_any_element()
        } else {
            // The page's scrollbar keeps a gutter of its own on the right.
            page.gap_3()
                .p_2()
                .pr_5()
                .children(grids)
                .overflow_y_scrollbar()
                .into_any_element()
        }
    }

    /// Slides the results in or out when they are shown or hidden.
    fn show_output(&mut self, output: Output, cx: &mut Context<Self>) {
        let hide = output == Output::Hidden;
        if hide != (self.output == Output::Hidden) {
            self.slides += 1;
            self.results_gone = false;
            if hide {
                let slide = self.slides;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SLIDE).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.slides == slide {
                            this.results_gone = true;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        if !hide {
            self.shown = output;
        }
        self.output = output;
        cx.notify();
    }

    /// Hides the results, or shows them as they were last shown.
    fn toggle_output(&mut self, cx: &mut Context<Self>) {
        let output = match self.output {
            Output::Hidden => self.shown,
            _ => Output::Hidden,
        };
        self.show_output(output, cx);
    }

    /// The results' height for the pointer at `y` over a split of `bounds`,
    /// the editor and the results each keeping some room.
    fn resize_results(&mut self, y: Pixels, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let height = f32::from(bounds.bottom() - y);
        let most = (f32::from(bounds.size.height) - MIN_EDITOR).max(MIN_RESULTS);
        self.results_height = height.clamp(MIN_RESULTS, most);
        cx.notify();
    }

    /// Keeps the results' height for the windows to come.
    fn keep_results_height(&mut self, cx: &mut Context<Self>) {
        let height = self.results_height as f64;
        cx.update_global::<Options, _>(|options, _| {
            options.keep_number(RESULTS_HEIGHT, height);
            let _ = options.save();
        });
    }

    /// The editor above the results, with a handle to drag between them;
    /// the results slide in and out as they are shown and hidden.
    fn render_split(
        &self,
        editor: AnyElement,
        results: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let hidden = self.output == Output::Hidden;
        let room = self.split_height.get();
        let height = match room > 0. {
            true => self
                .results_height
                .min((room - MIN_EDITOR).max(MIN_RESULTS)),
            false => self.results_height,
        };
        let (from, to) = if hidden { (height, 0.) } else { (0., height) };
        let resizing = self.resizing.clone();
        let panel = div()
            .id(("query-results", cx.entity_id()))
            .relative()
            .flex_none()
            .w_full()
            .h(px(to))
            .overflow_hidden()
            .child(
                div().size_full().p_1().child(
                    div()
                        .size_full()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .overflow_hidden()
                        .child(results),
                ),
            )
            .when(!hidden, |panel| {
                panel.child(
                    resize_handle::<ResizeResults, ResizeResults>(
                        ("query-results-handle", cx.entity_id()),
                        Axis::Vertical,
                    )
                    .with_appearance(resize_handle_appearance())
                    .inside(HandleEdge::Leading)
                    .on_drag(ResizeResults, move |info, _, _, cx| {
                        cx.stop_propagation();
                        resizing.set(true);
                        cx.new(|_| (*info).clone())
                    }),
                )
            });
        let panel = match self.slides {
            // As it was left: no slide on opening.
            0 => panel.into_any_element(),
            slide => panel
                .with_animation(
                    ("query-results-slide", slide),
                    Animation::new(SLIDE).with_easing(ease_in_out_cubic),
                    move |panel, delta| panel.h(px(from + (to - from) * delta)),
                )
                .into_any_element(),
        };
        // The pointer anywhere in the window drives a resize begun on the
        // handle.
        let this = cx.entity().downgrade();
        let (resizing, split_height) = (self.resizing.clone(), self.split_height.clone());
        let tracker = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                split_height.set(f32::from(bounds.size.height));
                let moving = this.clone();
                let held = resizing.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && held.get() {
                        let _ = moving.update(cx, |this, cx| {
                            this.resize_results(event.position.y, bounds, cx)
                        });
                    }
                });
                let released = this.clone();
                let held = resizing.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && held.replace(false) {
                        let _ = released.update(cx, |this, cx| this.keep_results_height(cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .child(tracker)
            .child(div().flex_1().min_h_0().child(editor))
            .when(!self.results_gone, |split| split.child(panel))
            .into_any_element()
    }

    /// Results hidden, as grids or as text.
    fn render_output_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let primary = cx.theme().primary;
        let tab = |label: &'static str, icon: AppIcon, on: bool| {
            let icon = Icon::new(icon).size(px(toolbar::ICON));
            Tab::new().child(
                h_flex()
                    .gap_1p5()
                    .child(if on { icon.text_color(primary) } else { icon })
                    .child(label),
            )
        };
        TabBar::new("output")
            .segmented()
            .small()
            .selected_index(OUTPUTS.iter().position(|o| *o == self.output).unwrap_or(1))
            .child(tab(
                "Hidden",
                AppIcon::EyeOff,
                self.output == Output::Hidden,
            ))
            .child(tab("Grid", AppIcon::Table, self.output == Output::Grid))
            .child(tab("Text", AppIcon::AlignLeft, self.output == Output::Text))
            .on_click(cx.listener(|this, ix: &usize, _, cx| this.show_output(OUTPUTS[*ix], cx)))
    }

    /// Saves result `ix`'s rows as shown, as CSV, an Excel workbook or JSON.
    fn export(&mut self, ix: usize, format: Format, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        let grid = result.grid.clone();
        let extension = match format {
            Format::Csv => "csv",
            Format::Excel => "xlsx",
            Format::Json => "json",
            Format::Xml => "xml",
        };
        let name = match self.results.len() {
            1 => format!("result.{extension}"),
            _ => format!("result-{}.{extension}", ix + 1),
        };
        let folder = self
            .export_folder
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    let text = format!("The save dialog did not open: {err}");
                    let _ = this.update_in(cx, |_, window, cx| {
                        Message::error("Export", text).show(window, cx)
                    });
                    return;
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.export_folder = path.parent().map(Path::to_path_buf);
                let grid = grid.read(cx).delegate();
                let text =
                    |text: String| std::fs::write(&path, text).map_err(|err| err.to_string());
                let written = match format {
                    Format::Csv => text(result_grid::csv(grid)),
                    Format::Excel => result_grid::write_xlsx(grid, &path),
                    Format::Json => text(result_grid::json(grid)),
                    Format::Xml => text(result_grid::xml(grid)),
                };
                match written {
                    Ok(()) => {
                        let text = format!("Saved to {}", path.display());
                        window.push_notification(Notification::info(text), cx);
                    }
                    Err(err) => {
                        let text = format!("{} could not be saved: {err}", path.display());
                        Message::error("Export", text).show(window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// At the caret; the caret and the top of the view go to the script's
    /// first line.
    pub fn insert_script(&mut self, script: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.value();
            let at = editor.selected_range().start;
            let before = text.get(..at).unwrap_or_default();
            let row = before.matches('\n').count();
            let (script, row) = if before.is_empty() || before.ends_with('\n') {
                (script.to_owned(), row)
            } else {
                (format!("\n{script}"), row + 1)
            };
            editor.insert(script, window, cx);
            editor.set_cursor_position(Position::new(row as u32, 0), window, cx);
            if let Some(line_height) = editor.line_height() {
                editor.set_scroll_offset(point(px(0.), -line_height * row as f32), cx);
            }
        });
        cx.notify();
    }

    /// Objects dragged from the tree go where they are dropped: a click
    /// there first puts the caret in place, after the drop has finished.
    fn drop_objects(
        &mut self,
        objects: &DraggedObjects,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = objects.text.to_string();
        let position = window.mouse_position();
        let editor = self.editor.clone();
        window.defer(cx, move |window, cx| {
            let (button, modifiers) = (MouseButton::Left, Modifiers::default());
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                }),
                cx,
            );
            editor.update(cx, |editor, cx| {
                let cursor = editor.cursor();
                editor.set_selected_range(cursor..cursor, cx);
                editor.insert(text, window, cx);
                editor.focus(window, cx);
            });
        });
    }

    /// The selection, or else the word at the caret, in upper or lower case.
    fn change_case(&mut self, upper: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.value().to_string();
            let mut range = editor.selected_range();
            if range.is_empty() {
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let before: usize = text[..range.start]
                    .chars()
                    .rev()
                    .take_while(|c| word(*c))
                    .map(char::len_utf8)
                    .sum();
                let after: usize = text[range.end..]
                    .chars()
                    .take_while(|c| word(*c))
                    .map(char::len_utf8)
                    .sum();
                range = range.start - before..range.end + after;
            }
            if range.is_empty() {
                return;
            }
            let changed = if upper {
                text[range.clone()].to_uppercase()
            } else {
                text[range.clone()].to_lowercase()
            };
            let end = range.start + changed.len();
            editor.set_selected_range(range.clone(), cx);
            editor.replace(changed, window, cx);
            editor.set_selected_range(range.start..end, cx);
        });
    }

    fn refresh_auto_schema(
        &mut self,
        _: &RefreshAutoSchema,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(completions) = &self.completions {
            completions.refresh(cx);
        }
    }

    /// Buttons act on the editor: it gets focus before the action runs.
    fn toolbar(&self, id: &'static str, tools: Vec<Tool>, cx: &App) -> Toolbar {
        let bar = toolbar(id);
        tools
            .into_iter()
            .enumerate()
            .fold(bar, |bar, (ix, tool)| match tool {
                Tool::Separator => bar.content(separator(cx)),
                Tool::Toggle {
                    icon,
                    tint,
                    label,
                    action,
                    on,
                } => {
                    let editor = self.editor.clone();
                    bar.child(
                        Toggle::new((id, ix))
                            .ghost()
                            .icon(tinted(icon, tint, cx))
                            .tooltip(label)
                            .checked(on)
                            .on_click(move |_, window, cx| {
                                editor.update(cx, |editor, cx| editor.focus(window, cx));
                                window.dispatch_action(action.boxed_clone(), cx);
                            }),
                    )
                }
                Tool::Button {
                    icon,
                    tint,
                    label,
                    action,
                    context,
                } => {
                    let editor = self.editor.clone();
                    bar.child(
                        Button::new((id, ix))
                            .icon(tinted(icon, tint, cx))
                            .tooltip_with_action(label, action.as_ref(), context)
                            .on_click(move |_, window, cx| {
                                editor.update(cx, |editor, cx| editor.focus(window, cx));
                                window.dispatch_action(action.boxed_clone(), cx);
                            }),
                    )
                }
            })
    }

    fn text_is_empty(&self, cx: &App) -> bool {
        self.editor.read(cx).text().len() == 0
    }
}

fn tinted(icon: AppIcon, tint: Tint, cx: &App) -> Icon {
    let icon = Icon::new(icon);
    match tint.color(cx) {
        Some(color) => icon.text_color(color),
        None => icon,
    }
}

/// Runs on the window's session thread; stops at the first error.
fn run_script(
    conn: &mut Option<Connection>,
    reg: &Registration,
    batches: Vec<String>,
    max_rows: Option<usize>,
    output: Option<ServerOutput>,
) -> Vec<Outcome> {
    if let Err(err) = session::connect(conn, reg) {
        return vec![Outcome::Error {
            message: error_text(&err.to_string()),
        }];
    }
    let mut outcomes = Vec::new();
    if let Some(output) = output
        && let Err(err) = conn
            .as_ref()
            .expect("connected above")
            .execute(output.enable, None)
    {
        outcomes.push(Outcome::Error {
            message: error_text(&err.to_string()),
        });
    }
    for sql in batches {
        let start = Instant::now();
        let result = conn
            .as_ref()
            .expect("connected above")
            .execute(&sql, max_rows);
        let millis = start.elapsed().as_millis();
        // What it printed shows after its results, or before its error.
        let printed: Vec<Outcome> = output
            .and_then(|output| conn.as_ref()?.query(output.read, &[]).ok())
            .and_then(|table| table.rows.into_iter().next()?.into_iter().next()?)
            .unwrap_or_default()
            .lines()
            .map(|line| Outcome::Message {
                text: line.to_owned(),
            })
            .collect();
        match result {
            Ok(mut results) => {
                crate::data_masking::apply(reg, &sql, &mut results);
                outcomes.extend(results.into_iter().map(|result| match result {
                    StatementResult::Rows(table) => Outcome::Rows { table, millis },
                    StatementResult::UpdateCount(count) => Outcome::Count { count, millis },
                    StatementResult::Message(text) => Outcome::Message { text },
                    StatementResult::Error(message) => Outcome::Error {
                        message: error_text(&message),
                    },
                }));
                outcomes.extend(printed);
            }
            Err(err) => {
                outcomes.extend(printed);
                // SQLState class 08: the connection is gone.
                if matches!(&err, wds_jdbc::Error::Java { sql_state: Some(state), .. } if state.starts_with("08"))
                {
                    *conn = None;
                }
                outcomes.push(Outcome::Error {
                    message: error_text(&err.to_string()),
                });
                break;
            }
        }
    }
    outcomes
}

impl EventEmitter<DocumentEvent> for QueryWindow {}

impl Focusable for QueryWindow {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

impl Document for QueryWindow {
    fn server(&self) -> Option<&str> {
        Some(&self.server)
    }

    fn title(&self, cx: &App) -> SharedString {
        let changed = if self.has_changes(cx) { "*" } else { "" };
        format!("{} [Untitled]{changed}", self.title).into()
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.text_is_empty(cx)
    }

    fn discard_text(&self) -> &'static str {
        "Closing the window will discard changes you've made."
    }
}

impl Render for QueryWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.render_results(cx).into_any_element();
        let switch = self.render_output_switch(cx).into_any_element();
        let theme = cx.theme();
        let editor = v_flex()
            .size_full()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .on_drop(cx.listener(Self::drop_objects))
                    .child(Editor::new(&self.editor).bordered(false).size_full()),
            )
            .child(
                h_flex()
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1().children(self.status.clone()))
                    .child(switch),
            );
        let body = self.render_split(editor.into_any_element(), results, cx);
        let theme = cx.theme();
        v_flex()
            .size_full()
            .key_context(QUERY_WINDOW)
            .on_action(
                cx.listener(|this, _: &ResultsHidden, _, cx| this.show_output(Output::Hidden, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ResultsGrid, _, cx| this.show_output(Output::Grid, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ResultsText, _, cx| this.show_output(Output::Text, cx)),
            )
            .on_action(cx.listener(|this, _: &ResultsToggle, _, cx| this.toggle_output(cx)))
            .on_action(cx.listener(Self::execute))
            .on_action(
                cx.listener(|this, _: &ToLowerCase, window, cx| {
                    this.change_case(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToUpperCase, window, cx| this.change_case(true, window, cx)),
            )
            .on_action(cx.listener(Self::refresh_auto_schema))
            .child(self.toolbar("query-edit", first_row(), cx))
            .child(
                self.toolbar(
                    "query-run",
                    second_row(cx.global::<Options>().check(options::AUTO_COMPLETE)),
                    cx,
                )
                .content(separator(cx))
                .content(div().w(px(150.)).child(NumberInput::new(&self.max_results))),
            )
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_4()
                    .text_sm()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex().gap_2().child("Database:").child(
                            div()
                                .w(px(200.))
                                .child(Select::new(&self.databases).small()),
                        ),
                    )
                    .when_some(self.schema.as_ref(), |el, schema| {
                        el.child(format!("Schema: {schema}"))
                    })
                    .child(format!("Username: {}", self.login)),
            )
            .child(body)
    }
}
