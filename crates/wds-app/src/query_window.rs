//! Query Analyzer: toolbars, an SQL editor, and the results of a run.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::base::{HandleEdge, resize_handle};
use gpui_kit::component::animation::ease_in_out_cubic;

use gpui_kit::component::button::{Button, ButtonVariants, Toggle, ToggleVariants};
use gpui_kit::component::input::{
    CompletionProvider, Copy, Cut, Editor, EditorState, Escape, Input, InputEvent, InputState,
    Paste, Position, Redo, Replace, Search, SelectAll, Undo,
};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{DataTable, TableDelegate, TableState};
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IndexPath, Selectable, Sizable, WindowExt, h_flex,
    resize_handle_appearance, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::completion::table_refs;
use wds_catalog::data_compare::{primary_key, table_columns};
use wds_catalog::index::IndexDef;
use wds_catalog::parameters::{self, Parameter};
use wds_catalog::plan::Explain;
use wds_catalog::scripts::Reads;
use wds_catalog::table_data::{ColumnSource, described_sources};
use wds_catalog::{Dialect, Row, ServerOutput, TablePart, describe, format, sql_edit};
use wds_jdbc::{Canceller, Connection, Cursor, ResultTable, StatementResult, Transaction, Values};

use crate::completion::{Location, SqlCompletions};
use crate::connections::{Connections, ConnectionsEvent, error_text};
use crate::files_panel::FileKind;
use crate::find_bar::FindBar;
use crate::history::Kept;
use crate::icons::AppIcon;
use crate::large_values::{self, Origin, Request};
use crate::menus::{
    ChangeServer, CommitTransaction, CopyWithHeaders, Describe, DisconnectQuery, Execute,
    ExecuteCurrent, ExecuteExplain, ExecuteExplainAnalyze, FindNext, FindPrevious, FindWordAtCaret,
    Fold, FoldAll, FoldSelection, Pending, QUERY_WINDOW, ReconnectQuery, RefreshAutoSchema,
    ResultsForm, ResultsGrid, ResultsText, ResultsToggle, RollbackTransaction, Save, SaveAs,
    SaveResults, StopQuery, ToLowerCase, ToUpperCase, ToggleAutoCommit, ToggleAutoComplete,
    ToggleParameters, ToggleServerOutput, Unfold, UnfoldAll, UnfoldSelection, ViewValue,
};
use crate::message::Message;
use crate::minimap::Minimap;
use crate::options::{self, Options};
use crate::output_text::{self, OutputText};
use crate::pick_dialog::{self, Pick};
use crate::plan_view::{Entry, PlanView};
use crate::result_chart::{self, Kind as ChartKind, Total};
use crate::result_grid::{
    self, AddRow, ClearFilters, EditCell, FilterByValue, OpenValue, RemoveRows, ResultGrid,
    RevertRows, SetNull,
};
use crate::save_results;
use crate::servers::{Registration, ServerId};
use crate::session::{self, Session};
use crate::sql_highlighter;
use crate::table_data::{self, PAGE, count_rows};
use crate::text_file::TextFile;
use crate::toolbar::{self, separator, toolbar};
use crate::tree_row::DraggedObjects;
use crate::value_viewer::{self, SaveWhole};
use crate::work_area::{Document, DocumentEvent};

mod code_menu;
mod lifecycle;
mod render;
mod results;
mod run;

use lifecycle::Lifecycle;
use results::{ChartView, Paging, ResultView, Unread};
use run::{
    Link, Outcome, Ran, Scope, Writable, one_by_one, open, run_explain, run_script, text_of,
    writable,
};

/// What runs once the databases are listed.
type Then = Box<dyn FnOnce(&mut QueryWindow, &mut Window, &mut Context<QueryWindow>)>;

/// How long after a change the history keeps the window.
const KEEP_AFTER: Duration = Duration::from_millis(500);

/// A choice of the chart's toolbar.
type Change = Rc<dyn Fn(&mut result_chart::Chart)>;

/// How results show: not at all, as grids, a record at a time, or as text.
#[derive(Clone, Copy, PartialEq)]
enum Output {
    Hidden,
    Grid,
    Form,
    Text,
}

/// A line of a run's Text page, or a result with its rows as read.
enum TextPart {
    Line(String, bool),
    Result(usize),
}

/// In the switch's order.
const OUTPUTS: [Output; 4] = [Output::Hidden, Output::Grid, Output::Form, Output::Text];

/// How long the results take to slide in or out.
const SLIDE: Duration = Duration::from_millis(220);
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
/// A chart's height among several results.
const STACKED_CHART: f32 = 320.;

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

/// What Edit › Code Folding does.
#[derive(Clone, Copy)]
enum FoldCommand {
    Collapse,
    Expand,
    CollapseAll,
    ExpandAll,
    CollapseSelection,
    ExpandSelection,
}

pub struct QueryWindow {
    title: String,
    servers: WeakEntity<Connections>,
    server: ServerId,
    database: String,
    schema: Option<String>,
    login: String,
    /// Set when the window logs in as another user than the Servers panel.
    password: Option<String>,
    /// The server's databases; picking one connects the next run to it.
    databases: Entity<SelectState<Vec<SharedString>>>,
    editor: Entity<EditorState>,
    /// The file the script is saved in, and whether it changed since.
    file: Option<TextFile>,
    edited: bool,
    folds: Rc<RefCell<sql_highlighter::Folds>>,
    /// The window's own connection, opened on the first run.
    session: Option<Session>,
    /// Another one, which finds the tables of results and changes their
    /// rows, apart from a transaction a script may leave open.
    edit_session: Option<Session>,
    /// Stops the counts of the results shown, for a new run.
    count_stop: Arc<AtomicBool>,
    canceller: Canceller,
    /// Set by Stop: the run goes no further.
    stop: Arc<AtomicBool>,
    /// Auto commit, the open transaction, and which answers are current.
    state: Lifecycle,
    /// Runs read what the server prints (Oracle's DBMS_OUTPUT).
    server_output: bool,
    /// Runs shown, which drop the tables found for older ones.
    runs: usize,
    running: bool,
    status: Option<SharedString>,
    results: Vec<ResultView>,
    /// The Messages tab's lines, with whether each tells of an error.
    messages: Vec<(String, bool)>,
    /// Results as text instead of grids, all in one page with the messages.
    output: Output,
    /// Grid, Text or Chart, as last shown: what showing the hidden results
    /// shows.
    shown: Output,
    /// Where a chart was last saved.
    chart_folder: Option<std::path::PathBuf>,
    /// How tall the results are when shown, once resized; till then half
    /// the split.
    results_height: Option<f32>,
    /// The results are being resized by their handle.
    resizing: Rc<Cell<bool>>,
    /// The split's height when last drawn, which the results leave the
    /// editor room in.
    split_height: Rc<Cell<f32>>,
    /// The status row's width when last drawn, and the output switch's
    /// with its labels: see [`switch_compact`].
    status_width: Rc<Cell<f32>>,
    switch_width: Rc<Cell<f32>>,
    /// Whether the switch was last drawn with icons alone.
    switch_drawn_compact: Rc<Cell<Option<bool>>>,
    /// Each show or hide slides the results anew.
    slides: usize,
    /// When the last slide began; a window shown again later, from another
    /// tab, does not slide.
    slid_at: Option<Instant>,
    /// Hidden, and slid out of sight: not drawn at all.
    results_gone: bool,
    messages_text: OutputText,
    results_text: OutputText,
    /// The run's Text page; filled in when it shows.
    text: Vec<TextPart>,
    text_stale: bool,
    /// What shows instead of the results till the next run.
    sheet: Option<Sheet>,
    /// Results (0) or Messages (1).
    result_tab: usize,
    /// The server's SQL; `None` for servers WDS cannot browse yet.
    dialect: Option<Dialect>,
    completions: Option<Rc<SqlCompletions>>,
    minimap: Entity<Minimap>,
    find_bar: Entity<FindBar>,
    /// Its name in the history, and a save of it there waits.
    history: String,
    keeping: bool,
    /// Its tab was closed: it is out of the history.
    closed: bool,
    _subscriptions: [Subscription; 6],
    _renamed: Option<Subscription>,
}

impl QueryWindow {
    /// Text inserted before the editor first draws is not highlighted, so
    /// the initial text comes here.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        servers: WeakEntity<Connections>,
        server: ServerId,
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
        let mut folds = None;
        let editor = cx.new(|cx| {
            // Unwrapped, as SQL editors are: the minimap places lines by their number.
            // Its own search panel gives way to the find bar.
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                .soft_wrap(false)
                .searchable(false)
                .default_value(text.to_owned());
            folds = Some(sql_highlighter::install(&mut editor, dialect, cx));
            editor.set_cursor_position(Position::new(0, 0), window, cx);
            editor
        });
        let changes = cx.subscribe(&editor, |this, _, event, cx| {
            if let InputEvent::Change = event {
                this.edited = true;
                this.keep(cx);
                cx.notify();
            }
        });
        let quit = cx.on_app_quit(|this, cx| {
            this.keep_now(cx);
            async {}
        });
        // A server renamed keeps its windows, under its new name.
        let renamed = servers.upgrade().map(|servers| {
            cx.subscribe(&servers, |this, _, event, cx| {
                if let ConnectionsEvent::Synced { .. } = event {
                    this.server_renamed(cx);
                }
            })
        });
        let location = Location {
            server: server.clone(),
            database: database.clone(),
            schema: schema.clone(),
        };
        let completions = complete(&editor, &servers, dialect, location, cx);
        let minimap = cx.new(|cx| Minimap::new(editor.clone(), dialect, cx));
        let find_bar = cx.new(|cx| FindBar::new(editor.clone(), window, cx));
        let found = cx.observe(&find_bar, |this, bar, cx| {
            let rows = bar.read(cx).rows();
            this.minimap
                .update(cx, |minimap, cx| minimap.set_found(rows, cx));
            cx.notify();
        });
        let options = cx.observe_global::<Options>(|_, cx| cx.notify());
        let current: SharedString = database.clone().into();
        let databases = cx
            .new(|cx| SelectState::new(vec![current.clone()], Some(IndexPath::new(0)), window, cx));
        let picked = cx.subscribe_in(&databases, window, |this, _, event, window, cx| {
            if let SelectEvent::Confirm(Some(database)) = event {
                this.pick_database(database.to_string(), window, cx);
            }
        });
        let focused = cx.on_focus_in(&editor.read(cx).focus_handle(cx), window, |this, _, cx| {
            this.show_menu(cx)
        });
        let keeps = !text.is_empty();
        let mut this = Self {
            title,
            servers,
            server,
            database,
            schema,
            login,
            password: None,
            databases,
            editor,
            file: None,
            edited: false,
            folds: folds.unwrap_or_default(),
            session: None,
            edit_session: None,
            count_stop: Arc::default(),
            canceller: Canceller::default(),
            stop: Arc::default(),
            state: Lifecycle::new(),
            server_output: true,
            runs: 0,
            running: false,
            status: None,
            results: Vec::new(),
            messages: Vec::new(),
            output: Output::Grid,
            shown: Output::Grid,
            chart_folder: None,
            results_height: None,
            resizing: Rc::new(Cell::new(false)),
            split_height: Rc::new(Cell::new(0.)),
            status_width: Rc::new(Cell::new(0.)),
            switch_width: Rc::new(Cell::new(0.)),
            switch_drawn_compact: Rc::new(Cell::new(None)),
            slides: 0,
            slid_at: None,
            results_gone: false,
            messages_text: OutputText::new(window, cx),
            results_text: OutputText::tables(window, cx),
            text: Vec::new(),
            text_stale: false,
            sheet: None,
            result_tab: 0,
            dialect,
            completions,
            minimap,
            find_bar,
            history: crate::history::new_id(),
            keeping: false,
            closed: false,
            _subscriptions: [changes, picked, options, found, focused, quit],
            _renamed: renamed,
        };
        if keeps {
            this.keep(cx);
        }
        this
    }

    fn server_renamed(&mut self, cx: &mut Context<Self>) {
        let Some(servers) = self.servers.upgrade() else {
            return;
        };
        if let Some((title, _)) = servers.read(cx).query_title(&self.server)
            && title != self.title
        {
            self.title = title;
            self.keep(cx);
            cx.notify();
        }
    }

    /// The name of the window's server, as shown.
    fn server_name(&self, cx: &App) -> String {
        self.servers
            .upgrade()
            .and_then(|servers| Some(servers.read(cx).name(&self.server)?.to_owned()))
            .unwrap_or_default()
    }

    /// What the history keeps of the window; none for an empty one.
    fn kept(&self, cx: &App) -> Option<Kept> {
        let text = self.editor.read(cx).value().to_string();
        if text.is_empty() && self.file.is_none() {
            return None;
        }
        let name = self
            .servers
            .upgrade()
            .and_then(|servers| Some(servers.read(cx).name(&self.server)?.to_owned()));
        Some(Kept {
            server_id: Some(self.server.clone()),
            server: name.unwrap_or_default(),
            database: self.database.clone(),
            schema: self.schema.clone(),
            file: self.file.as_ref().map(|file| file.path.clone()),
            edited: self.edited,
            text,
        })
    }

    /// Keeps the window in the history shortly, once more has changed.
    fn keep(&mut self, cx: &mut Context<Self>) {
        if self.keeping || self.closed {
            return;
        }
        self.keeping = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(KEEP_AFTER).await;
            let _ = this.update(cx, |this, cx| {
                this.keeping = false;
                this.keep_now(cx);
            });
        })
        .detach();
    }

    fn keep_now(&mut self, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        match self.kept(cx) {
            Some(kept) => {
                if let Err(err) = crate::history::save(&self.history, &kept) {
                    self.tell(
                        format!("The script could not be kept for the next start: {err}"),
                        cx,
                    );
                }
            }
            None => crate::history::remove(&self.history),
        }
    }

    /// The window was the history's `id`, opened again at the start, with
    /// its file and whether its text changed since saved there.
    pub fn restored(
        &mut self,
        id: String,
        file: Option<TextFile>,
        edited: bool,
        cx: &mut Context<Self>,
    ) {
        crate::history::remove(&self.history);
        self.history = id;
        self.file = file;
        self.edited = edited;
        cx.notify();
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
        let asked = self.state.ticket();
        cx.spawn_in(window, async move |this, cx| {
            let names = listed.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Listed for a server the window has left.
                if !this.state.same_server(asked) {
                    return;
                }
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

    /// The connection belongs to the old database.
    fn use_database(&mut self, database: String, cx: &mut Context<Self>) {
        if database != self.database {
            self.in_database(database, cx);
            self.session = None;
            self.state.moved();
        }
    }

    /// The Database list's pick; an open transaction is rolled back first,
    /// once the user says so.
    fn pick_database(&mut self, database: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.transaction() || database == self.database {
            return self.use_database(database, cx);
        }
        let this = cx.entity().downgrade();
        Message::warning(
            "Change Database",
            "Another database needs a new connection, which rolls back the open transaction.",
        )
        .buttons(&["Roll Back and Change", "Cancel"], 1)
        .ask(window, cx, move |answer, window, cx| {
            let _ = this.update(cx, |this, cx| match answer {
                Some(0) => this.use_database(database, cx),
                _ => {
                    let current = SharedString::from(this.database.clone());
                    this.databases.update(cx, |select, cx| {
                        select.set_selected_value(&current, window, cx)
                    });
                }
            });
        });
    }

    /// The connection's way of running: Stop's canceller, and auto commit.
    fn link(&self) -> Link {
        Link {
            canceller: self.canceller.clone(),
            auto_commit: self.state.auto_commit(),
        }
    }

    /// A run, or a page of rows being read, which Stop stops.
    fn busy(&self) -> bool {
        self.running
            || self
                .results
                .iter()
                .any(|result| result.paging.as_ref().is_some_and(|paging| paging.reading))
    }

    /// Query › Stop: cancels the statement running, and the run goes no
    /// further.
    fn stop(&mut self, _: &StopQuery, _: &mut Window, cx: &mut Context<Self>) {
        if !self.busy() {
            return;
        }
        self.stop.store(true, Ordering::Release);
        let canceller = self.canceller.clone();
        std::thread::spawn(move || canceller.cancel());
        if self.running {
            self.status = Some("Stopping…".into());
        }
        cx.notify();
    }

    /// The Query menu's checked items show the window.
    fn show_menu(&self, cx: &mut App) {
        let server_output = self
            .dialect
            .and_then(Dialect::server_output)
            .map(|_| self.server_output);
        let query = crate::menus::MenuQuery {
            auto_commit: self.state.auto_commit(),
            server_output,
        };
        crate::menus::set_query(query, cx);
    }

    /// Query › Show DBMS_OUTPUT: whether runs read what the server prints;
    /// turned off, the server stops keeping it.
    fn toggle_server_output(
        &mut self,
        _: &ToggleServerOutput,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(output) = self.dialect.and_then(Dialect::server_output) else {
            return;
        };
        self.server_output = !self.server_output;
        // Queued on the connection; nothing waits for it.
        if let (false, Some(session)) = (self.server_output, &self.session) {
            drop(session.run(move |conn| {
                if let Some(conn) = conn {
                    let _ = conn.execute(output.disable, None);
                }
            }));
        }
        self.show_menu(cx);
        let told = match self.server_output {
            true => "DBMS_OUTPUT shows in Messages after each batch",
            false => "DBMS_OUTPUT is not read",
        };
        self.tell(told.into(), cx);
    }

    /// Query › Auto Commit. Turned on with a transaction open, it asks
    /// whether to commit that or roll it back first.
    fn toggle_auto_commit(
        &mut self,
        _: &ToggleAutoCommit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running {
            return;
        }
        let on = !self.state.auto_commit();
        if self.state.set_auto_commit(on) {
            self.show_menu(cx);
            return cx.notify();
        }
        let this = cx.entity().downgrade();
        Message::question(
            "Auto Commit",
            "The open transaction has statements not committed yet. Commit them, or roll them back?",
        )
        .buttons(&["Commit", "Roll Back", "Cancel"], 2)
        .ask(window, cx, move |answer, window, cx| {
            let commit = match answer {
                Some(0) => true,
                Some(1) => false,
                _ => return,
            };
            let _ = this.update(cx, |this, cx| {
                let then: Then = Box::new(|this, _, cx| {
                    this.state.set_auto_commit(true);
                    this.show_menu(cx);
                });
                this.end_transaction(commit, Some(then), window, cx)
            });
        });
    }

    /// Query › Commit or Rollback, of what ran since the last; `then` runs
    /// once it is ended.
    fn end_transaction(
        &mut self,
        commit: bool,
        then: Option<Then>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running || !self.state.transaction() {
            return;
        }
        let Some(session) = self.session.clone() else {
            self.state.ended();
            return cx.notify();
        };
        // Failing, it is closed: the transaction is over either way.
        let done = session.run(move |conn| match conn {
            Some(conn) => conn.end(commit).map_err(|err| match commit {
                true => session::commit_failed(&err),
                false => session::rollback_failed(&err),
            }),
            None => Err("The connection was lost, and its transaction with it.".into()),
        });
        self.running = true;
        self.status = Some(
            if commit {
                "Committing…"
            } else {
                "Rolling back…"
            }
            .into(),
        );
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let ended = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = false;
                match ended {
                    Ok(()) => {
                        this.state.ended();
                        this.tell(if commit { "Committed" } else { "Rolled back" }.into(), cx);
                        if let Some(then) = then {
                            then(this, window, cx);
                        }
                    }
                    Err(message) => {
                        this.state.ended();
                        this.tell(
                            format!("{} failed", if commit { "Commit" } else { "Rollback" }),
                            cx,
                        );
                        Message::error(if commit { "Commit" } else { "Rollback" }, message)
                            .show(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Query › Disconnect, and with `reconnect` Query › Reconnect: closes
    /// the window's connection, which the next run opens again; Reconnect
    /// opens it at once. An open transaction is rolled back, once the user
    /// says so.
    pub(crate) fn disconnect(
        &mut self,
        reconnect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return self.tell("Stop the run first, or wait for it to end.".into(), cx);
        }
        if !self.state.transaction() {
            return self.close_connection(reconnect, window, cx);
        }
        let (title, buttons): (&str, &'static [&'static str]) = match reconnect {
            true => ("Reconnect", &["Roll Back and Reconnect", "Cancel"]),
            false => ("Disconnect", &["Roll Back and Disconnect", "Cancel"]),
        };
        let this = cx.entity().downgrade();
        Message::warning(
            title,
            "Closing the connection rolls back the open transaction.",
        )
        .buttons(buttons, 1)
        .ask(window, cx, move |answer, window, cx| {
            if answer == Some(0) {
                let _ = this.update(cx, |this, cx| this.close_connection(reconnect, window, cx));
            }
        });
    }

    fn close_connection(&mut self, reconnect: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Each clone of the session keeps its thread, and so the connection.
        self.session = None;
        self.edit_session = None;
        self.count_stop.store(true, Ordering::Release);
        for result in &mut self.results {
            result.paging = None;
        }
        self.state.moved();
        if !reconnect {
            return self.tell("Disconnected".into(), cx);
        }
        let again: Then = Box::new(|this, window, cx| this.close_connection(true, window, cx));
        let Some(reg) = self.registration(again, window, cx) else {
            return cx.notify();
        };
        let link = self.link();
        let done = self
            .session
            .get_or_insert_with(Session::new)
            .run(move |conn| open(conn, &reg, &link).map(|_| ()));
        self.status = Some("Connecting…".into());
        cx.notify();
        let asked = self.state.ticket();
        cx.spawn_in(window, async move |this, cx| {
            let opened = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| match opened {
                // A newer connection's session is not this one's to drop.
                _ if !this.state.current(asked) => {}
                Ok(()) => this.tell("Reconnected".into(), cx),
                Err(message) => {
                    this.session = None;
                    this.tell("Reconnect failed".into(), cx);
                    Message::error("Reconnect", message).show(window, cx);
                }
            });
        })
        .detach();
    }

    /// Query › Change Server: the window runs on the server picked, and the
    /// old server's results go.
    fn change_server(&mut self, _: &ChangeServer, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return self.tell("Stop the run first, or wait for it to end.".into(), cx);
        }
        if self
            .results
            .iter()
            .any(|result| result.grid.read(cx).delegate().pending().any())
        {
            return Message::warning(
                "Change Server",
                "Submit or revert the changes to the results first.",
            )
            .show(window, cx);
        }
        let Some(servers) = self.servers.upgrade() else {
            return;
        };
        let servers = servers.read(cx);
        let listed = servers.server_list();
        let pick = Pick {
            title: "Change Server",
            none: None,
            current: servers.name(&self.server).unwrap_or_default().to_owned(),
        };
        // Picked by name, as listed.
        let ids: HashMap<String, ServerId> = listed
            .iter()
            .map(|(id, name, _)| (name.clone(), id.clone()))
            .collect();
        let listed = listed
            .into_iter()
            .map(|(_, name, about)| (name.into(), about.into()))
            .collect();
        let this = cx.entity().downgrade();
        pick_dialog::open_described(
            pick,
            async move { Ok(listed) },
            window,
            cx,
            move |name, window, cx| {
                let Some(server) = ids.get(&name).cloned() else {
                    return;
                };
                let _ = this.update(cx, |this, cx| this.pick_server(server, window, cx));
            },
        );
    }

    /// An open transaction is rolled back first, once the user says so.
    fn pick_server(&mut self, server: ServerId, window: &mut Window, cx: &mut Context<Self>) {
        if server.is_empty() || server == self.server {
            return;
        }
        if !self.state.transaction() {
            return self.switch_server(server, window, cx);
        }
        let this = cx.entity().downgrade();
        Message::warning(
            "Change Server",
            "Another server needs a new connection, which rolls back the open transaction.",
        )
        .buttons(&["Roll Back and Change", "Cancel"], 1)
        .ask(window, cx, move |answer, window, cx| {
            if answer == Some(0) {
                let _ = this.update(cx, |this, cx| this.switch_server(server, window, cx));
            }
        });
    }

    fn switch_server(&mut self, server: ServerId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(servers) = self.servers.upgrade() else {
            return;
        };
        let panel = servers.read(cx);
        let (Some((title, login)), Some(server_type)) =
            (panel.query_title(&server), panel.server_type(&server))
        else {
            return;
        };
        let dialect = crate::servers::dialect(server_type);
        let database = panel
            .registered_database(&server)
            .filter(|database| !database.is_empty())
            .unwrap_or_else(|| own_database(dialect).to_owned());
        self.close_connection(false, window, cx);
        self.state.switched();
        self.clear_results(window, cx);
        self.server = server;
        self.title = title;
        self.login = login;
        self.password = None;
        self.server_output = true;
        if dialect != self.dialect {
            self.dialect = dialect;
            self.folds = self.editor.update(cx, |editor, cx| {
                sql_highlighter::install(editor, dialect, cx)
            });
            self.minimap
                .update(cx, |minimap, cx| minimap.set_dialect(dialect, cx));
        }
        let location = Location {
            server: self.server.clone(),
            database: database.clone(),
            schema: None,
        };
        self.completions = complete(&self.editor, &self.servers, dialect, location, cx);
        self.in_database(database.clone(), cx);
        let current = SharedString::from(database);
        self.databases.update(cx, |select, cx| {
            select.set_items(vec![current.clone()], window, cx);
            select.set_selected_value(&current, window, cx);
        });
        self.show_menu(cx);
        let name = self.server_name(cx);
        self.tell(format!("Changed to {name}"), cx);
        self.load_databases(true, None, window, cx);
    }

    /// The results go, as at the start of a run.
    fn clear_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.results.clear();
        self.messages.clear();
        self.sheet = None;
        self.runs += 1;
        self.messages_text.set(&[], window, cx);
        self.text = Vec::new();
        self.refresh_text(window, cx);
    }

    /// The schema belongs to the old database.
    fn in_database(&mut self, database: String, cx: &mut Context<Self>) {
        if let Some(completions) = &self.completions {
            completions.set_database(database.clone(), cx);
        }
        self.database = database;
        self.schema = None;
        self.edit_session = None;
        self.keep(cx);
        cx.notify();
    }

    /// Runs the whole script, as Execute does.
    pub(crate) fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.execute(Scope::Script, window, cx);
    }

    /// The selection's batches, else the whole script's or, with `scope`
    /// Current, the statement's at the caret; each statement on its own
    /// with `statements`. `None` when there is no statement at the caret.
    fn batches(&self, statements: bool, scope: Scope, cx: &App) -> Option<Vec<String>> {
        let editor = self.editor.read(cx);
        let text = editor.value();
        let selected = editor.selected_range();
        let separator = cx.global::<Options>().separator_for(self.dialect);
        let script = match (text.get(selected.clone()), scope) {
            (Some(selection), _) if !selection.trim().is_empty() => selection.to_owned(),
            (_, Scope::Script) => text.to_string(),
            (_, Scope::Current) => {
                let range = format::statement_at(&text, selected.start, self.dialect, &separator)?;
                text[range].to_owned()
            }
        };
        let batches = wds_catalog::batches(&script, &separator);
        Some(match (statements, self.dialect) {
            (true, Some(dialect)) => batches.iter().flat_map(|b| dialect.statements(b)).collect(),
            // Most drivers run one statement at a time, or give one result.
            (true, None) => batches.iter().flat_map(|b| one_by_one(b)).collect(),
            _ => batches,
        })
    }

    /// The login the window runs as; without one yet, asks for it and then
    /// does `then`.
    fn registration(
        &mut self,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Registration> {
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
        if reg.is_none() {
            self.load_databases(true, Some(then), window, cx);
        }
        reg
    }

    /// Runs the selection, else the whole script or, with `scope` Current,
    /// the statement at the caret; batch by batch.
    fn execute(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(batches) = self.batches(true, scope, cx) else {
            return self.tell("There is no statement at the caret.".into(), cx);
        };
        if batches.is_empty() {
            return;
        }
        let run: Then = Box::new(move |this, window, cx| this.execute(scope, window, cx));
        let Some(reg) = self.registration(run, window, cx) else {
            return;
        };
        self.confirm_every_row(reg, batches, window, cx);
    }

    /// Asks before UPDATE and DELETE statements that change every row of
    /// their tables, then runs on.
    fn confirm_every_row(
        &mut self,
        reg: Registration,
        batches: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let syntax = sql_edit::Syntax::of(self.dialect);
        let verbs: Vec<&str> = match cx.global::<Options>().check(options::CONFIRM_EVERY_ROW) {
            true => batches
                .iter()
                .flat_map(|batch| {
                    format::statement_ranges(batch, self.dialect)
                        .into_iter()
                        .filter_map(move |range| sql_edit::changes_every_row(&batch[range], syntax))
                })
                .collect(),
            false => Vec::new(),
        };
        let text = match verbs.as_slice() {
            [] => return self.ask_parameters(reg, batches, window, cx),
            ["DELETE"] => {
                "The DELETE statement has no WHERE clause: it deletes every row of its table."
                    .to_owned()
            }
            [_] => "The UPDATE statement has no WHERE clause: it changes every row of its table."
                .to_owned(),
            verbs => format!(
                "{} statements ({}) have no WHERE clause: each changes every row of its table.",
                verbs.len(),
                verbs.join(", ")
            ),
        };
        let this = cx.entity().downgrade();
        Message::warning("Execute", text)
            .buttons(&["Execute", "Cancel"], 1)
            .ask(window, cx, move |answer, window, cx| {
                if answer == Some(0) {
                    let _ =
                        this.update(cx, |this, cx| this.ask_parameters(reg, batches, window, cx));
                }
            });
    }

    /// Asks for the values of the batches' parameters, then runs them with
    /// the values in.
    fn ask_parameters(
        &mut self,
        reg: Registration,
        batches: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cx.global::<Options>().check(options::ASK_PARAMETERS) {
            return self.run_batches(reg, batches, window, cx);
        }
        let found: Vec<Vec<Parameter>> = batches
            .iter()
            .map(|batch| parameters::find(batch, self.dialect))
            .collect();
        // Each `?` is one of its own; a name, however often it is used.
        let mut positional = 0;
        let keys: Vec<Vec<String>> = found
            .iter()
            .map(|batch| {
                batch
                    .iter()
                    .map(|parameter| match &parameter.name {
                        Some(name) => name.clone(),
                        None => {
                            positional += 1;
                            format!("? ({positional})")
                        }
                    })
                    .collect()
            })
            .collect();
        let mut names: Vec<String> = Vec::new();
        for key in keys.iter().flatten() {
            if !names.iter().any(|name| name.eq_ignore_ascii_case(key)) {
                names.push(key.clone());
            }
        }
        if names.is_empty() {
            return self.run_batches(reg, batches, window, cx);
        }
        let this = cx.entity().downgrade();
        crate::parameters_dialog::open(names, window, cx, move |values, window, cx| {
            let value = |key: &str| {
                values
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(key))
                    .map(|(_, value)| value.clone())
                    .unwrap_or_default()
            };
            let batches: Vec<String> = batches
                .iter()
                .zip(&found)
                .zip(&keys)
                .map(|((batch, found), keys)| {
                    let mut keys = keys.iter();
                    parameters::substitute(batch, found, |_| {
                        value(keys.next().expect("a key each"))
                    })
                })
                .collect();
            let reg = reg.clone();
            let _ = this.update(cx, |this, cx| this.run_batches(reg, batches, window, cx));
        });
    }

    fn run_batches(
        &mut self,
        reg: Registration,
        batches: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running {
            return;
        }
        let started = chrono::Local::now();
        let output = self
            .dialect
            .and_then(Dialect::server_output)
            .filter(|_| self.server_output);
        // USE is a reserved word: anywhere else, in a comment or a string,
        // it costs one more read.
        let moves = batches.iter().any(|sql| {
            sql.split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word.eq_ignore_ascii_case("use"))
        });
        let current = self
            .dialect
            .and_then(Dialect::current_database)
            .filter(|_| moves);
        // Text shows every row at once.
        let paged = self
            .dialect
            .filter(|_| self.output != Output::Text)
            .map(|dialect| sql_edit::Syntax::of(Some(dialect)));
        self.count_stop.store(true, Ordering::Release);
        self.count_stop = Arc::default();
        self.stop = Arc::default();
        let (stop, link) = (self.stop.clone(), self.link());
        let done = self
            .session
            .get_or_insert_with(Session::new)
            .run(move |conn| run_script(conn, &reg, &link, &stop, batches, output, current, paged));
        self.running = true;
        self.status = Some("Executing…".into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let ran = done.await.unwrap_or_else(|_| {
                let message = "The connection thread stopped unexpectedly.".into();
                Ran {
                    outcomes: vec![Outcome::Error { message }],
                    database: None,
                    fresh: false,
                    open: false,
                }
            });
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(database) = ran.database.filter(|database| *database != this.database) {
                    this.in_database(database, cx);
                    this.read_databases(None, window, cx);
                }
                let mut outcomes = ran.outcomes;
                if this.state.ran(ran.fresh, ran.open) {
                    outcomes.insert(0, Outcome::Error {
                        message: "The connection was lost, and the open transaction's statements with it.".into(),
                    });
                }
                this.show(started, outcomes, window, cx);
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
        let ended = match self.stop.load(Ordering::Acquire) {
            true => "stopped",
            false => "executed",
        };
        self.status =
            Some(format!("[{stamp}] Script {ended} - {summary} [Time: {total}ms]").into());
        self.results.clear();
        self.messages.clear();
        self.sheet = None;
        self.runs += 1;
        // The results whose table is looked for.
        let mut lookups = Vec::new();
        // The text page: each result as text, between the messages.
        let mut text = Vec::new();
        for outcome in outcomes {
            match outcome {
                Outcome::Rows {
                    table,
                    millis,
                    origin,
                    masked,
                    unread,
                } => {
                    let ix = self.results.len();
                    lookups.push((ix, origin.clone(), table.columns.clone(), masked));
                    let this = cx.entity().downgrade();
                    // The grid is being updated when it asks: read after.
                    let opens = move |record: bool| -> OpenValue {
                        let this = this.clone();
                        Rc::new(move |row, col, window, cx| {
                            let this = this.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = this.update(cx, |this, cx| match record {
                                    true => this.read_record_value(ix, row, window, cx),
                                    false => this.read_value(ix, row, col, window, cx),
                                });
                            });
                        })
                    };
                    let mut table = ResultGrid::new(table);
                    let editor = cx.new(|cx| InputState::new(window, cx));
                    table.set_editor(editor.clone());
                    table.set_open(opens(false));
                    table.set_filterable();
                    table.set_sorted({
                        let this = cx.entity().downgrade();
                        Rc::new(move |_, window, cx| {
                            let this = this.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = this
                                    .update(cx, |this, cx| this.refilter(ix, |_| {}, window, cx));
                            });
                        })
                    });
                    if unread.is_some() {
                        let this = cx.entity().downgrade();
                        table.set_load_more(Rc::new(move |window, cx| {
                            let this = this.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = this
                                    .update(cx, |this, cx| this.fetch(ix, PAGE, None, window, cx));
                            });
                        }));
                    }
                    let count = table.table().rows.len();
                    let more = match &unread {
                        Some(_) => ", more as you scroll",
                        None => "",
                    };
                    let told = format!("{count} record(s) selected{more} [Time: {millis}ms]");
                    text.push(TextPart::Result(ix));
                    self.messages.push((told, false));
                    let first = (count > 0).then_some(0);
                    let grid =
                        cx.new(|cx| TableState::new(table, window, cx).cell_selectable(true));
                    let form = cx.new(|cx| {
                        let mut record = ResultGrid::record(grid.read(cx).delegate(), first);
                        record.set_open(opens(true));
                        TableState::new(record, window, cx)
                            .cell_selectable(true)
                            .row_header(false)
                    });
                    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
                    let filtering =
                        cx.subscribe_in(&filter, window, move |this, filter, event, window, cx| {
                            if let InputEvent::Change = event {
                                let text = filter.read(cx).value().to_string();
                                this.refilter(ix, |grid| grid.set_filter(&text), window, cx);
                            }
                        });
                    let record_number = cx.new(|cx| {
                        InputState::new(window, cx)
                            .default_value(first.map_or(String::new(), |_| "1".to_owned()))
                    });
                    let numbering = cx.subscribe_in(
                        &record_number,
                        window,
                        move |this, input, event, window, cx| {
                            if let InputEvent::PressEnter { .. } = event
                                && let Some(result) = this.results.get(ix)
                            {
                                let typed = input.read(cx).value().trim().parse::<usize>().ok();
                                let record = typed.map_or(result.record, |n| n.saturating_sub(1));
                                this.go_to_record(ix, record, window, cx);
                            }
                        },
                    );
                    let editing =
                        cx.subscribe_in(&editor, window, move |this, _, event, window, cx| {
                            let Some(result) = this.results.get(ix) else {
                                return;
                            };
                            match event {
                                InputEvent::PressEnter { .. } => {
                                    result.grid.update(cx, |grid, cx| {
                                        grid.delegate_mut().finish_edit(true, cx);
                                        window.focus(&grid.focus_handle(cx), cx);
                                    })
                                }
                                InputEvent::Blur => result.grid.update(cx, |grid, cx| {
                                    grid.delegate_mut().finish_edit(true, cx)
                                }),
                                _ => return,
                            }
                            cx.notify();
                        });
                    let paging = unread
                        .zip(self.session.clone())
                        .map(|(unread, session)| Paging {
                            session,
                            unread,
                            read: count,
                            reading: false,
                            waiting: Vec::new(),
                        });
                    self.results.push(ResultView {
                        timing: format!(" [Time: {millis}ms]"),
                        grid,
                        filter,
                        record: 0,
                        form,
                        record_number,
                        chart: None,
                        origin,
                        table: None,
                        saving: false,
                        paging,
                        pages: Vec::new(),
                        count: None,
                        _subscriptions: [filtering, numbering, editing],
                    });
                }
                Outcome::Count { count, millis } => {
                    let told = format!("{count} record(s) affected [Time: {millis}ms]");
                    text.push(TextPart::Line(told.clone(), false));
                    text.push(TextPart::Line(String::new(), false));
                    self.messages.push((told, false));
                }
                Outcome::Error { message } => {
                    for line in message.lines() {
                        text.push(TextPart::Line(line.to_owned(), true));
                    }
                    text.push(TextPart::Line(String::new(), false));
                    self.messages.push((message, true));
                }
                Outcome::Message { text: told } => {
                    text.push(TextPart::Line(told.clone(), false));
                    self.messages.push((told, false));
                    continue;
                }
            }
            self.messages.push((String::new(), false));
        }
        let executed = format!("[Executed: {stamp}] [Execution: {total}ms]");
        text.push(TextPart::Line(executed.clone(), false));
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
        self.text = text;
        self.refresh_text(window, cx);
        // Without result sets, the messages: what ran, printed or failed.
        // The Text page has them too.
        self.result_tab = match self.results.is_empty() {
            true if errors > 0 || self.output != Output::Text => 1,
            _ => 0,
        };
        self.find_tables(lookups, window, cx);
        self.count_results(window, cx);
        cx.notify();
    }

    /// Slides the results in or out when they are shown or hidden.
    fn show_output(&mut self, output: Output, window: &mut Window, cx: &mut Context<Self>) {
        let hide = output == Output::Hidden;
        if hide != (self.output == Output::Hidden) {
            self.slides += 1;
            self.slid_at = Some(Instant::now());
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
        if self.text_stale {
            self.refresh_text(window, cx);
        }
        cx.notify();
    }

    /// Hides the results, or shows them as they were last shown.
    fn toggle_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let output = match self.output {
            Output::Hidden => self.shown,
            _ => Output::Hidden,
        };
        self.show_output(output, window, cx);
    }

    /// The results' height for the pointer at `y` over a split of `bounds`,
    /// the editor and the results each keeping some room.
    fn resize_results(&mut self, y: Pixels, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let height = f32::from(bounds.bottom() - y);
        let most = (f32::from(bounds.size.height) - MIN_EDITOR).max(MIN_RESULTS);
        self.results_height = Some(height.clamp(MIN_RESULTS, most));
        cx.notify();
    }

    /// Where the window is and what its editor holds, for the AI assistant.
    pub fn ai_context(&self, cx: &App) -> Vec<String> {
        let mut lines = vec![format!(
            "Active Query Analyzer: server \"{}\", database \"{}\"",
            self.server_name(cx),
            self.database
        )];
        let sql = self.editor.read(cx).value();
        if !sql.trim().is_empty() {
            let sql: String = sql.chars().take(8000).collect();
            lines.push(format!("Its SQL:\n{sql}"));
        }
        lines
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
    /// Describe: the table or view named at the caret, or selected, as text
    /// in place of the results.
    fn describe(&mut self, _: &Describe, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(dialect), Some(completions)) = (self.dialect, self.completions.clone()) else {
            return self.tell("Describe needs a server WDS can browse.".into(), cx);
        };
        let editor = self.editor.read(cx);
        let text = editor.value().to_string();
        let selected = editor.selected_range();
        let name = match text.get(selected.clone()).map(str::trim) {
            Some(selection) if !selection.is_empty() => sql_edit::name_at(selection, 0),
            _ => sql_edit::name_at(&text, selected.start),
        };
        let Some((_, name)) = name else {
            return self.tell("Put the caret on a table's or view's name.".into(), cx);
        };
        let written = name.join(".");
        let found = completions.object_at(name, table_refs(&text, selected.start), cx);
        let place = Place {
            servers: self.servers.clone(),
            server: self.server.clone(),
            database: self.database.clone(),
        };
        let asked = self.state.ticket();
        cx.spawn_in(window, async move |this, cx| {
            let described = match found.await {
                None => Err(format!("{written} is not a table or view here.")),
                Some((schema, name, kind)) => {
                    describe_object(dialect, &place, &schema, &name, &kind, cx).await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| match described {
                _ if !this.state.same_server(asked) => {}
                Ok((told, text)) => this.show_description(told, &text, window, cx),
                Err(err) => this.tell(err, cx),
            });
        })
        .detach();
    }

    fn show_description(
        &mut self,
        told: String,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines: Vec<(String, bool)> = text.lines().map(|l| (l.to_owned(), false)).collect();
        let description = OutputText::tables(window, cx);
        description.set(&lines, window, cx);
        self.show_sheet(Sheet::Description(description), window, cx);
        self.tell(told, cx);
    }

    fn show_sheet(&mut self, sheet: Sheet, window: &mut Window, cx: &mut Context<Self>) {
        self.sheet = Some(sheet);
        if self.output == Output::Hidden {
            self.show_output(self.shown, window, cx);
        }
        cx.notify();
    }

    /// Execute Explain: the plan of the selection, or of the whole script,
    /// without running it.
    /// With `run`, Execute Explain Analyze: each statement runs, in a
    /// transaction rolled back, and the plan tells what it did.
    fn explain(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(dialect) = self.dialect else {
            return self.tell("Execute Explain needs a server WDS can browse.".into(), cx);
        };
        let Some(explain) = dialect.explain(run) else {
            return self.tell(match run {
                true => "This server tells no plans of statements it ran; Execute Explain shows its plan.".into(),
                false => "WDS does not read this server's plans yet.".into(),
            }, cx);
        };
        let syntax = sql_edit::Syntax::of(Some(dialect));
        let units: Vec<String> = match explain.statements {
            true => self
                .batches(false, Scope::Script, cx)
                .unwrap_or_default()
                .iter()
                .flat_map(|batch| dialect.statements(batch))
                .flat_map(|statement| sql_edit::statements(&statement, syntax))
                .collect(),
            false => self.batches(false, Scope::Script, cx).unwrap_or_default(),
        };
        if units.is_empty() {
            return;
        }
        // Statements the server would keep, such as Oracle's DDL, never run.
        if !explain.only.is_empty() {
            let refused = units.iter().position(|unit| {
                let first = sql_edit::words(unit, syntax)
                    .first()
                    .map(|word| unit[word.clone()].to_lowercase());
                !first.is_some_and(|word| explain.only.contains(&word.as_str()))
            });
            if let Some(ix) = refused {
                return self.tell(
                    format!(
                        "Execute Explain Analyze runs only queries and DML here; statement {} is neither.",
                        ix + 1
                    ),
                    cx,
                );
            }
        }
        let then: Then = Box::new(move |this, window, cx| this.explain(run, window, cx));
        let Some(reg) = self.registration(then, window, cx) else {
            return;
        };
        self.stop = Arc::default();
        let (stop, link) = (self.stop.clone(), self.link());
        let done = self
            .session
            .get_or_insert_with(Session::new)
            .run(move |conn| run_explain(conn, &reg, &link, &stop, units, explain));
        self.running = true;
        self.status = Some("Explaining…".into());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let plans = done.await.unwrap_or_else(|_| {
                vec![(
                    String::new(),
                    Err("The connection thread stopped unexpectedly.".into()),
                )]
            });
            let mut entries = Vec::new();
            for (sql, rows) in plans {
                let parsed = rows.and_then(|rows| match rows.iter().all(Vec::is_empty) {
                    true => Err("The server returned no plan.".to_owned()),
                    false => (explain.parse)(&sql, &rows),
                });
                match parsed {
                    Ok(statements) => entries.extend(statements.into_iter().map(Entry::Plan)),
                    Err(message) => entries.push(Entry::Failed { sql, message }),
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = false;
                let failed = entries
                    .iter()
                    .filter(|e| matches!(e, Entry::Failed { .. }))
                    .count();
                let plan = cx.new(|_| PlanView::new(dialect, entries, run));
                this.show_sheet(Sheet::Plan(plan), window, cx);
                let done = match run {
                    true => "Plan explained, its statements run and rolled back",
                    false => "Plan explained",
                };
                let told = match failed {
                    0 => done.to_owned(),
                    n => format!("{done} - {n} Error(s)"),
                };
                this.tell(told, cx);
            });
        })
        .detach();
    }

    /// A line in the status bar, stamped.
    fn tell(&mut self, text: String, cx: &mut Context<Self>) {
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        self.status = Some(format!("[{stamp}] {text}").into());
        cx.notify();
    }

    /// Escape in the editor closes the find bar first.
    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        match self.find_bar.read(cx).is_open() {
            true => self.find_bar.update(cx, |bar, cx| bar.close(window, cx)),
            false => cx.propagate(),
        }
    }

    fn drop_objects(
        &mut self,
        objects: &DraggedObjects,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A file's text, or for a file of another kind its path.
        let text = match &objects.file {
            Some(path) => match crate::files_panel::kind(path) {
                FileKind::Sql | FileKind::Text => {
                    match TextFile::read(path, Some(crate::text_editor::LIMIT)) {
                        Ok((_, text)) => text,
                        Err(text) => return Message::error("Insert", text).show(window, cx),
                    }
                }
                _ => path.display().to_string(),
            },
            None => objects.text.to_string(),
        };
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
    /// Edit › Code Folding: folds or opens the innermost fold at the
    /// caret, or all; makes the selected lines a fold, or opens the folds
    /// of the selected lines, taking away those made of a selection.
    fn fold(&mut self, command: FoldCommand, cx: &mut Context<Self>) {
        let folds = self.folds.clone();
        self.editor.update(cx, |editor, cx| {
            let text = editor.value().to_string();
            let range = editor.selected_range();
            let line_of = |offset: usize| text[..offset].matches('\n').count();
            let caret = line_of(range.start);
            // A selection to the start of a line ends on the line before.
            let last = match text[..range.end].ends_with('\n') && range.end > range.start {
                true => line_of(range.end) - 1,
                false => line_of(range.end),
            };
            let around = folds.borrow().around(caret);
            match command {
                FoldCommand::Collapse => {
                    if let Some(start) = around.into_iter().find(|start| !editor.is_folded(*start))
                    {
                        editor.set_folded(start, true, cx);
                    }
                }
                FoldCommand::Expand => {
                    if let Some(start) = around.into_iter().find(|start| editor.is_folded(*start)) {
                        editor.set_folded(start, false, cx);
                    }
                }
                FoldCommand::CollapseAll => {
                    for fold in folds.borrow().candidates() {
                        editor.set_folded(fold.start_line, true, cx);
                    }
                }
                FoldCommand::ExpandAll => editor.unfold_all(cx),
                FoldCommand::CollapseSelection if last > caret => {
                    folds.borrow_mut().add(caret..last);
                    editor.apply_highlighter_fold_candidates(folds.borrow().candidates(), cx);
                    editor.set_folded(caret, true, cx);
                }
                FoldCommand::CollapseSelection => {}
                // Opens the folds starting on the selected lines; those made
                // of a selection go.
                FoldCommand::ExpandSelection => {
                    let starts: Vec<usize> = folds
                        .borrow()
                        .candidates()
                        .iter()
                        .map(|fold| fold.start_line)
                        .filter(|start| (caret..=last).contains(start))
                        .collect();
                    for start in starts {
                        editor.set_folded(start, false, cx);
                        folds.borrow_mut().remove(start);
                    }
                    editor.apply_highlighter_fold_candidates(folds.borrow().candidates(), cx);
                }
            }
        });
    }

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

    fn text_is_empty(&self, cx: &App) -> bool {
        self.editor.read(cx).text().len() == 0
    }

    /// The script is `file`'s, as just read or saved.
    pub fn set_file(&mut self, file: TextFile, cx: &mut Context<Self>) {
        crate::recent::add(&file.path, cx);
        self.file = Some(file);
        self.edited = false;
        self.keep(cx);
        cx.notify();
    }

    /// File › Save, into the script's file; Save As, or Save of a script
    /// without one, asks where.
    fn save(&mut self, as_new: bool, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.file, as_new) {
            (Some(file), false) => self.write(file.clone(), window, cx),
            (current, _) => {
                let current = current.as_ref();
                let name = current.map_or("Untitled.sql".into(), TextFile::name);
                let this = cx.entity().downgrade();
                TextFile::ask(name, current, window, cx, move |file, window, cx| {
                    let _ = this.update(cx, |this, cx| this.write(file, window, cx));
                });
            }
        }
    }

    fn write(&mut self, file: TextFile, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        match file.write(&text) {
            Ok(()) => self.set_file(file, cx),
            Err(err) => {
                let text = format!("{} could not be saved: {err}", file.path.display());
                Message::error("Save", text).show(window, cx);
            }
        }
    }
}

/// What shows instead of the results.
enum Sheet {
    Description(OutputText),
    Plan(Entity<PlanView>),
}

/// Completion of `dialect`'s SQL at `location`, in `editor`; none for a
/// server WDS cannot browse.
fn complete(
    editor: &Entity<EditorState>,
    servers: &WeakEntity<Connections>,
    dialect: Option<Dialect>,
    location: Location,
    cx: &mut App,
) -> Option<Rc<SqlCompletions>> {
    let completions = dialect.map(|dialect| {
        let completions = Rc::new(SqlCompletions::new(servers.clone(), dialect, location));
        completions.preload(cx);
        completions
    });
    editor.update(cx, |editor, _| {
        let lsp = editor.lsp_mut();
        lsp.completion_provider = completions
            .clone()
            .map(|completions| completions as Rc<dyn CompletionProvider>);
        lsp.completion_menu.max_width = px(360.);
    });
    completions
}

/// Where Describe reads: the window's server and database, on the Servers
/// panel's connection.
struct Place {
    servers: WeakEntity<Connections>,
    server: ServerId,
    database: String,
}

impl Place {
    async fn read(
        &self,
        database: &str,
        reads: Reads,
        cx: &mut AsyncWindowContext,
    ) -> Result<Vec<Vec<Row>>, String> {
        if reads.is_empty() {
            return Ok(Vec::new());
        }
        self.servers
            .update(cx, |servers, _| {
                servers.query_all(&self.server, database, reads)
            })
            .map_err(|_| "The Servers panel is closed.".to_owned())?
            .await
    }
}

/// Describe's text of `name`, a `kind` as auto completion lists objects,
/// and the status line that tells of it.
async fn describe_object(
    dialect: Dialect,
    place: &Place,
    schema: &str,
    name: &str,
    kind: &str,
    cx: &mut AsyncWindowContext,
) -> Result<(String, String), String> {
    let database = place.database.as_str();
    // Named in the heading, unless it is a file (SQLite's).
    let file = !dialect.has_schemas() && !dialect.completion().default_schema.is_empty();
    let heading = if file { "" } else { database };
    let mut label = kind.to_owned();
    if let Some(first) = label.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let told = format!("{label} {schema}.{name} described");
    if kind.eq_ignore_ascii_case("table") {
        let forms = dialect.forms();
        let pair = vec![schema.to_owned(), name.to_owned()];
        let mut reads = forms.table_reads(schema, name);
        let own = reads.len();
        let indexes = dialect.catalog().part_query(TablePart::Indexes);
        reads.extend(indexes.map(|sql| (sql, pair.clone())));
        let grants = forms.all_column_grants();
        reads.extend(grants.map(|sql| (sql, pair.clone())));
        let rows = place.read(database, reads, cx).await?;
        let def = forms.table_def(schema, name, &rows[..own]);
        if def.columns.is_empty() {
            return Err(format!("{schema}.{name} is not there any more."));
        }
        let mut rest = rows[own..].iter();
        let index_names: Vec<String> = match indexes {
            Some(_) => rest
                .next()
                .map(|rows| rows.iter().map(|row| text_of(row, 0)).collect())
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let column_grants = match grants {
            Some(_) => rest
                .next()
                .map(|rows| forms.all_column_grant_list(rows))
                .unwrap_or_default(),
            None => Vec::new(),
        };
        // Each index's own reads, all in one go.
        let mut reads = Vec::new();
        let mut counts = Vec::new();
        for index in &index_names {
            let own = forms.index_reads(schema, name, index);
            counts.push(own.len());
            reads.extend(own);
        }
        let rows = place.read(database, reads, cx).await?;
        let mut at = 0;
        let mut indexes: Vec<IndexDef> = Vec::new();
        for (index, count) in index_names.iter().zip(counts) {
            if count > 0 {
                indexes.extend(forms.index_def(schema, name, index, &rows[at..at + count]));
            }
            at += count;
        }
        let text = describe::table(dialect, heading, &def, &indexes, &column_grants);
        return Ok((told, text));
    }
    let has_columns = ["view", "materialized view", "foreign table", "system view"]
        .iter()
        .any(|k| kind.eq_ignore_ascii_case(k));
    if !has_columns {
        return Err(format!(
            "{schema}.{name} is a {kind}; Describe shows tables and views."
        ));
    }
    let (in_database, reads) = crate::er_view::columns_read(dialect, database, schema, name);
    let rows = place.read(&in_database, reads, cx).await?;
    let columns = crate::er_view::columns_of(dialect, database, schema, name, &rows);
    let text = describe::columns(&label, heading, schema, name, &columns);
    Ok((told, text))
}

impl EventEmitter<DocumentEvent> for QueryWindow {}

impl Focusable for QueryWindow {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

impl Document for QueryWindow {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn title(&self, cx: &App) -> SharedString {
        let changed = if self.has_changes(cx) { "*" } else { "" };
        let name = self.file.as_ref().map_or("Untitled".into(), TextFile::name);
        format!("{} [{name}]{changed}", self.title).into()
    }

    fn file_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        if let Some(file) = self.file.as_mut()
            && let Some(path) = crate::work_area::moved(&file.path, from, to)
        {
            file.path = path;
            cx.notify();
        }
    }

    fn file(&self) -> Option<&std::path::Path> {
        self.file.as_ref().map(|file| file.path.as_path())
    }

    /// Its script, a result's rows not submitted, or a transaction open.
    fn has_changes(&self, cx: &App) -> bool {
        let script = match self.file {
            Some(_) => self.edited,
            None => !self.text_is_empty(cx),
        };
        script
            || self.state.transaction()
            || self
                .results
                .iter()
                .any(|result| result.grid.read(cx).delegate().pending().any())
    }

    fn activated(&mut self, cx: &mut Context<Self>) {
        self.show_menu(cx);
    }

    fn closed(&mut self, _: &mut Context<Self>) {
        self.closed = true;
        crate::history::remove(&self.history);
    }

    fn discard_text(&self) -> &'static str {
        match self.state.transaction() {
            true => {
                "Closing the window will roll back its open transaction and discard changes you've made."
            }
            false => "Closing the window will discard changes you've made.",
        }
    }
}
