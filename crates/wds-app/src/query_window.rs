//! Query Analyzer: toolbars, an SQL editor, and the results of a run.

use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::button::{Button, Toggle, ToggleVariants};
use gpui_kit::component::input::{
    Copy, Cut, Editor, EditorState, InputEvent, InputState, NumberInput, Paste, Position, Redo,
    Replace, Search, Undo,
};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{
    ActiveTheme, Icon, IndexPath, Sizable, h_flex, resizable_panel, v_flex, v_resizable,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::Dialect;
use wds_jdbc::{Connection, ResultTable, StatementResult};

use crate::completion::{Location, SqlCompletions};
use crate::icons::AppIcon;
use crate::menus::{
    Execute, Pending, RefreshAutoSchema, ToLowerCase, ToUpperCase, ToggleAutoComplete,
};
use crate::message::Message;
use crate::options::{self, Options};
use crate::result_grid::ResultGrid;
use crate::servers::Registration;
use crate::servers_panel::{ServersPanel, error_text};
use crate::session::{self, Session};
use crate::sql_highlighter;
use crate::toolbar::{separator, toolbar};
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
        tool(I::Database, "Refresh Auto Schema", RefreshAutoSchema).tint(Blue),
        Sep,
        pending(
            I::Brackets,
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
        sql: String,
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
}

/// A query window's state on its way to another window.
pub struct Moving {
    title: String,
    server: String,
    login: String,
    password: Option<String>,
    database: String,
    schema: Option<String>,
    text: String,
    selection: Range<usize>,
    max_results: String,
    session: Option<Session>,
    status: Option<SharedString>,
    /// (title, summary, rows)
    results: Vec<(SharedString, SharedString, ResultTable)>,
    messages: Vec<String>,
    result_tab: usize,
}

struct ResultView {
    title: SharedString,
    summary: SharedString,
    grid: Entity<TableState<ResultGrid>>,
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
    messages: Vec<String>,
    /// A result's index, or `results.len()` for Messages.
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
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                .default_value(text.to_owned());
            sql_highlighter::install(&mut editor, dialect, cx);
            let last_line = text.matches('\n').count() as u32;
            editor.set_cursor_position(Position::new(last_line, 0), window, cx);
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
        let listed = servers.update(cx, |servers, _| servers.databases(&server));
        if let Ok(listed) = listed {
            cx.spawn_in(window, async move |this, cx| {
                let Ok(mut names) = listed.await else {
                    return;
                };
                let _ = this.update_in(cx, |this, window, cx| {
                    if !names.contains(&this.database) {
                        names.push(this.database.clone());
                    }
                    let names: Vec<SharedString> = names.into_iter().map(Into::into).collect();
                    this.databases.update(cx, |select, cx| {
                        select.set_items(names, window, cx);
                        select.set_selected_value(&current, window, cx);
                    });
                });
            })
            .detach();
        }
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

    /// Hands the window's state over to its copy in another window; this
    /// one is left without its connection.
    pub fn take_state(&mut self, cx: &mut Context<Self>) -> Moving {
        let editor = self.editor.read(cx);
        Moving {
            title: self.title.clone(),
            server: self.server.clone(),
            login: self.login.clone(),
            password: self.password.clone(),
            database: self.database.clone(),
            schema: self.schema.clone(),
            text: editor.value().to_string(),
            selection: editor.selected_range(),
            max_results: self.max_results.read(cx).value().to_string(),
            session: self.session.take(),
            status: self.status.clone(),
            results: self
                .results
                .iter()
                .map(|result| {
                    let table = result.grid.read(cx).delegate().table().clone();
                    (result.title.clone(), result.summary.clone(), table)
                })
                .collect(),
            messages: std::mem::take(&mut self.messages),
            result_tab: self.result_tab,
        }
    }

    /// The window `state` was taken from, rebuilt in `window`.
    pub fn moved(
        servers: WeakEntity<ServersPanel>,
        state: Moving,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::new(
            servers,
            state.server,
            state.title,
            state.login,
            state.database,
            state.schema,
            &state.text,
            window,
            cx,
        );
        this.editor.update(cx, |editor, cx| {
            editor.set_selected_range(state.selection, cx)
        });
        this.max_results.update(cx, |input, cx| {
            input.set_value(state.max_results, window, cx)
        });
        this.password = state.password;
        this.session = state.session;
        this.status = state.status;
        this.results = state
            .results
            .into_iter()
            .map(|(title, summary, table)| ResultView {
                title,
                summary,
                grid: cx.new(|cx| {
                    TableState::new(ResultGrid::new(table), window, cx).cell_selectable(true)
                }),
            })
            .collect();
        this.messages = state.messages;
        this.result_tab = state.result_tab;
        this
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
        let batches = wds_catalog::batches(&script, &separator);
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
        let Some(reg) = reg else {
            let text = format!("Not logged in to {server}: expand it in the Servers panel first.");
            return Message::warning("Execute", text).show(window, cx);
        };
        let started = chrono::Local::now();
        let done = self
            .session
            .get_or_insert_with(Session::new)
            .run(move |conn| run_script(conn, &reg, batches, max_rows));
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
        for outcome in outcomes {
            match outcome {
                Outcome::Rows { sql, table, millis } => {
                    let count = table.rows.len();
                    let more = if table.truncated {
                        " (more available)"
                    } else {
                        ""
                    };
                    self.messages.push(format!(
                        "{count} record(s) selected{more} [Time: {millis}ms]"
                    ));
                    let grid = cx.new(|cx| {
                        TableState::new(ResultGrid::new(table), window, cx).cell_selectable(true)
                    });
                    self.results.push(ResultView {
                        title: result_title(&sql).into(),
                        summary: format!("{count} record(s){more} [Time: {millis}ms]").into(),
                        grid,
                    });
                }
                Outcome::Count { count, millis } => self
                    .messages
                    .push(format!("{count} record(s) affected [Time: {millis}ms]")),
                Outcome::Error { message } => self.messages.push(message),
            }
            self.messages.push(String::new());
        }
        self.messages
            .push(format!("[Executed: {stamp}] [Execution: {total}ms]"));
        self.result_tab = if errors > 0 { self.results.len() } else { 0 };
        cx.notify();
    }

    fn render_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        if self.messages.is_empty() {
            return div().size_full().bg(theme.muted).into_any_element();
        }
        let page = match self.results.get(self.result_tab) {
            Some(result) => v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(result.summary.clone()),
                )
                .child(
                    DataTable::new(&result.grid)
                        .stripe(true)
                        .column_lines(true)
                        .small(),
                )
                .into_any_element(),
            None => v_flex()
                .id("messages")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p_2()
                .font_family(theme.mono_font_family.clone())
                .text_sm()
                .children(self.messages.iter().map(|line| match line.as_str() {
                    "" => div().h_4(),
                    line => div().child(line.to_owned()),
                }))
                .into_any_element(),
        };
        let tabs = self
            .results
            .iter()
            .map(|result| Tab::new().label(result.title.clone()))
            .chain([Tab::new().label("Messages")]);
        v_flex()
            .size_full()
            .child(
                TabBar::new("results")
                    .underline()
                    .small()
                    .px_2()
                    .selected_index(self.result_tab)
                    .children(tabs)
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.result_tab = *ix;
                        cx.notify();
                    })),
            )
            .child(page)
            .into_any_element()
    }

    pub fn insert_script(&mut self, script: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.value();
            let at_line_start = text
                .get(..editor.cursor())
                .is_none_or(|before| before.is_empty() || before.ends_with('\n'));
            let script = if at_line_start {
                script.to_owned()
            } else {
                format!("\n{script}")
            };
            editor.insert(script, window, cx);
            editor.focus(window, cx);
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

/// The tab title of a result: its statement's start.
fn result_title(sql: &str) -> String {
    let line = sql.lines().next().unwrap_or_default().trim();
    match line.char_indices().nth(30) {
        Some((end, _)) => format!("{} ...", &line[..end]),
        None if sql.trim() != line => format!("{line} ..."),
        None => line.to_owned(),
    }
}

/// Runs on the window's session thread; stops at the first error.
fn run_script(
    conn: &mut Option<Connection>,
    reg: &Registration,
    batches: Vec<String>,
    max_rows: Option<usize>,
) -> Vec<Outcome> {
    if let Err(err) = session::connect(conn, reg) {
        return vec![Outcome::Error {
            message: error_text(&err.to_string()),
        }];
    }
    let mut outcomes = Vec::new();
    for sql in batches {
        let start = Instant::now();
        let result = conn
            .as_ref()
            .expect("connected above")
            .execute(&sql, max_rows);
        let millis = start.elapsed().as_millis();
        match result {
            Ok(results) => outcomes.extend(results.into_iter().map(|result| match result {
                StatementResult::Rows(table) => Outcome::Rows {
                    sql: sql.clone(),
                    table,
                    millis,
                },
                StatementResult::UpdateCount(count) => Outcome::Count { count, millis },
            })),
            Err(err) => {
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
    fn title(&self, cx: &App) -> SharedString {
        let changed = if self.has_changes(cx) { "*" } else { "" };
        format!("{} [Untitled]{changed}", self.title).into()
    }

    /// Not while a run waits for its results here.
    fn movable(&self) -> bool {
        !self.running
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
            .when_some(self.status.clone(), |el, status| {
                el.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .border_t_1()
                        .border_color(theme.border)
                        .child(status),
                )
            });
        v_flex()
            .size_full()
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
            .child(
                v_resizable(SharedString::from(format!(
                    "query-split-{}",
                    cx.entity_id()
                )))
                .child(resizable_panel().child(editor))
                .child(
                    resizable_panel()
                        .size(px(320.))
                        .size_range(px(60.)..px(2000.))
                        .child(results),
                ),
            )
    }
}
