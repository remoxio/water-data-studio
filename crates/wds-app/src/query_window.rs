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

enum Tool {
    Button {
        icon: AppIcon,
        tint: Tint,
        label: &'static str,
        action: Box<dyn Action>,
        /// Key context of the action's shortcut.
        context: Option<&'static str>,
        disabled: bool,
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

    fn disabled(mut self, to: bool) -> Self {
        if let Tool::Button { disabled, .. } = &mut self {
            *disabled = to;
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
        disabled: false,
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
        disabled: false,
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
        tool(I::FileDown, "Save Results", SaveResults).tint(Cyan),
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
        tool(I::CaseLower, "Text to Lower Case", ToLowerCase).tint(Orange),
        tool(I::CaseUpper, "Text to Upper Case", ToUpperCase).tint(Orange),
    ]
}

/// What the run row's buttons show of the window.
struct RunState {
    auto_complete: bool,
    auto_commit: bool,
    /// Something runs that Stop stops.
    busy: bool,
    transaction: bool,
    /// The window has a connection to close.
    connected: bool,
    parameters: bool,
}

fn second_row(state: RunState) -> Vec<Tool> {
    use AppIcon as I;
    use Tint::*;
    use Tool::Separator as Sep;
    vec![
        pending(I::Brackets, "Parse", "Query", "Parse").tint(Blue),
        tool(I::Play, "Execute", Execute).tint(Green),
        tool(I::PlayerSkipForward, "Execute Current", ExecuteCurrent).tint(Green),
        tool(I::BinaryTree, "Execute Explain", ExecuteExplain).tint(Cyan),
        tool(I::PlayerStop, "Stop", StopQuery)
            .tint(Red)
            .disabled(!state.busy),
        Sep,
        Tool::Toggle {
            icon: I::Bolt,
            tint: BlueGreen,
            label: "Auto Commit",
            action: Box::new(ToggleAutoCommit),
            on: state.auto_commit,
        },
        tool(I::CircleCheck, "Commit", CommitTransaction)
            .tint(Green)
            .disabled(!state.transaction),
        tool(I::Rotate2, "Rollback", RollbackTransaction)
            .tint(Orange)
            .disabled(!state.transaction),
        Sep,
        tool(I::RefreshCw, "Reconnect", ReconnectQuery).tint(Blue),
        tool(I::PlugOff, "Disconnect", DisconnectQuery)
            .tint(Red)
            .disabled(!state.connected),
        tool(I::Database, "Change Server Connection", ChangeServer).tint(Blue),
        Sep,
        Tool::Toggle {
            icon: I::Wand,
            tint: Cyan,
            label: "Auto Complete",
            action: Box::new(ToggleAutoComplete),
            on: state.auto_complete,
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
        Tool::Toggle {
            icon: I::Variable,
            tint: Blue,
            label: "Ask for Parameters",
            action: Box::new(ToggleParameters),
            on: state.parameters,
        },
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
        origin: Origin,
        /// The columns data masking hid.
        masked: Vec<usize>,
        unread: Option<Unread>,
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

/// A result's Save Results.
/// Shows the result as a chart instead of its grid, and back.
fn chart_button(ix: usize, on: bool, window: WeakEntity<QueryWindow>) -> impl IntoElement {
    let button = px((toolbar::ICON / 0.75).round());
    Button::new(("chart", ix))
        .ghost()
        .with_size(gpui_kit::component::Size::Size(button))
        .icon(Icon::new(AppIcon::ChartBar))
        .tooltip("Chart")
        .selected(on)
        .on_click(move |_, _, cx| {
            let _ = window.update(cx, |this, cx| this.toggle_chart(ix, cx));
        })
}

fn export_button(ix: usize, window: WeakEntity<QueryWindow>) -> impl IntoElement {
    let button = px((toolbar::ICON / 0.75).round());
    Button::new(("export", ix))
        .ghost()
        .with_size(gpui_kit::component::Size::Size(button))
        .icon(Icon::new(AppIcon::FileExport))
        .tooltip("Export")
        .on_click(move |_, win, cx| {
            let _ = window.update(cx, |this, cx| this.save_results(Some(ix), win, cx));
        })
}

/// A result's filters, each taken off by a click.
fn filter_buttons(ix: usize, grid: &ResultGrid, window: WeakEntity<QueryWindow>) -> Vec<Button> {
    grid.filters()
        .iter()
        .enumerate()
        .map(|(filter, condition)| {
            let window = window.clone();
            Button::new(("filter", ix * 1000 + filter))
                .outline()
                .xsmall()
                .label(grid.condition(condition))
                .child(Icon::new(AppIcon::X).xsmall())
                .tooltip("Remove this filter")
                .on_click(move |_, win, cx| {
                    let _ = window.update(cx, |this, cx| {
                        this.refilter(ix, |grid| grid.remove_filter(filter), win, cx)
                    });
                })
        })
        .collect()
}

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

struct ResultView {
    /// What follows the record count: ` [Time: 12ms]`.
    timing: String,
    grid: Entity<TableState<ResultGrid>>,
    /// Shows the rows with a value that has its text.
    filter: Entity<InputState>,
    /// The Form view's record among the rows shown, its names and values,
    /// and the box its number is typed in.
    record: usize,
    form: Entity<TableState<ResultGrid>>,
    record_number: Entity<InputState>,
    /// In place of the grid, once turned on.
    chart: Option<ChartView>,
    /// Where its large values are read again from.
    origin: Origin,
    /// The table its rows are changed in, once found: its schema and name,
    /// and the key's columns among the result's.
    table: Option<(String, String, Vec<usize>)>,
    saving: bool,
    /// Its rows not read yet; none once all are, or no more can be.
    paging: Option<Paging>,
    /// Where each page read after the first starts: its first row in the
    /// grid, and among the query's rows.
    pages: Vec<(usize, usize)>,
    /// The rows the query gives, once counted.
    count: Option<u64>,
    _subscriptions: [Subscription; 3],
}

/// A query's rows left to read after its first page.
struct Unread {
    cursor: Cursor,
    /// Its columns as the driver told them, to mask the rows read after.
    columns: Vec<wds_jdbc::Column>,
}

/// A result's rows still to read, a page at a time as its grid scrolls,
/// on the connection that ran it.
struct Paging {
    session: Session,
    unread: Unread,
    /// The query's rows read.
    read: usize,
    reading: bool,
    /// What runs once so many of the query's rows are read, or all are.
    waiting: Vec<(usize, Then)>,
}

/// A result set's chart: what it shows, and its points as last read.
struct ChartView {
    chart: result_chart::Chart,
    points: Vec<result_chart::Point>,
    labels: usize,
}

impl ResultView {
    fn summary(&self, cx: &App) -> String {
        let grid = self.grid.read(cx).delegate();
        let (shown, total) = grid.counts();
        let partly = match grid.sorted_partly() {
            true => " · only the rows read are sorted",
            false => "",
        };
        let count = self.count.filter(|count| *count > total as u64);
        let records = match (shown == total, count) {
            (true, Some(count)) => format!("{total} of {count} record(s)"),
            (true, None) => format!("{total} record(s)"),
            (false, _) => format!("{shown} of {total} record(s)"),
        };
        let more = match &self.paging {
            Some(paging) if paging.reading => ", reading more…",
            Some(_) if count.is_none() || shown != total => ", more as you scroll",
            _ => "",
        };
        format!("{records}{more}{}{partly}", self.timing)
    }

    /// Row `row` of the grid among the query's rows.
    fn query_row(&self, row: usize) -> usize {
        self.pages
            .iter()
            .rev()
            .find(|(first, _)| *first <= row)
            .map_or(row, |(first, query)| query + row - first)
    }

    /// The rows the filter lets through.
    fn records(&self, cx: &App) -> usize {
        self.grid.read(cx).delegate().counts().0
    }

    /// Reads the chart's points again, when it is on.
    fn read_chart(&mut self, cx: &App) {
        let grid = self.grid.read(cx).delegate();
        if let Some(view) = &mut self.chart {
            (view.points, view.labels) = result_chart::points(&view.chart, grid);
        }
    }

    /// Shows `record` in the Form view; the last when past it.
    fn show_record(&mut self, record: usize, window: &mut Window, cx: &mut App) {
        let count = self.records(cx);
        self.record = record.min(count.saturating_sub(1));
        let shown = (count > 0).then_some(self.record);
        let mut table = ResultGrid::record(self.grid.read(cx).delegate(), shown);
        self.form.update(cx, |form, cx| {
            if let Some(open) = form.delegate_mut().take_open() {
                table.set_open(open);
            }
            *form.delegate_mut() = table;
            form.refresh(cx);
        });
        let number = shown.map_or(String::new(), |record| (record + 1).to_string());
        self.record_number
            .update(cx, |input, cx| input.set_value(number, window, cx));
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
    /// Statements commit as each ends; off, they wait for Commit.
    auto_commit: bool,
    /// Something ran since the last Commit or Rollback, auto commit off.
    transaction: bool,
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
            auto_commit: true,
            transaction: false,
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

    /// The connection belongs to the old database.
    fn use_database(&mut self, database: String, cx: &mut Context<Self>) {
        if database != self.database {
            self.in_database(database, cx);
            self.session = None;
            self.transaction = false;
        }
    }

    /// The Database list's pick; an open transaction is rolled back first,
    /// once the user says so.
    fn pick_database(&mut self, database: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.transaction || database == self.database {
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
            auto_commit: self.auto_commit,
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
            auto_commit: self.auto_commit,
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
        if !self.transaction {
            self.auto_commit = !self.auto_commit;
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
                    this.auto_commit = true;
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
        if self.running || !self.transaction {
            return;
        }
        let Some(session) = self.session.clone() else {
            self.transaction = false;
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
                        this.transaction = false;
                        this.tell(if commit { "Committed" } else { "Rolled back" }.into(), cx);
                        if let Some(then) = then {
                            then(this, window, cx);
                        }
                    }
                    Err(message) => {
                        this.transaction = false;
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
        if !self.transaction {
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
        self.transaction = false;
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
        cx.spawn_in(window, async move |this, cx| {
            let opened = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| match opened {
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
        if !self.transaction {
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
                if this.transaction && ran.fresh {
                    outcomes.insert(0, Outcome::Error {
                        message: "The connection was lost, and the open transaction's statements with it.".into(),
                    });
                }
                this.transaction = !this.auto_commit && ran.open;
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

    /// Counts the rows of the results read in part, by running each query
    /// again as a count, after their first pages.
    fn count_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect else {
            return;
        };
        let runs = self.runs;
        for (ix, result) in self.results.iter().enumerate() {
            let Some(paging) = &result.paging else {
                continue;
            };
            let columns = paging.unread.columns.len();
            let Some(sql) = dialect.query_count(&result.origin.sql, columns) else {
                continue;
            };
            let stop = self.count_stop.clone();
            let done = paging.session.run(move |conn| match conn {
                Some(conn) => count_rows(conn, &sql, &stop),
                None => Err(String::new()),
            });
            cx.spawn_in(window, async move |this, cx| {
                // Not counted, it reads on without the count.
                let Ok(Ok(count)) = done.await else {
                    return;
                };
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.runs == runs
                        && let Some(result) = this.results.get_mut(ix)
                    {
                        result.count = Some(count);
                        this.refresh_text(window, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// The Text page: each result with its rows as read, between the messages.
    fn text_lines(&self, cx: &App) -> Vec<(String, bool)> {
        let mut lines = Vec::new();
        for part in &self.text {
            let ix = match part {
                TextPart::Line(line, error) => {
                    lines.push((line.clone(), *error));
                    continue;
                }
                TextPart::Result(ix) => *ix,
            };
            let Some(result) = self.results.get(ix) else {
                continue;
            };
            let table = result.grid.read(cx).delegate().table();
            let read = table.rows.len();
            let records = match result.count.filter(|count| *count > read as u64) {
                Some(count) => format!("{read} of {count} record(s)"),
                None => format!("{read} record(s)"),
            };
            let more = match result.paging {
                Some(_) => ", more as the grid scrolls",
                None => "",
            };
            let lines_of = output_text::table_lines(table);
            lines.extend(lines_of.into_iter().map(|line| (line, false)));
            lines.push((String::new(), false));
            lines.push((format!("{records} selected{more}{}", result.timing), false));
            lines.push((String::new(), false));
        }
        lines
    }

    /// Fills the Text page again when it shows, else once it does.
    fn refresh_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.text_stale = self.output != Output::Text;
        if !self.text_stale {
            let lines = self.text_lines(cx);
            self.results_text.set(&lines, window, cx);
        }
    }

    /// Shows record `record` of result `ix` in the Form view, once the rows
    /// up to it are read.
    fn go_to_record(
        &mut self,
        ix: usize,
        record: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let records = result.records(cx);
        if record < records || result.paging.is_none() {
            result.show_record(record, window, cx);
            return cx.notify();
        }
        // Each row read is one record at most.
        let more = record.saturating_add(1) - records;
        let then: Then = Box::new(move |this, window, cx| {
            if let Some(result) = this.results.get_mut(ix) {
                result.show_record(record, window, cx);
            }
        });
        self.fetch(ix, more, Some(then), window, cx);
    }

    /// Reads `more` more of result `ix`'s rows, a page at least, all with
    /// `usize::MAX`; `then` runs once they are read, or none are left.
    fn fetch(
        &mut self,
        ix: usize,
        more: usize,
        then: Option<Then>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let Some(paging) = &mut result.paging else {
            if let Some(then) = then {
                then(self, window, cx);
            }
            return;
        };
        let upto = paging.read.saturating_add(more);
        if let Some(then) = then {
            paging.waiting.push((upto, then));
        }
        if !paging.reading {
            self.read_rows(ix, upto, window, cx);
        }
    }

    /// Reads result `ix`'s rows till `upto` of them are read, a page at least.
    fn read_rows(&mut self, ix: usize, upto: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reg) = self.current_registration(cx) else {
            return;
        };
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let Some(paging) = &mut result.paging else {
            return;
        };
        paging.reading = true;
        let rows = upto.saturating_sub(paging.read).max(PAGE);
        let (cursor, columns) = (paging.unread.cursor, paging.unread.columns.clone());
        let sql = result.origin.sql.clone();
        let done = paging.session.run(move |conn| {
            let Some(conn) = conn else {
                return Err("The connection the query ran on is closed.".to_owned());
            };
            let (rows, more) = conn
                .fetch(cursor, rows)
                .map_err(|err| error_text(&err.to_string()))?;
            let (_, rows) = crate::export_data::masked(&reg, &sql, &columns, rows);
            Ok((rows, more))
        });
        let runs = self.runs;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let fetched = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                if this.runs == runs {
                    this.fetched(ix, fetched, window, cx);
                }
            });
        })
        .detach();
    }

    /// Adds the rows read to result `ix`'s grid.
    fn fetched(
        &mut self,
        ix: usize,
        fetched: Result<(Vec<Row>, bool), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        let Some(mut paging) = result.paging.take() else {
            return;
        };
        paging.reading = false;
        let (rows, more) = match fetched {
            Ok(fetched) => fetched,
            Err(message) => {
                result
                    .grid
                    .update(cx, |grid, _| grid.delegate_mut().stop_loading());
                self.tell(format!("Reading more rows failed: {message}"), cx);
                self.refresh_text(window, cx);
                for (_, then) in paging.waiting {
                    then(self, window, cx);
                }
                return cx.notify();
            }
        };
        let first = result.grid.read(cx).delegate().table().rows.len();
        result.pages.push((first, paging.read));
        paging.read += rows.len();
        let columns = result.grid.read(cx).delegate().table().columns.clone();
        let ended = !more;
        result.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.append(ResultTable {
                columns,
                rows,
                truncated: more,
            });
            if ended {
                delegate.stop_loading();
            }
            cx.notify();
        });
        result.read_chart(cx);
        // The record shown may have been sorted after rows read now.
        result.show_record(result.record, window, cx);
        let read = paging.read;
        let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut paging.waiting)
            .into_iter()
            .partition(|(upto, _)| ended || *upto <= read);
        if !ended {
            let upto = waiting.iter().map(|(upto, _)| *upto).max();
            paging.waiting = waiting;
            result.paging = Some(paging);
            if let Some(upto) = upto {
                self.read_rows(ix, upto, window, cx);
            }
        }
        self.refresh_text(window, cx);
        for (_, then) in done {
            then(self, window, cx);
        }
        cx.notify();
    }

    /// The registration the window runs as, without asking for a login.
    fn current_registration(&self, cx: &mut App) -> Option<Registration> {
        let (server, database) = (&self.server, &self.database);
        self.servers
            .update(cx, |servers, _| match &self.password {
                Some(password) => servers.registration_as(server, database, &self.login, password),
                None => servers.registration_for(server, database),
            })
            .ok()
            .flatten()
    }

    /// Finds the tables the results' rows can be changed in, on the edit
    /// connection; the others are told read only, with why.
    fn find_tables(
        &mut self,
        lookups: Vec<(usize, Origin, Vec<wds_jdbc::Column>, Vec<usize>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(dialect), Some(reg)) = (self.dialect, self.current_registration(cx)) else {
            return;
        };
        if lookups.is_empty() {
            return;
        }
        let session = self.edit_session.get_or_insert_with(Session::new);
        let found = session.run(move |conn| {
            if let Err(err) = session::connect(conn, &reg) {
                let why = error_text(&err.to_string());
                return lookups
                    .into_iter()
                    .map(|(ix, ..)| (ix, Err(why.clone())))
                    .collect();
            }
            let conn = conn.as_ref().expect("connected above");
            lookups
                .into_iter()
                .map(|(ix, origin, columns, masked)| {
                    let found = writable(conn, dialect, &origin, &columns, &masked);
                    (ix, found)
                })
                .collect::<Vec<_>>()
        });
        let runs = self.runs;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(found) = found.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.runs != runs {
                    return;
                }
                for (ix, found) in found {
                    let Some(result) = this.results.get_mut(ix) else {
                        continue;
                    };
                    match found {
                        Ok(Writable {
                            schema,
                            table,
                            key,
                            writable,
                            names,
                        }) => {
                            result.table = Some((schema, table, key));
                            result.grid.update(cx, |grid, _| {
                                grid.delegate_mut().set_writable(writable, names)
                            });
                        }
                        Err(why) => result
                            .grid
                            .update(cx, |grid, _| grid.delegate_mut().set_read_only(why)),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The statements of result `ix`'s changes.
    fn result_statements(&self, ix: usize, cx: &App) -> Option<Vec<(String, bool)>> {
        let result = self.results.get(ix)?;
        let (schema, table, key) = result.table.as_ref()?;
        let dialect = self.dialect?;
        let quote = cx.global::<Options>().quote(dialect);
        let grid = result.grid.read(cx).delegate();
        Some(table_data::statements(
            grid,
            dialect,
            (schema, table),
            key,
            quote,
        ))
    }

    fn preview_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        result
            .grid
            .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx));
        if let (Some(statements), Some(dialect)) = (self.result_statements(ix, cx), self.dialect) {
            table_data::preview(&statements, dialect, window, cx);
        }
    }

    /// Submits result `ix`'s changes, asking first when rows are to be
    /// deleted.
    fn submit_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        result
            .grid
            .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx));
        let pending = result.grid.read(cx).delegate().pending();
        if !pending.any() || result.saving {
            return;
        }
        let this = cx.entity().downgrade();
        table_data::confirm(pending, window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.save_result(ix, window, cx));
        });
    }

    /// Runs result `ix`'s changes in one transaction; they are kept in the
    /// grid as submitted, or as they were when one failed.
    fn save_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(statements), Some(reg)) = (
            self.result_statements(ix, cx),
            self.current_registration(cx),
        ) else {
            return;
        };
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        if statements.is_empty() {
            result
                .grid
                .update(cx, |grid, _| grid.delegate_mut().revert(None));
            return cx.notify();
        }
        result.saving = true;
        // With auto commit off they join the open transaction.
        let done = match self.auto_commit {
            true => self
                .edit_session
                .get_or_insert_with(Session::new)
                .run(move |conn| table_data::run_changes(conn, &reg, &statements)),
            false => {
                let link = self.link();
                self.session
                    .get_or_insert_with(Session::new)
                    .run(move |conn| {
                        open(conn, &reg, &link)?;
                        table_data::run_changes(conn, &reg, &statements)
                    })
            }
        };
        let joins = !self.auto_commit;
        let runs = self.runs;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(result) = this.results.get_mut(ix).filter(|_| this.runs == runs) else {
                    return;
                };
                result.saving = false;
                match saved {
                    Ok(()) => {
                        result.grid.update(cx, |grid, cx| {
                            grid.clear_selection(cx);
                            grid.delegate_mut().accept();
                        });
                        this.transaction |= joins;
                        this.refilter(ix, |_| {}, window, cx);
                    }
                    Err(err) => Message::error("Submit Changes", err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the large value of result `ix`'s row `row` and column `col`
    /// again, on the window's connection, and opens it.
    fn read_value(
        &mut self,
        ix: usize,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        let grid = result.grid.read(cx).delegate();
        let Some(summary) = grid.large(row, col).cloned() else {
            return;
        };
        let table = grid.table();
        let column = &table.columns[col];
        let (title, type_name) = (column.name.clone(), column.type_name.clone());
        let values = (0..table.columns.len())
            .map(|c| match grid.large(row, c) {
                Some(_) => None,
                None => table.rows[row][c].clone(),
            })
            .collect();
        let request = Request {
            origin: result.origin.clone(),
            row: result.query_row(row),
            column: col,
            summary,
            columns: table.columns.clone(),
            values,
            dialect: self.dialect,
        };
        let Some(session) = self.session.clone() else {
            let text = "The connection the query ran on is closed. Run the query again.";
            Message::information("View Value", text).show(window, cx);
            return;
        };
        let closed =
            || "The connection the query ran on is closed. Run the query again.".to_owned();
        let read = session.run(move |conn| match conn {
            Some(conn) => large_values::read(conn, &request),
            None => Err(closed()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = read
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let _ = this.update_in(cx, |_, window, cx| match read {
                Ok((Some(value), at)) => {
                    let save: SaveWhole = Rc::new(move |path| {
                        let at = at.clone();
                        session.run(move |conn| match conn {
                            Some(conn) => conn
                                .save_value(&at, &path)
                                .map_err(|err| error_text(&err.to_string())),
                            None => Err(closed()),
                        })
                    });
                    value_viewer::open_read(title, &type_name, value, save, window, cx);
                }
                Ok((None, _)) => {
                    let text = "The value is NULL now. Run the query again.";
                    Message::information("View Value", text).show(window, cx);
                }
                Err(text) => Message::error("View Value", error_text(&text)).show(window, cx),
            });
        })
        .detach();
    }

    /// Reads the large value in row `row` of result `ix`'s Form view.
    fn read_record_value(
        &mut self,
        ix: usize,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        if let Some(record) = result.grid.read(cx).delegate().table_row(result.record) {
            self.read_value(ix, record, row, window, cx);
        }
    }

    fn render_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let text = |output: &OutputText| {
            div()
                .flex_1()
                .min_h_0()
                .child(Editor::new(&output.editor).readonly(true).size_full())
                .into_any_element()
        };
        if let Some(sheet) = &self.sheet {
            let (label, page) = match sheet {
                Sheet::Description(description) => ("Describe", text(description)),
                Sheet::Plan(plan) => ("Plan", plan.clone().into_any_element()),
            };
            return v_flex()
                .size_full()
                .child(
                    TabBar::new("results")
                        .underline()
                        .small()
                        .px_2()
                        .selected_index(0)
                        .child(Tab::new().label(label)),
                )
                .child(v_flex().flex_1().min_h_0().child(page))
                .into_any_element();
        }
        if self.messages.is_empty() {
            return div().size_full().bg(theme.muted).into_any_element();
        }
        let as_text = self.output == Output::Text;
        let page = match (as_text, self.result_tab) {
            (true, _) => text(&self.results_text),
            (false, 0) if self.output == Output::Form => self.render_forms(cx),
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

    /// A result's changes not submitted, with Revert, Preview SQL and
    /// Submit.
    fn pending_buttons(&self, ix: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(result) = self.results.get(ix) else {
            return Vec::new();
        };
        let pending = result.grid.read(cx).delegate().pending();
        if !pending.any() {
            return Vec::new();
        }
        let button = |id: &'static str, icon: AppIcon, label: &'static str| {
            Button::new((id, ix))
                .ghost()
                .xsmall()
                .icon(icon)
                .label(label)
        };
        vec![
            div().child(pending.text()).into_any_element(),
            button("revert", AppIcon::Undo2, "Revert")
                .tooltip("Drop the changes not submitted")
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(result) = this.results.get(ix) {
                        result
                            .grid
                            .update(cx, |grid, _| grid.delegate_mut().revert(None));
                    }
                    this.refilter(ix, |_| {}, window, cx);
                }))
                .into_any_element(),
            button("preview", AppIcon::FileCode, "Preview SQL")
                .tooltip("Show the statements Submit runs")
                .on_click(
                    cx.listener(move |this, _, window, cx| this.preview_result(ix, window, cx)),
                )
                .into_any_element(),
            button("submit", AppIcon::Check, "Submit")
                .tooltip("Save the changes in one transaction")
                .loading(result.saving)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.submit_result(ix, window, cx)),
                )
                .into_any_element(),
        ]
    }

    /// The result sets one below the other, each grid as tall as its rows up
    /// to [`STACKED_ROWS`]; one alone fills the page.
    fn render_grids(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, radius, muted, muted_bg) = (
            theme.border,
            theme.radius,
            theme.muted_foreground,
            theme.muted,
        );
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
                        .border_color(border)
                        .rounded(radius)
                        .overflow_hidden()
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &Copy, _, cx| result_grid::copy(&grid, false, cx)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &CopyWithHeaders, _, cx| result_grid::copy(&grid, true, cx)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &SelectAll, _, cx| grid.update(cx, result_grid::select_all)
                })
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &ViewValue, window, cx| result_grid::view_value(&grid, window, cx)
                })
                .on_action(
                    cx.listener(move |this, action: &FilterByValue, window, cx| {
                        let (row, col, only) = (action.row, action.col, action.only);
                        let filter = |grid: &mut ResultGrid| {
                            let value = grid.shown_value(row, col).map(str::to_owned);
                            grid.filter_by(col, value, only);
                        };
                        this.refilter(ix, filter, window, cx);
                    }),
                )
                .on_action(cx.listener(move |this, _: &ClearFilters, window, cx| {
                    this.refilter(ix, ResultGrid::clear_filters, window, cx)
                }))
                .on_action({
                    let grid = result.grid.clone();
                    move |_: &EditCell, window, cx| {
                        grid.update(cx, |grid, cx| ResultGrid::edit_selected(grid, window, cx))
                    }
                })
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &SetNull, _, cx| {
                        grid.update(cx, ResultGrid::set_null);
                        cx.notify();
                    }
                }))
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &AddRow, window, cx| {
                        grid.update(cx, |grid, cx| {
                            ResultGrid::add_row_after_selection(grid, window, cx)
                        });
                        cx.notify();
                    }
                }))
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &RemoveRows, _, cx| {
                        grid.update(cx, ResultGrid::remove_rows);
                        cx.notify();
                    }
                }))
                .on_action(cx.listener({
                    let grid = result.grid.clone();
                    move |_, _: &RevertRows, _, cx| {
                        grid.update(cx, ResultGrid::revert_rows);
                        cx.notify();
                    }
                }))
                .child(
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .text_color(muted)
                        .when(!alone, |summary| {
                            summary.bg(muted_bg).border_b_1().border_color(border)
                        })
                        .child(div().flex_1().child(result.summary(cx)))
                        .children(self.pending_buttons(ix, cx))
                        .children(filter_buttons(
                            ix,
                            result.grid.read(cx).delegate(),
                            cx.entity().downgrade(),
                        ))
                        .child(chart_button(
                            ix,
                            result.chart.is_some(),
                            cx.entity().downgrade(),
                        ))
                        .child(export_button(ix, cx.entity().downgrade()))
                        .child(
                            div()
                                .w(px(200.))
                                .child(Input::new(&result.filter).small().cleanable(true)),
                        ),
                )
                .child(if let Some(chart) = &result.chart {
                    let chart = self.render_chart(ix, chart, cx);
                    match alone {
                        true => chart,
                        false => div()
                            .flex_none()
                            .h(px(STACKED_CHART))
                            .flex()
                            .flex_col()
                            .child(chart)
                            .into_any_element(),
                    }
                } else if alone {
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

    /// The result sets one below the other a record at a time: each
    /// column's name and value, under the record's number to go to.
    fn render_forms(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let alone = self.results.len() == 1;
        let row = gpui_kit::component::Size::Small.table_row_height();
        let forms = self.results.iter().enumerate().map(|(ix, result)| {
            let rows = result
                .form
                .read(cx)
                .delegate()
                .rows_count(cx)
                .clamp(1, STACKED_ROWS);
            let (records, total) = result.grid.read(cx).delegate().counts();
            let at = result.record;
            let this = cx.entity().downgrade();
            let go = |id: &'static str,
                      icon: AppIcon,
                      tooltip: &'static str,
                      to: fn(usize) -> usize,
                      on: bool| {
                let this = this.clone();
                Button::new((id, ix))
                    .ghost()
                    .small()
                    .icon(icon)
                    .tooltip(tooltip)
                    .disabled(!on)
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            if let Some(result) = this.results.get(ix) {
                                let record = to(result.record);
                                this.go_to_record(ix, record, window, cx);
                            }
                        });
                    })
            };
            let unread = result.paging.as_ref();
            let count = result
                .count
                .filter(|count| unread.is_some() && *count > total as u64);
            let of = match (records == total, count) {
                (true, Some(count)) => format!("of {count}"),
                (true, None) => format!("of {total}"),
                (false, _) => format!("of {records} (filtered from {total})"),
            };
            let of = match unread {
                Some(paging) if paging.reading => format!("{of}, reading…"),
                Some(_) if count.is_none() || records != total => format!("{of}, more to read"),
                _ => of,
            };
            let later = at + 1 < records || unread.is_some();
            let form = DataTable::new(&result.form)
                .stripe(true)
                .column_lines(true)
                .small();
            v_flex()
                .when(alone, |result| result.flex_1().min_h_0())
                .when(!alone, |result| {
                    result
                        .flex_none()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .overflow_hidden()
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &Copy, _, cx| result_grid::copy(&form, false, cx)
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &CopyWithHeaders, _, cx| result_grid::copy(&form, true, cx)
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &SelectAll, _, cx| form.update(cx, result_grid::select_all)
                })
                .on_action({
                    let form = result.form.clone();
                    move |_: &ViewValue, window, cx| result_grid::view_value(&form, window, cx)
                })
                .child(
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_1()
                        .items_center()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .when(!alone, |bar| {
                            bar.bg(theme.muted).border_b_1().border_color(theme.border)
                        })
                        .child("Record:")
                        .child(go(
                            "first",
                            AppIcon::ChevronLeftPipe,
                            "First",
                            |_| 0,
                            at > 0,
                        ))
                        .child(go(
                            "previous",
                            AppIcon::ChevronLeft,
                            "Previous",
                            |at| at.saturating_sub(1),
                            at > 0,
                        ))
                        .child(
                            div()
                                .w(px(80.))
                                .child(Input::new(&result.record_number).small()),
                        )
                        .child(go(
                            "next",
                            AppIcon::ChevronRight,
                            "Next",
                            |at| at + 1,
                            later,
                        ))
                        .child(go(
                            "last",
                            AppIcon::ChevronRightPipe,
                            "Last",
                            |_| usize::MAX,
                            later,
                        ))
                        .child(div().pl_1().child(of)),
                )
                .child(if alone {
                    form.into_any_element()
                } else {
                    div()
                        .flex_none()
                        .h(row * (rows + 1) as f32 + px(16.))
                        .child(form)
                        .into_any_element()
                })
        });
        let page = v_flex().id("forms").flex_1().min_h_0();
        if alone {
            page.children(forms).into_any_element()
        } else {
            page.gap_3()
                .p_2()
                .pr_5()
                .children(forms)
                .overflow_y_scrollbar()
                .into_any_element()
        }
    }

    /// Changes which rows result `ix` shows or their order, and shows its
    /// first record.
    fn refilter(
        &mut self,
        ix: usize,
        change: impl FnOnce(&mut ResultGrid),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        result.grid.update(cx, |grid, cx| {
            grid.clear_selection(cx);
            change(grid.delegate_mut());
            cx.notify();
        });
        result.read_chart(cx);
        result.show_record(0, window, cx);
        cx.notify();
    }

    /// Shows result `ix` as a chart, or as its grid again.
    fn toggle_chart(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        result.chart = match result.chart.take() {
            Some(_) => None,
            None => Some(ChartView {
                chart: result_chart::Chart::default(),
                points: Vec::new(),
                labels: 0,
            }),
        };
        result.read_chart(cx);
        cx.notify();
    }

    fn change_chart(
        &mut self,
        ix: usize,
        change: &dyn Fn(&mut result_chart::Chart),
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.results.get_mut(ix) else {
            return;
        };
        if let Some(view) = &mut result.chart {
            change(&mut view.chart);
        }
        result.read_chart(cx);
        cx.notify();
    }

    /// Result `ix`'s chart, with what it charts above it.
    fn render_chart(&self, ix: usize, view: &ChartView, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let grid = self.results[ix].grid.read(cx).delegate();
        let (label, value) = result_chart::columns(&view.chart, grid);
        let names: Vec<SharedString> = grid
            .columns()
            .iter()
            .map(|column| column.name.clone().into())
            .collect();
        let numeric: Vec<usize> = (0..names.len()).filter(|col| grid.numeric(*col)).collect();
        let this = cx.entity().downgrade();
        let pick = move |change: Change| {
            let this = this.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.change_chart(ix, &*change, cx));
            }
        };
        let choose = |id: &'static str, text: String, items: Vec<(SharedString, bool, Change)>| {
            let pick = pick.clone();
            Button::new((id, ix))
                .ghost()
                .small()
                .label(text)
                .dropdown_caret(true)
                .disabled(items.is_empty())
                .dropdown_menu(move |mut menu, _, _| {
                    for (label, checked, change) in &items {
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(*checked)
                                .on_click(pick(change.clone())),
                        );
                    }
                    menu
                })
        };
        let label_items = names
            .iter()
            .enumerate()
            .map(|(col, name)| {
                let change: Change = Rc::new(move |chart| chart.label = Some(col));
                (name.clone(), col == label, change)
            })
            .collect();
        let counting = view.chart.total == Total::Count;
        let value_items = match counting {
            true => Vec::new(),
            false => numeric
                .iter()
                .filter(|col| **col != label)
                .map(|col| {
                    let col = *col;
                    let change: Change = Rc::new(move |chart| chart.value = Some(col));
                    (names[col].clone(), Some(col) == value, change)
                })
                .collect(),
        };
        let total_items = result_chart::TOTALS
            .iter()
            .map(|(total, name)| {
                let total = *total;
                let change: Change = Rc::new(move |chart| chart.total = total);
                (SharedString::from(*name), total == view.chart.total, change)
            })
            .collect();
        let value_text = match (counting, value) {
            (true, _) => "Values: rows".to_owned(),
            (false, Some(col)) => format!("Values: {}", names[col]),
            (false, None) => "Values: none".to_owned(),
        };
        let total_name = result_chart::TOTALS
            .iter()
            .find(|(total, _)| *total == view.chart.total)
            .map_or("Sum", |(_, name)| *name);
        let (points, labels) = (view.points.len(), view.labels);
        let note = match (view.chart.kind, points < labels) {
            (ChartKind::Pie, true) => format!("{points} largest of {labels} labels"),
            (_, true) => format!("First {points} of {labels} labels"),
            (_, false) => format!("{labels} label(s)"),
        };
        let kinds = result_chart::KINDS.iter().map(|(kind, name, icon)| {
            let kind = *kind;
            Button::new((*name, ix))
                .ghost()
                .small()
                .icon(*icon)
                .tooltip(*name)
                .selected(view.chart.kind == kind)
                .on_click(pick(Rc::new(move |chart| chart.kind = kind)))
        });
        let this = cx.entity().downgrade();
        let bar = h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .children(kinds)
            .child(separator(cx))
            .child(choose(
                "chart-labels",
                format!("Labels: {}", names[label]),
                label_items,
            ))
            .child(choose("chart-values", value_text, value_items))
            .child(choose("chart-total", total_name.to_owned(), total_items))
            .child(div().flex_1())
            .child(div().text_sm().text_color(muted).child(note))
            .child(
                Button::new(("chart-export", ix))
                    .ghost()
                    .small()
                    .icon(AppIcon::FileExport)
                    .tooltip("Save Chart")
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, png: bool| {
                            let this = this.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = this
                                    .update(cx, |this, cx| this.export_chart(ix, png, window, cx));
                            })
                        };
                        menu.item(item("Save as PNG…", true))
                            .item(item("Save as SVG…", false))
                    }),
            );
        let body = match view.points.is_empty() {
            true => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .child(match value {
                    None if !counting => {
                        "The result has no column of numbers: count its rows instead."
                    }
                    _ => "There is nothing to chart.",
                })
                .into_any_element(),
            false => result_chart::render(view.chart.kind, view.points.clone(), cx),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(div().flex_1().min_h_0().p_4().child(body))
            .into_any_element()
    }

    /// Saves result `ix`'s chart as PNG or SVG.
    fn export_chart(&mut self, ix: usize, png: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = self.results.get(ix) else {
            return;
        };
        let Some(view) = &result.chart else {
            return;
        };
        let grid = result.grid.read(cx).delegate();
        let (label, value) = result_chart::columns(&view.chart, grid);
        let name = |col: usize| grid.columns()[col].name.clone();
        let total = result_chart::TOTALS
            .iter()
            .find(|(total, _)| *total == view.chart.total)
            .map_or("Sum", |(_, name)| *name);
        let title = match value {
            Some(col) => format!("{total} of {} by {}", name(col), name(label)),
            None => format!("Rows by {}", name(label)),
        };
        let colors = result_chart::colors(cx);
        let svg = result_chart::svg(view.chart.kind, &view.points, &title, &colors);
        let file = format!("{}.{}", name(label), if png { "png" } else { "svg" });
        let folder = self
            .chart_folder
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| ".".into());
        let picked = cx.prompt_for_new_path(&folder, Some(&file));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let written = cx
                .background_spawn({
                    let path = path.clone();
                    async move {
                        let bytes = match png {
                            true => crate::er_view::png_of(&svg)?,
                            false => svg.into_bytes(),
                        };
                        std::fs::write(&path, bytes).map_err(|err| err.to_string())
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.chart_folder = path.parent().map(|folder| folder.to_path_buf());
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
        let half = self.results_height.is_none();
        let height = match self.results_height {
            Some(height) if room > 0. => height.min((room - MIN_EDITOR).max(MIN_RESULTS)),
            Some(height) => height,
            None => room / 2.,
        };
        let (from, to) = if hidden { (height, 0.) } else { (0., height) };
        let sized = |panel: Stateful<Div>, height: f32| {
            panel.flex_none().flex_basis(px(height)).h(px(height))
        };
        // Half grows with the editor, as the window is resized.
        let shown = move |panel: Stateful<Div>, height: f32| match half && !hidden {
            true => panel.flex_1().min_h_0(),
            false => sized(panel, height),
        };
        let resizing = self.resizing.clone();
        let panel = div()
            .id(("query-results", cx.entity_id()))
            .relative()
            .w_full();
        let panel = shown(panel, to)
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
        let sliding = self.slid_at.is_some_and(|at| at.elapsed() < SLIDE);
        let panel = match (self.slides, sliding) {
            // As it was left: no slide on opening or on coming back.
            (_, false) => panel.into_any_element(),
            (slide, true) => panel
                .with_animation(
                    ("query-results-slide", slide),
                    Animation::new(SLIDE).with_easing(ease_in_out_cubic),
                    move |panel, delta| match delta < 1. {
                        true => sized(panel, from + (to - from) * delta),
                        false => shown(panel, to),
                    },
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
                let held = resizing.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
                    if phase == DispatchPhase::Bubble {
                        held.set(false);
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

    /// Results hidden, as grids or as text; `compact`, icons alone.
    fn render_output_switch(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let primary = cx.theme().primary;
        let tab = |label: &'static str, icon: AppIcon, on: bool| {
            let icon = Icon::new(icon).size(px(toolbar::ICON));
            Tab::new().child(
                h_flex()
                    .id(label)
                    .gap_1p5()
                    .child(if on { icon.text_color(primary) } else { icon })
                    .when(!compact, |tab| tab.child(label))
                    .when(compact, |tab| {
                        tab.tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                    }),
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
            .child(tab("Form", AppIcon::Form, self.output == Output::Form))
            .child(tab("Text", AppIcon::AlignLeft, self.output == Output::Text))
            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                this.show_output(OUTPUTS[*ix], window, cx)
            }))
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

    /// Save Results on result `ix`.
    /// Save Results on the results of the run, or on result `ix` alone.
    pub fn save_results(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.results.is_empty() {
            window.push_notification(Notification::info("There are no results to save."), cx);
            return;
        }
        // Every row, as when all were read at once.
        let unread = (0..self.results.len())
            .filter(|at| ix.is_none_or(|ix| ix == *at))
            .find(|at| self.results[*at].paging.is_some());
        if let Some(unread) = unread {
            let then: Then = Box::new(move |this, window, cx| this.save_results(ix, window, cx));
            return self.fetch(unread, usize::MAX, Some(then), window, cx);
        }
        let records = |result: &ResultView| result.grid.read(cx).delegate().counts().0;
        let several = self.results.len() > 1;
        let saved = match ix.and_then(|ix| self.results.get(ix).map(|result| (ix, result))) {
            Some((ix, result)) => save_results::Saved {
                grids: vec![result.grid.clone()],
                label: match several {
                    true => format!("Result {}: {} record(s)", ix + 1, records(result)),
                    false => format!("{} record(s)", records(result)),
                },
                page: None,
                number: several.then_some(ix + 1),
            },
            None => save_results::Saved {
                grids: self
                    .results
                    .iter()
                    .map(|result| result.grid.clone())
                    .collect(),
                label: match several {
                    true => format!("All {} results", self.results.len()),
                    false => format!("{} record(s)", records(&self.results[0])),
                },
                page: Some(
                    self.text_lines(cx)
                        .into_iter()
                        .map(|(line, _)| line + "\n")
                        .collect(),
                ),
                number: None,
            },
        };
        save_results::open(saved, window, cx);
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
        cx.spawn_in(window, async move |this, cx| {
            let described = match found.await {
                None => Err(format!("{written} is not a table or view here.")),
                Some((schema, name, kind)) => {
                    describe_object(dialect, &place, &schema, &name, &kind, cx).await
                }
            };
            let _ = this.update_in(cx, |this, window, cx| match described {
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
                    disabled,
                } => {
                    let editor = self.editor.clone();
                    // A disabled button's icon takes the theme's dimmed colour.
                    let tint = if disabled { Tint::Neutral } else { tint };
                    bar.child(
                        Button::new((id, ix))
                            .icon(tinted(icon, tint, cx))
                            .disabled(disabled)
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

fn tinted(icon: AppIcon, tint: Tint, cx: &App) -> Icon {
    let icon = Icon::new(icon);
    match tint.color(cx) {
        Some(color) => icon.text_color(color),
        None => icon,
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

/// A batch's statements for a server WDS knows no SQL of: without their
/// `;`, but a block's `END;`.
fn one_by_one(batch: &str) -> Vec<String> {
    let syntax = sql_edit::Syntax::of(None);
    format::statement_ranges(batch, None)
        .into_iter()
        .map(|range| batch[range].trim())
        .filter(|statement| !sql_edit::words(statement, syntax).is_empty())
        .map(|statement| {
            let block = statement
                .get(statement.len().saturating_sub(4)..)
                .is_some_and(|end| end.eq_ignore_ascii_case("END;"));
            match block {
                true => statement.to_owned(),
                false => statement.trim_end_matches(';').trim_end().to_owned(),
            }
        })
        .collect()
}

/// What Execute runs without a selection.
#[derive(Clone, Copy)]
enum Scope {
    Script,
    /// The statement at the caret.
    Current,
}

/// How a window's connection runs: what stops its statements, and
/// whether each commits as it ends.
#[derive(Clone)]
struct Link {
    canceller: Canceller,
    auto_commit: bool,
}

/// Connects unless connected, and runs the connection `link`'s way; true
/// for a new connection.
fn open(conn: &mut Option<Connection>, reg: &Registration, link: &Link) -> Result<bool, String> {
    let fresh = conn.is_none();
    session::connect(conn, reg).map_err(|err| error_text(&err.to_string()))?;
    let connection = conn.as_ref().expect("connected above");
    connection.cancelled_by(link.canceller.clone());
    connection
        .set_auto_commit(link.auto_commit)
        .map_err(|err| error_text(&err.to_string()))?;
    Ok(fresh)
}

/// Runs on the window's session thread: the plan texts of each statement
/// or batch, or why there are none. With auto commit off, what runs is
/// rolled back to a savepoint, the transaction kept.
#[allow(clippy::type_complexity)]
fn run_explain(
    conn: &mut Option<Connection>,
    reg: &Registration,
    link: &Link,
    stop: &AtomicBool,
    units: Vec<String>,
    explain: &Explain,
) -> Vec<(String, Result<Vec<Vec<Row>>, String>)> {
    if let Err(message) = open(conn, reg, link) {
        return vec![(String::new(), Err(message))];
    }
    let connection = conn.as_ref().expect("connected above");
    for sql in explain.before {
        if let Err(err) = connection.execute_checked(sql, None) {
            return vec![(sql.to_string(), Err(error_text(&err.to_string())))];
        }
    }
    let mut lost = false;
    let plans = units
        .into_iter()
        .take_while(|_| !stop.load(Ordering::Acquire) && !connection.is_uncertain())
        .map(|sql| {
            let mut rows = Vec::new();
            let mut failed = None;
            // With auto commit off, back to a savepoint in the open one.
            let tx = match explain.transaction {
                true => match connection.transaction() {
                    Ok(tx) => Some(tx),
                    Err(err) => return (sql, Err(error_text(&err.to_string()))),
                },
                false => None,
            };
            for statement in (explain.wrap)(&sql) {
                match connection.execute(&statement, None) {
                    Ok(results) => match plan_rows(results) {
                        Ok(more) => rows.push(more),
                        Err(message) => failed = Some(message),
                    },
                    Err(err) => {
                        lost |= matches!(&err, wds_jdbc::Error::Java { sql_state: Some(state), .. } if state.starts_with("08"));
                        failed = Some(error_text(&err.to_string()));
                    }
                }
                if failed.is_some() {
                    break;
                }
            }
            // Undoes the run, whatever happened.
            if let Some(Err(err)) = tx.map(Transaction::rollback) {
                let undone = session::rollback_failed(&err);
                failed = Some(match failed {
                    Some(failed) => format!("{failed}\n\n{undone}"),
                    None => undone,
                });
            }
            (sql, failed.map_or(Ok(rows), Err))
        })
        .collect();
    for sql in explain.after {
        let _ = connection.execute(sql, None);
    }
    if lost {
        *conn = None;
    }
    plans
}

/// The rows a statement returned.
fn plan_rows(results: Vec<StatementResult>) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    for result in results {
        match result {
            StatementResult::Rows(table) => rows.extend(table.rows),
            StatementResult::Error(message) => return Err(error_text(&message.message)),
            _ => {}
        }
    }
    Ok(rows)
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

fn text_of(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

/// Runs on the window's session thread; stops at the first error.
/// What a result's rows are changed through.
struct Writable {
    schema: String,
    table: String,
    /// The primary key's columns among the result's.
    key: Vec<usize>,
    writable: Vec<bool>,
    /// Each column's name in the table.
    names: Vec<String>,
}

/// Whether the rows of the result `origin` gave can be changed: when its
/// columns are one table's, with its primary key among them.
fn writable(
    conn: &Connection,
    dialect: Dialect,
    origin: &Origin,
    columns: &[wds_jdbc::Column],
    masked: &[usize],
) -> Result<Writable, String> {
    let unknown = || "the server does not tell where its columns come from".to_owned();
    let sources: Vec<ColumnSource> = match dialect.describe_result(&origin.sql) {
        Some(_) if origin.result > 0 => {
            return Err("only the first result of a batch can be changed".into());
        }
        Some(describe) => {
            let described = conn.query(&describe, &[]).map_err(|_| unknown())?;
            let names: Vec<String> = described.columns.iter().map(|c| c.name.clone()).collect();
            described_sources(&names, &described.rows)
        }
        None if dialect == Dialect::Oracle => {
            return Err("Oracle's driver does not tell which table a column comes from".into());
        }
        None => columns
            .iter()
            .map(|column| {
                let source = &column.source;
                let schema = match dialect {
                    Dialect::MySql | Dialect::MariaDb => source.catalog.trim(),
                    Dialect::Sqlite if source.schema.trim().is_empty() => "main",
                    _ => source.schema.trim(),
                };
                let known = !schema.is_empty() && !source.table.is_empty();
                (known && !source.column.is_empty()).then(|| {
                    (
                        schema.to_owned(),
                        source.table.clone(),
                        source.column.clone(),
                    )
                })
            })
            .collect(),
    };
    if sources.len() != columns.len() {
        return Err(unknown());
    }
    let mut tables: Vec<(&str, &str)> = sources
        .iter()
        .flatten()
        .map(|(schema, table, _)| (schema.as_str(), table.as_str()))
        .collect();
    tables.sort_unstable();
    tables.dedup();
    let (schema, table) = match tables.as_slice() {
        [] => return Err("its columns are not a table's".into()),
        [one] => *one,
        _ => return Err("its columns come from more than one table".into()),
    };
    let described = conn
        .query(dialect.data_columns(), &[schema, table])
        .map_err(|err| error_text(&err.to_string()))?;
    let described = table_columns(&described.rows);
    let key = primary_key(&described);
    if key.is_empty() {
        return Err(format!("{table} has no primary key"));
    }
    let at = |name: &str| {
        sources.iter().position(|source| {
            source
                .as_ref()
                .is_some_and(|(_, _, column)| column.eq_ignore_ascii_case(name))
        })
    };
    let Some(key_cols) = key
        .iter()
        .map(|name| at(name))
        .collect::<Option<Vec<usize>>>()
    else {
        return Err(format!(
            "the primary key's columns ({}) are not all read",
            key.join(", ")
        ));
    };
    if key_cols.iter().any(|col| masked.contains(col)) {
        return Err("the primary key is masked".into());
    }
    let generated = |name: &str| {
        described
            .iter()
            .any(|column| column.generated && column.name.eq_ignore_ascii_case(name))
    };
    let writable = sources
        .iter()
        .zip(columns)
        .enumerate()
        .map(|(ix, (source, column))| {
            source.as_ref().is_some_and(|(_, _, name)| !generated(name))
                && !column.auto_increment
                && !masked.contains(&ix)
        })
        .collect();
    let names = sources
        .iter()
        .zip(columns)
        .map(|(source, column)| match source {
            Some((_, _, name)) => name.clone(),
            None => column.name.clone(),
        })
        .collect();
    Ok(Writable {
        schema: schema.to_owned(),
        table: table.to_owned(),
        key: key_cols,
        writable,
        names,
    })
}

/// What a run gave.
struct Ran {
    outcomes: Vec<Outcome>,
    /// Where a USE left it.
    database: Option<String>,
    /// It ran on a new connection.
    fresh: bool,
    /// Its connection is still open.
    open: bool,
}

/// With `paged`, a batch of one query that only reads gives its first page,
/// the rest left to read as its grid scrolls. `stop` ends it before the
/// next batch.
#[allow(clippy::too_many_arguments)]
fn run_script(
    conn: &mut Option<Connection>,
    reg: &Registration,
    link: &Link,
    stop: &AtomicBool,
    batches: Vec<String>,
    output: Option<ServerOutput>,
    current: Option<&str>,
    paged: Option<sql_edit::Syntax>,
) -> Ran {
    let fresh = match open(conn, reg, link) {
        Ok(fresh) => fresh,
        Err(message) => {
            return Ran {
                outcomes: vec![Outcome::Error { message }],
                database: None,
                fresh: true,
                open: conn.is_some(),
            };
        }
    };
    // The results they are of are gone.
    conn.as_ref().expect("connected above").close_cursors();
    let mut outcomes = Vec::new();
    if let Some(output) = output
        && let Err(err) = conn
            .as_ref()
            .expect("connected above")
            .execute_checked(output.enable, None)
    {
        outcomes.push(Outcome::Error {
            message: error_text(&err.to_string()),
        });
    }
    let count = batches.len();
    for (ix, sql) in batches.into_iter().enumerate() {
        if stop.load(Ordering::Acquire) {
            outcomes.push(Outcome::Message {
                text: format!("Stopped: {} of {count} batch(es) not run.", count - ix),
            });
            break;
        }
        let start = Instant::now();
        let connection = conn.as_ref().expect("connected above");
        let result = match paged.is_some_and(|syntax| sql_edit::single_query(&sql, syntax)) {
            true => connection.execute_paged(&sql, PAGE, None, Values::Summary),
            false => connection
                .execute_as(&sql, None, Values::Summary)
                .map(|results| (results, None)),
        };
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
            Ok((mut results, cursor)) => {
                // The first result set's, as the driver told its columns.
                let mut unread = cursor.and_then(|cursor| {
                    results.iter().find_map(|result| match result {
                        StatementResult::Rows(table) => Some(Unread {
                            cursor,
                            columns: table.columns.clone(),
                        }),
                        _ => None,
                    })
                });
                let masked = crate::data_masking::apply(reg, &sql, &mut results);
                let mut sets = 0;
                outcomes.extend(results.into_iter().map(|result| match result {
                    StatementResult::Rows(table) => {
                        let origin = Origin {
                            sql: sql.clone(),
                            result: sets,
                        };
                        let masked = masked.get(sets).cloned().unwrap_or_default();
                        sets += 1;
                        Outcome::Rows {
                            table,
                            millis,
                            origin,
                            masked,
                            unread: unread.take(),
                        }
                    }
                    StatementResult::UpdateCount(count) => Outcome::Count { count, millis },
                    StatementResult::Message(text) => Outcome::Message { text },
                    StatementResult::Error(message) => Outcome::Error {
                        message: error_text(&message.message),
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
    let database = current
        .and_then(|sql| conn.as_ref()?.query(sql, &[]).ok())
        .and_then(|table| table.rows.into_iter().next()?.into_iter().next()?);
    Ran {
        outcomes,
        database,
        fresh,
        open: conn.is_some(),
    }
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
            || self.transaction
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
        match self.transaction {
            true => {
                "Closing the window will roll back its open transaction and discard changes you've made."
            }
            false => "Closing the window will discard changes you've made.",
        }
    }
}

/// The least room the status keeps, ending in "…", before the output switch
/// drops its labels.
const STATUS_ROOM: f32 = 120.;

/// The output switch shows icons alone where, with its labels, it would
/// leave the status less than [`STATUS_ROOM`], or not fit at all. The row's
/// padding and gap take 1.5 rem.
fn switch_compact(row: f32, switch: f32, has_status: bool, rem: Pixels) -> bool {
    let room = if has_status { STATUS_ROOM } else { 0. };
    row > 0. && switch > 0. && row - f32::from(rem) * 1.5 - switch < room
}

impl Render for QueryWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.render_results(cx).into_any_element();
        let has_status = self.status.is_some();
        let (row, switch) = (self.status_width.get(), self.switch_width.get());
        let compact = switch_compact(row, switch, has_status, window.rem_size());
        let switch = self.render_output_switch(compact, cx).into_any_element();
        // The switch's width with its labels.
        let switch_width = self.switch_width.clone();
        let switch_measure = canvas(
            |_, _, _| (),
            move |bounds, _, _, _| switch_width.set(f32::from(bounds.size.width)),
        )
        .absolute()
        .inset_0();
        // Drawn after the switch: with both widths, the row is drawn again
        // when the switch should gain or drop its labels, and once more after
        // it did, as the switch places its selection by its tabs' last sizes.
        let this = cx.entity().downgrade();
        let (status_width, switch_width) = (self.status_width.clone(), self.switch_width.clone());
        let drawn_compact = self.switch_drawn_compact.clone();
        let row_measure = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                status_width.set(f32::from(bounds.size.width));
                let (row, switch) = (status_width.get(), switch_width.get());
                let changed = drawn_compact.replace(Some(compact)) != Some(compact);
                if changed || switch_compact(row, switch, has_status, window.rem_size()) != compact
                {
                    let this = this.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    });
                }
            },
        )
        .absolute()
        .inset_0();
        let find_open = self.find_bar.read(cx).is_open();
        let theme = cx.theme();
        let editor = v_flex()
            .size_full()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .on_drop(cx.listener(Self::drop_objects))
                    .child(
                        h_flex()
                            .size_full()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .on_action(cx.listener(Self::escape))
                                    .child(Editor::new(&self.editor).bordered(false).size_full())
                                    .when(find_open, |el| {
                                        el.child(
                                            div()
                                                .absolute()
                                                .top_1()
                                                .right(px(16.))
                                                .child(self.find_bar.clone()),
                                        )
                                    }),
                            )
                            .child(self.minimap.clone()),
                    ),
            )
            .child(
                h_flex()
                    .relative()
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .children(self.status.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .relative()
                            .child(switch)
                            .when(!compact, |switch| switch.child(switch_measure)),
                    )
                    .child(row_measure),
            );
        let body = self.render_split(editor.into_any_element(), results, cx);
        let theme = cx.theme();
        code_menu::listen(v_flex().size_full().key_context(QUERY_WINDOW), cx)
            .on_action(cx.listener(|this, _: &ResultsGrid, window, cx| {
                this.show_output(Output::Grid, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResultsText, window, cx| {
                this.show_output(Output::Text, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResultsForm, window, cx| {
                this.show_output(Output::Form, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ResultsToggle, window, cx| this.toggle_output(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save(false, window, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| this.save(true, window, cx)))
            .on_action(
                cx.listener(|this, _: &SaveResults, window, cx| {
                    this.save_results(None, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &Execute, window, cx| {
                    this.execute(Scope::Script, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ExecuteCurrent, window, cx| {
                this.execute(Scope::Current, window, cx)
            }))
            .on_action(cx.listener(Self::stop))
            .on_action(
                cx.listener(|this, _: &ReconnectQuery, window, cx| {
                    this.disconnect(true, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &DisconnectQuery, window, cx| {
                this.disconnect(false, window, cx)
            }))
            .on_action(cx.listener(Self::change_server))
            .on_action(cx.listener(Self::toggle_auto_commit))
            .on_action(cx.listener(Self::toggle_server_output))
            .on_action(cx.listener(|this, _: &CommitTransaction, window, cx| {
                this.end_transaction(true, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RollbackTransaction, window, cx| {
                this.end_transaction(false, None, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToLowerCase, window, cx| {
                    this.change_case(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToUpperCase, window, cx| this.change_case(true, window, cx)),
            )
            .on_action(cx.listener(Self::refresh_auto_schema))
            .on_action(cx.listener(|this, _: &Fold, _, cx| this.fold(FoldCommand::Collapse, cx)))
            .on_action(cx.listener(|this, _: &Unfold, _, cx| this.fold(FoldCommand::Expand, cx)))
            .on_action(
                cx.listener(|this, _: &FoldAll, _, cx| this.fold(FoldCommand::CollapseAll, cx)),
            )
            .on_action(
                cx.listener(|this, _: &UnfoldAll, _, cx| this.fold(FoldCommand::ExpandAll, cx)),
            )
            .on_action(cx.listener(|this, _: &FoldSelection, _, cx| {
                this.fold(FoldCommand::CollapseSelection, cx)
            }))
            .on_action(cx.listener(|this, _: &UnfoldSelection, _, cx| {
                this.fold(FoldCommand::ExpandSelection, cx)
            }))
            .on_action(cx.listener(Self::describe))
            .on_action(
                cx.listener(|this, _: &ExecuteExplain, window, cx| this.explain(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ExecuteExplainAnalyze, window, cx| {
                this.explain(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Search, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.toggle(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &Replace, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.toggle(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindNext, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_again(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindPrevious, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_again(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &FindWordAtCaret, window, cx| {
                this.find_bar
                    .update(cx, |bar, cx| bar.find_word_at_caret(window, cx))
            }))
            .child(self.toolbar("query-edit", first_row(), cx))
            .child(self.toolbar(
                "query-run",
                second_row(RunState {
                    auto_complete: cx.global::<Options>().check(options::AUTO_COMPLETE),
                    auto_commit: self.auto_commit,
                    busy: self.busy(),
                    transaction: self.transaction,
                    connected: self.session.is_some(),
                    parameters: cx.global::<Options>().check(options::ASK_PARAMETERS),
                }),
                cx,
            ))
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_4()
                    .text_sm()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child("Database:")
                            .child(
                                div()
                                    .w(px(200.))
                                    .child(Select::new(&self.databases).small()),
                            )
                            .child(
                                Button::new("refresh-databases")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(AppIcon::RefreshCw))
                                    .tooltip("Refresh the database list")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.load_databases(true, None, window, cx)
                                    })),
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

#[cfg(test)]
mod tests {
    use super::one_by_one;

    #[test]
    fn splits_scripts_of_unknown_servers() {
        assert_eq!(
            one_by_one(
                "create table t (a int);\n-- note\ninsert into t values (1); select * from t"
            ),
            [
                "create table t (a int)",
                "-- note\ninsert into t values (1)",
                "select * from t"
            ]
        );
        assert_eq!(
            one_by_one("begin insert into t values (1); end;"),
            ["begin insert into t values (1); end;"]
        );
        assert!(one_by_one("-- only a comment\n").is_empty());
    }
}
