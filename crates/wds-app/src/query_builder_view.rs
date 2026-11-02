//! Query Builder: tables dropped on a diagram, their columns joined by
//! dragging one onto another, and the clauses filled from the columns. The
//! SQL is written as the query is put together; it runs here or opens in a
//! Query Analyzer.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::scroll::{ScrollableElement, ScrollbarAxis};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::query_builder::{
    ColumnRef, CondOp, Condition, Expr, Func, Join, JoinOp, Output, Query, Sort, Source, Style,
};
use wds_catalog::table::ConstraintKind;
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Folder, Quote, Row};
use wds_jdbc::StatementResult;

use crate::data_compare::Services;
use crate::data_masking::Near;
use crate::grid::tool_button;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::query_builder_dialogs as dialogs;
use crate::result_grid::ResultGrid;
use crate::script_generator::{self, Settings};
use crate::servers::ServerId;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, picked};
use crate::toolbar::separator;
use crate::work_area::{Document, DocumentEvent};

const TITLE: &str = "Query Builder";
const BOX_WIDTH: f32 = 210.;
const HEADER: f32 = 28.;
const ROW: f32 = 22.;
const MARGIN: f32 = 24.;
const GAP: f32 = 56.;
const PER_ROW: usize = 4;
const DEFAULT_ROWS: usize = 1000;
const TABS: [&str; 3] = ["SQL", "Results", "Messages"];

/// A join's line on the diagram, and the middle its badge sits on.
type Line = (Vec<(f32, f32)>, (f32, f32));

/// A table or view dragged from the list.
#[derive(Clone)]
struct DraggedTable {
    schema: String,
    name: String,
    view: bool,
}

/// A column dragged from a table's box.
#[derive(Clone)]
struct DraggedColumn {
    table: String,
    column: String,
    data_type: String,
}

fn chip(text: String, cx: &App) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .text_sm()
        .child(text)
}

impl Render for DraggedTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(self.name.clone(), cx)
    }
}

impl Render for DraggedColumn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        chip(format!("{}.{}", self.table, self.column), cx)
    }
}

/// Text types go in quotes in a condition.
fn texty(data_type: &str) -> bool {
    let t = data_type.to_lowercase();
    [
        "char", "text", "clob", "date", "time", "uuid", "json", "xml", "enum", "string",
    ]
    .iter()
    .any(|part| t.contains(part))
}

/// A foreign key: its columns, and the columns of the table it names.
#[derive(Clone)]
struct Key {
    columns: Vec<String>,
    schema: String,
    table: String,
    to: Vec<String>,
}

#[derive(Clone)]
struct Object {
    schema: String,
    name: String,
    view: bool,
}

struct Moving {
    alias: String,
    from: Point<Pixels>,
    at: (f32, f32),
}

#[derive(Clone, Copy, PartialEq)]
enum Deck {
    Select,
    Where,
    GroupBy,
    Having,
    OrderBy,
}

/// Opens a Query Builder on `server`, at the database and schema of `near`;
/// with `table` in it, once read.
pub fn open(
    services: Services,
    server: ServerId,
    near: Near,
    table: Option<(String, String, bool)>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(dialect) = services.dialect(&server, cx) else {
        return Message::warning(TITLE, "WDS cannot browse this server's objects yet.")
            .show(window, cx);
    };
    let workspace = services.workspace.clone();
    let view =
        cx.new(|cx| QueryBuilderView::new(services, server, dialect, near, table, window, cx));
    window.defer(cx, move |window, cx| {
        let _ = workspace.update(cx, |workspace, cx| {
            workspace.open_document(view, window, cx)
        });
    });
}

pub struct QueryBuilderView {
    services: Services,
    server: ServerId,
    dialect: Dialect,
    database: Choice,
    schema: Choice,
    filter: Entity<InputState>,
    objects: Vec<Object>,
    listing: bool,
    query: Query,
    places: HashMap<String, (f32, f32)>,
    keys: HashMap<String, Vec<Key>>,
    moving: Option<Moving>,
    /// The diagram's top left in the window, as last drawn.
    origin: Rc<Cell<Point<Pixels>>>,
    scroll: ScrollHandle,
    quote: bool,
    qualify: bool,
    auto_join: bool,
    filter_logic: Entity<InputState>,
    having_logic: Entity<InputState>,
    sql: Entity<EditorState>,
    /// The SQL written last; the editor takes it when drawn.
    sql_text: String,
    error: Option<String>,
    tab: usize,
    result: Option<Entity<TableState<ResultGrid>>>,
    messages: Vec<(String, bool)>,
    running: bool,
    max_rows: Entity<InputState>,
    /// The schema the list shows, near which it opened.
    near_schema: Option<String>,
    /// Added once its schema's objects are listed.
    first_table: Option<(String, String, bool)>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl QueryBuilderView {
    fn new(
        services: Services,
        server: ServerId,
        dialect: Dialect,
        near: Near,
        table: Option<(String, String, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (database, near_schema) = near;
        let database = choice(&[database.clone().into()], &database, window, cx);
        let schema = choice(&[], "", window, cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let mut logic = |cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder("1 AND 2"))
        };
        let (filter_logic, having_logic) = (logic(cx), logic(cx));
        let sql = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(dialect), cx);
            editor
        });
        let quote = cx.global::<Options>().quote(dialect) == Quote::Always;
        let max_rows = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("All")
                .default_value(DEFAULT_ROWS.to_string())
        });
        let subscriptions = vec![
            cx.subscribe_in(
                &database,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.query = Query::default();
                    this.places.clear();
                    this.keys.clear();
                    this.load_schemas(window, cx);
                    this.refresh(cx);
                },
            ),
            cx.subscribe_in(
                &schema,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.load_objects(window, cx)
                },
            ),
            cx.subscribe(&filter, |_, _, event, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe(&filter_logic, |this, _, event, cx| {
                if let InputEvent::Change = event {
                    this.refresh(cx);
                }
            }),
            cx.subscribe(&having_logic, |this, _, event, cx| {
                if let InputEvent::Change = event {
                    this.refresh(cx);
                }
            }),
        ];
        let this = Self {
            services,
            server,
            dialect,
            database,
            schema,
            filter,
            objects: Vec::new(),
            listing: false,
            query: Query::default(),
            places: HashMap::new(),
            keys: HashMap::new(),
            moving: None,
            origin: Rc::new(Cell::new(Point::default())),
            scroll: ScrollHandle::new(),
            quote,
            qualify: true,
            auto_join: true,
            filter_logic,
            having_logic,
            sql,
            sql_text: String::new(),
            error: None,
            tab: 0,
            result: None,
            messages: Vec::new(),
            running: false,
            max_rows,
            near_schema: near_schema
                .or_else(|| table.as_ref().map(|(schema, _, _)| schema.clone())),
            first_table: table,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        cx.defer_in(window, |this, window, cx| this.log_in(window, cx));
        this
    }

    fn has_schemas(&self) -> bool {
        self.dialect.layout() != Layout::DatabaseIsSchema
    }

    /// The schema the list is of: the database itself where it is one.
    fn listed_schema(&self, cx: &App) -> String {
        match self.has_schemas() {
            true => picked(&self.schema, cx),
            false => picked(&self.database, cx),
        }
    }

    fn log_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let server = self.server.clone();
        let _ = self.services.servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.load_databases(window, cx));
            })
        });
    }

    fn load_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(done) = self
            .services
            .servers
            .update(cx, |servers, _| servers.databases(&self.server))
        else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(databases) => {
                    let current = picked(&this.database, cx);
                    let items: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
                    let ix = items
                        .iter()
                        .position(|db| db.as_ref() == current)
                        .unwrap_or_default();
                    this.database.update(cx, |select, cx| {
                        select.set_items(items, window, cx);
                        select.set_selected_index(
                            Some(gpui_kit::component::IndexPath::new(ix)),
                            window,
                            cx,
                        );
                    });
                    this.load_schemas(window, cx);
                }
                Err(err) => this.say(err, true, cx),
            });
        })
        .detach();
    }

    fn load_schemas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_schemas() {
            return self.load_objects(window, cx);
        }
        let database = picked(&self.database, cx);
        let sql = self.dialect.catalog().schemas();
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_all(&self.server, &database, vec![(sql, Vec::new())])
        }) else {
            return;
        };
        let dialect = self.dialect;
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(rows) => {
                    let system = dialect.catalog().system_schemas();
                    let items: Vec<SharedString> = rows[0]
                        .iter()
                        .filter_map(|row| row.first().cloned().flatten())
                        .filter(|schema| !system.contains(&schema.as_str()))
                        .map(Into::into)
                        .collect();
                    let wanted = [
                        this.near_schema.as_deref(),
                        Some(dialect.completion().default_schema),
                    ]
                    .into_iter()
                    .flatten()
                    .find_map(|name| items.iter().position(|s| s.eq_ignore_ascii_case(name)))
                    .unwrap_or_default();
                    this.schema.update(cx, |select, cx| {
                        select.set_items(items, window, cx);
                        select.set_selected_index(
                            Some(gpui_kit::component::IndexPath::new(wanted)),
                            window,
                            cx,
                        );
                    });
                    this.load_objects(window, cx);
                }
                Err(err) => this.say(err, true, cx),
            });
        })
        .detach();
    }

    fn load_objects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = picked(&self.database, cx);
        let schema = self.listed_schema(cx);
        if schema.is_empty() {
            return;
        }
        self.listing = true;
        cx.notify();
        let listed = {
            let settings = Settings::new(
                self.server.clone(),
                database,
                Some(schema),
                Some(self.dialect),
                cx,
            );
            script_generator::list(
                &self.services,
                &settings,
                self.dialect,
                vec![Folder::Tables, Folder::Views],
                |_, _, _| {},
                cx,
            )
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = listed.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.listing = false;
                match result {
                    Ok(objects) => {
                        this.objects = objects
                            .into_iter()
                            .map(|o| Object {
                                schema: o.schema,
                                name: o.name,
                                view: o.folder == Some(Folder::Views),
                            })
                            .collect();
                        if let Some((schema, name, view)) = this.first_table.take() {
                            this.add_table(schema, name, view, None, window, cx);
                        }
                    }
                    Err(err) => this.say(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn say(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.messages.push((text.into(), error));
        if error {
            self.tab = 2;
        }
        cx.notify();
    }

    /// Where the next box goes: in rows, left to right.
    fn next_place(&self) -> (f32, f32) {
        let n = self.query.tables.len();
        let column = (n % PER_ROW) as f32;
        let row = (n / PER_ROW) as f32;
        (MARGIN + column * (BOX_WIDTH + GAP), MARGIN + row * 340.)
    }

    /// Reads the table's columns, and a table's foreign keys, then adds it.
    fn add_table(
        &mut self,
        schema: String,
        name: String,
        view: bool,
        at: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialect = self.dialect;
        let database = picked(&self.database, cx);
        let (db, reads) = match view {
            true => crate::er_view::columns_read(dialect, &database, &schema, &name),
            false => (
                database.clone(),
                dialect.forms().table_reads(&schema, &name),
            ),
        };
        let Ok(done) = self
            .services
            .servers
            .update(cx, |servers, _| servers.query_all(&self.server, &db, reads))
        else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let rows: Vec<Vec<Row>> = match result {
                    Ok(rows) => rows,
                    Err(err) => return this.say(err, true, cx),
                };
                let (columns, keys) = match view {
                    true => (
                        crate::er_view::columns_of(dialect, &database, &schema, &name, &rows),
                        Vec::new(),
                    ),
                    false => {
                        let def = dialect.forms().table_def(&schema, &name, &rows);
                        let columns = def
                            .columns
                            .iter()
                            .map(|c| (c.name.clone(), dialect.forms().type_label(c)))
                            .collect();
                        let keys = def
                            .constraints
                            .iter()
                            .filter(|c| c.kind == ConstraintKind::ForeignKey)
                            .map(|c| Key {
                                columns: c.columns.clone(),
                                schema: c.ref_schema.clone(),
                                table: c.ref_table.clone(),
                                to: c.ref_columns.clone(),
                            })
                            .collect();
                        (columns, keys)
                    }
                };
                let alias = this.query.alias_for(&name);
                let place = at.unwrap_or_else(|| this.next_place());
                this.places.insert(alias.clone(), place);
                this.keys.insert(alias.clone(), keys);
                this.query.tables.push(Source {
                    schema,
                    name,
                    alias: alias.clone(),
                    view,
                    columns,
                });
                if this.auto_join {
                    this.join_keys(&alias);
                }
                this.refresh(cx);
            });
        })
        .detach();
    }

    /// Joins the new table to those in the query by their foreign keys.
    fn join_keys(&mut self, alias: &str) {
        let Some(new) = self.query.source(alias).cloned() else {
            return;
        };
        let names = |source: &Source, key: &Key| {
            source.name == key.table && (key.schema.is_empty() || source.schema == key.schema)
        };
        let mut joins = Vec::new();
        for key in self.keys.get(alias).into_iter().flatten() {
            if let Some(other) = self
                .query
                .tables
                .iter()
                .find(|t| t.alias != alias && names(t, key))
            {
                for (column, to) in key.columns.iter().zip(&key.to) {
                    joins.push(Join {
                        left: ColumnRef {
                            table: alias.to_owned(),
                            column: column.clone(),
                        },
                        right: ColumnRef {
                            table: other.alias.clone(),
                            column: to.clone(),
                        },
                        op: JoinOp::Eq,
                        all_left: false,
                        all_right: false,
                    });
                }
            }
        }
        for other in self.query.tables.iter().filter(|t| t.alias != alias) {
            for key in self.keys.get(&other.alias).into_iter().flatten() {
                if names(&new, key) {
                    for (column, to) in key.columns.iter().zip(&key.to) {
                        joins.push(Join {
                            left: ColumnRef {
                                table: other.alias.clone(),
                                column: column.clone(),
                            },
                            right: ColumnRef {
                                table: alias.to_owned(),
                                column: to.clone(),
                            },
                            op: JoinOp::Eq,
                            all_left: false,
                            all_right: false,
                        });
                    }
                }
            }
        }
        self.query.joins.extend(joins);
    }

    fn remove_table(&mut self, alias: &str, cx: &mut Context<Self>) {
        self.query.remove_table(alias);
        self.places.remove(alias);
        self.keys.remove(alias);
        self.refresh(cx);
    }

    fn style(&self) -> Style {
        Style {
            quote: match self.quote {
                true => Quote::Always,
                false => Quote::Needed,
            },
            qualify: self.qualify,
        }
    }

    /// Writes the SQL anew.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.query.filter_logic = self.filter_logic.read(cx).value().trim().to_owned();
        self.query.having_logic = self.having_logic.read(cx).value().trim().to_owned();
        match self.query.sql(self.dialect, self.style()) {
            Ok(sql) => {
                self.error = None;
                self.sql_text = sql;
            }
            Err(err) => self.error = Some(err),
        }
        cx.notify();
    }

    fn sql_text(&self, _: &App) -> String {
        self.sql_text.clone()
    }

    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.sql_text(cx);
        if sql.trim().is_empty() || self.running {
            return;
        }
        if let Some(err) = &self.error {
            return Message::warning(TITLE, err.clone()).show(window, cx);
        }
        let rows = self.max_rows.read(cx).value().trim().parse::<usize>().ok();
        let database = picked(&self.database, cx);
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_table(&self.server, &database, sql.clone(), rows)
        }) else {
            return;
        };
        let reg = self
            .services
            .registry
            .read(cx)
            .get(&self.server)
            .cloned()
            .map(|reg| reg.in_database(&database));
        self.running = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = false;
                match result {
                    Ok(table) => {
                        let count = table.rows.len();
                        let more = table.truncated;
                        let mut results = [StatementResult::Rows(table)];
                        if let Some(reg) = &reg {
                            wds_service::masking::apply(reg, &sql, &mut results);
                        }
                        let [StatementResult::Rows(table)] = results else {
                            return;
                        };
                        this.result = Some(cx.new(|cx| {
                            TableState::new(ResultGrid::new(table), window, cx)
                                .cell_selectable(true)
                        }));
                        let more = if more { " (more available)" } else { "" };
                        this.messages
                            .push((format!("{count} record(s){more}"), false));
                        this.tab = 1;
                    }
                    Err(err) => this.say(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_in_query_analyzer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self.sql_text(cx);
        let database = picked(&self.database, cx);
        let schema = self.has_schemas().then(|| picked(&self.schema, cx));
        let server = self.server.clone();
        let _ = self.services.workspace.update(cx, |workspace, cx| {
            workspace.open_query(&server, database, schema, &sql, window, cx)
        });
    }

    fn copy_sql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.sql_text(cx)));
        window.push_notification(Notification::info("The SQL is on the clipboard."), cx);
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.query = Query::default();
        self.places.clear();
        self.keys.clear();
        self.refresh(cx);
    }

    /// A column dropped on a deck.
    fn dropped(
        &mut self,
        deck: Deck,
        column: &DraggedColumn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let expr = Expr::Column(ColumnRef {
            table: column.table.clone(),
            column: column.column.clone(),
        });
        match deck {
            Deck::Select => self.query.columns.push(Output {
                expr,
                func: None,
                alias: String::new(),
            }),
            Deck::GroupBy => self.query.group_by.push(expr),
            Deck::OrderBy => self.query.order_by.push(Sort { expr, desc: false }),
            Deck::Where | Deck::Having => {
                let condition = Condition {
                    expr,
                    func: (deck == Deck::Having).then_some(Func::Count),
                    op: CondOp::Eq,
                    value: String::new(),
                    quote: texty(&column.data_type),
                };
                return self.edit_condition(deck, None, condition, window, cx);
            }
        }
        self.refresh(cx);
    }

    /// Opens a condition's editor; `ix` is the one it replaces.
    fn edit_condition(
        &mut self,
        deck: Deck,
        ix: Option<usize>,
        condition: Condition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        dialogs::condition(
            condition,
            deck == Deck::Having,
            window,
            cx,
            move |edited, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let (list, logic) = match deck {
                        Deck::Having => (&mut this.query.having, &this.having_logic),
                        _ => (&mut this.query.filters, &this.filter_logic),
                    };
                    match ix {
                        Some(ix) if ix < list.len() => list[ix] = edited,
                        _ => {
                            list.push(edited);
                            // A logic of the user's own takes the new one with AND.
                            let n = list.len();
                            let had = logic.read(cx).value().trim().to_owned();
                            if !had.is_empty() {
                                let text = format!("{had} AND {n}");
                                let logic = logic.clone();
                                logic.update(cx, |input, cx| input.set_value(text, window, cx));
                            }
                        }
                    }
                    this.refresh(cx);
                });
            },
        );
    }

    fn remove_condition(
        &mut self,
        deck: Deck,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (list, logic) = match deck {
            Deck::Having => (&mut self.query.having, self.having_logic.clone()),
            _ => (&mut self.query.filters, self.filter_logic.clone()),
        };
        if ix < list.len() {
            list.remove(ix);
        }
        // The numbers moved: the logic starts over.
        logic.update(cx, |input, cx| input.set_value("", window, cx));
        self.refresh(cx);
    }

    fn sql_expression(&mut self, deck: Deck, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        if matches!(deck, Deck::Where | Deck::Having) {
            let condition = Condition {
                expr: Expr::Sql(String::new()),
                func: None,
                op: CondOp::Eq,
                value: String::new(),
                quote: false,
            };
            return self.edit_condition(deck, None, condition, window, cx);
        }
        crate::name_dialog::open(
            "SQL Expression",
            "Expression:",
            "",
            window,
            cx,
            move |text, _, cx| {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return Err("Write the expression.".into());
                }
                let _ = this.update(cx, |this, cx| {
                    let expr = Expr::Sql(text);
                    match deck {
                        Deck::GroupBy => this.query.group_by.push(expr),
                        Deck::OrderBy => this.query.order_by.push(Sort { expr, desc: false }),
                        _ => this.query.columns.push(Output {
                            expr,
                            func: None,
                            alias: String::new(),
                        }),
                    }
                    this.refresh(cx);
                });
                Ok(())
            },
        );
    }

    fn clear_deck(&mut self, deck: Deck, window: &mut Window, cx: &mut Context<Self>) {
        match deck {
            Deck::Select => self.query.columns.clear(),
            Deck::Where => {
                self.query.filters.clear();
                self.filter_logic
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Deck::GroupBy => self.query.group_by.clear(),
            Deck::Having => {
                self.query.having.clear();
                self.having_logic
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Deck::OrderBy => self.query.order_by.clear(),
        }
        self.refresh(cx);
    }

    fn join(&mut self, from: &DraggedColumn, table: &str, column: &str, cx: &mut Context<Self>) {
        if from.table == table {
            return;
        }
        self.query.joins.push(Join {
            left: ColumnRef {
                table: from.table.clone(),
                column: from.column.clone(),
            },
            right: ColumnRef {
                table: table.to_owned(),
                column: column.to_owned(),
            },
            op: JoinOp::Eq,
            all_left: false,
            all_right: false,
        });
        self.refresh(cx);
    }

    fn edit_join(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(join) = self.query.joins.get(ix).cloned() else {
            return;
        };
        let this = cx.entity().downgrade();
        dialogs::join(join, window, cx, move |edited, _, cx| {
            let _ = this.update(cx, |this, cx| {
                match edited {
                    Some(join) if ix < this.query.joins.len() => this.query.joins[ix] = join,
                    None if ix < this.query.joins.len() => {
                        this.query.joins.remove(ix);
                    }
                    _ => {}
                }
                this.refresh(cx);
            });
        });
    }

    /// Moves a box with the pointer.
    fn move_to(&mut self, position: Point<Pixels>, held: bool, cx: &mut Context<Self>) {
        let Some(moving) = &self.moving else {
            return;
        };
        if !held {
            self.moving = None;
            return cx.notify();
        }
        let dx = f32::from(position.x - moving.from.x);
        let dy = f32::from(position.y - moving.from.y);
        let place = ((moving.at.0 + dx).max(0.), (moving.at.1 + dy).max(0.));
        self.places.insert(moving.alias.clone(), place);
        cx.notify();
    }

    fn box_height(source: &Source) -> f32 {
        HEADER + ROW * (source.columns.len() + 1) as f32 + 4.
    }

    /// The middle of a column's row, on the box's left or right edge.
    fn column_point(&self, column: &ColumnRef, right: bool) -> Option<(f32, f32)> {
        let source = self.query.source(&column.table)?;
        let (x, y) = *self.places.get(&column.table)?;
        let ix = source
            .columns
            .iter()
            .position(|(name, _)| *name == column.column)?;
        let y = y + HEADER + ROW * (ix + 1) as f32 + ROW / 2.;
        Some((if right { x + BOX_WIDTH } else { x }, y))
    }

    fn render_objects(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter.read(cx).value().to_lowercase();
        let theme = cx.theme();
        let rows = self
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| filter.is_empty() || o.name.to_lowercase().contains(&filter))
            .map(|(ix, object)| {
                let dragged = DraggedTable {
                    schema: object.schema.clone(),
                    name: object.name.clone(),
                    view: object.view,
                };
                let added = dragged.clone();
                h_flex()
                    .id(("qb-object", ix))
                    .px_2()
                    .h(px(26.))
                    .gap_2()
                    .text_sm()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .hover(|row| row.bg(theme.list_hover))
                    .child(
                        Icon::new(if object.view {
                            AppIcon::Eye
                        } else {
                            AppIcon::Table
                        })
                        .small()
                        .text_color(theme.muted_foreground),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(object.name.clone()),
                    )
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if event.click_count() == 2 {
                            let t = added.clone();
                            this.add_table(t.schema, t.name, t.view, None, window, cx);
                        }
                    }))
            })
            .collect::<Vec<_>>();
        v_flex()
            .w(px(240.))
            .flex_none()
            .h_full()
            .gap_2()
            .p_2()
            .border_r_1()
            .border_color(theme.border)
            .child(div().flex_none().child(Select::new(&self.database).small()))
            .when(self.has_schemas(), |el| {
                el.child(div().flex_none().child(Select::new(&self.schema).small()))
            })
            .child(
                div()
                    .flex_none()
                    .child(Input::new(&self.filter).small().cleanable(true)),
            )
            .child(
                div()
                    .id("qb-objects")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(self.listing, |el| {
                        el.child(
                            div()
                                .p_2()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("Reading…"),
                        )
                    })
                    .children(rows),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Drag a table onto the diagram, or double-click it."),
            )
    }

    /// A deck's title with its menu: an expression, DISTINCT, clearing it.
    fn render_deck_header(
        &self,
        deck: Deck,
        title: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let distinct = self.query.distinct;
        h_flex()
            .gap_1()
            .px_2()
            .py_1()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_1().child(title))
            .child(
                Button::new(("qb-deck-menu", deck as usize))
                    .ghost()
                    .xsmall()
                    .icon(AppIcon::ChevronDown)
                    .dropdown_menu(move |menu: PopupMenu, _, _| {
                        let item = |label: &'static str,
                                    run: fn(
                            &mut QueryBuilderView,
                            Deck,
                            &mut Window,
                            &mut Context<QueryBuilderView>,
                        )| {
                            let this = this.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| run(this, deck, window, cx));
                            })
                        };
                        let mut menu = menu
                            .item(item("SQL Expression…", |this, deck, window, cx| {
                                this.sql_expression(deck, window, cx)
                            }));
                        if deck == Deck::Select {
                            let this = this.clone();
                            menu = menu.item(
                                PopupMenuItem::new("DISTINCT").checked(distinct).on_click(
                                    move |_, _, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            this.query.distinct = !this.query.distinct;
                                            this.refresh(cx);
                                        });
                                    },
                                ),
                            );
                        }
                        menu.separator()
                            .item(item("Clear", |this, deck, window, cx| {
                                this.clear_deck(deck, window, cx)
                            }))
                    }),
            )
    }

    fn deck_frame(&self, deck: Deck, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        div()
            .id(("qb-deck", deck as usize))
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .bg(theme.background)
            .drag_over::<DraggedColumn>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedColumn, window, cx| {
                    this.dropped(deck, dragged, window, cx)
                }),
            )
    }

    /// A chip with its own menu.
    fn chip_button(id: (&'static str, usize), label: String) -> Button {
        Button::new(id).outline().small().label(label)
    }

    fn render_select_deck(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let chips = self.query.columns.iter().enumerate().map(|(ix, output)| {
            let this = this.clone();
            let func = output.func;
            let alias = output.alias.clone();
            Self::chip_button(("qb-select", ix), output.label()).dropdown_menu(
                move |menu, window, cx| {
                    let this2 = this.clone();
                    let alias = alias.clone();
                    let alias_item = PopupMenuItem::new("Alias…").on_click(move |_, window, cx| {
                        let this = this2.clone();
                        crate::name_dialog::open(
                            "Alias",
                            "Alias:",
                            &alias,
                            window,
                            cx,
                            move |text, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    if let Some(output) = this.query.columns.get_mut(ix) {
                                        output.alias = text.trim().to_owned();
                                    }
                                    this.refresh(cx);
                                });
                                Ok(())
                            },
                        );
                    });
                    let functions = this.clone();
                    let removing = this.clone();
                    menu.item(alias_item)
                        .submenu("Function", window, cx, move |menu, _, _| {
                            let mut menu = menu;
                            for f in std::iter::once(None).chain(Func::ALL.into_iter().map(Some)) {
                                let this = functions.clone();
                                let label = f.map_or("None", Func::name);
                                menu = menu.item(
                                    PopupMenuItem::new(label).checked(func == f).on_click(
                                        move |_, _, cx| {
                                            let _ = this.update(cx, |this, cx| {
                                                if let Some(output) = this.query.columns.get_mut(ix)
                                                {
                                                    output.func = f;
                                                }
                                                this.refresh(cx);
                                            });
                                        },
                                    ),
                                );
                            }
                            menu
                        })
                        .separator()
                        .item(PopupMenuItem::new("Remove").on_click(move |_, _, cx| {
                            let _ = removing.update(cx, |this, cx| {
                                if ix < this.query.columns.len() {
                                    this.query.columns.remove(ix);
                                }
                                this.refresh(cx);
                            });
                        }))
                },
            )
        });
        let empty = self.query.columns.is_empty();
        let muted = cx.theme().muted_foreground;
        self.deck_frame(Deck::Select, cx).child(
            h_flex()
                .items_start()
                .child(div().w(px(110.)).flex_none().child(self.render_deck_header(
                    Deck::Select,
                    "Select",
                    cx,
                )))
                .child(
                    h_flex()
                        .flex_1()
                        .flex_wrap()
                        .gap_1()
                        .p_1()
                        .min_h(px(32.))
                        .when(empty, |el| {
                            el.child(
                                div()
                                    .px_1()
                                    .py_1()
                                    .text_sm()
                                    .text_color(muted)
                                    .child("Every column; double-click columns or drop them here."),
                            )
                        })
                        .children(chips),
                ),
        )
    }

    fn render_conditions(&self, deck: Deck, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let (list, logic, title) = match deck {
            Deck::Having => (&self.query.having, &self.having_logic, "Having"),
            _ => (&self.query.filters, &self.filter_logic, "Where"),
        };
        let chips = list.iter().enumerate().map(|(ix, condition)| {
            let this = this.clone();
            let condition = condition.clone();
            Self::chip_button(
                (
                    if deck == Deck::Having {
                        "qb-having"
                    } else {
                        "qb-where"
                    },
                    ix,
                ),
                format!("{}. {}", ix + 1, condition.label()),
            )
            .w_full()
            .dropdown_menu(move |menu, _, _| {
                let editing = this.clone();
                let removing = this.clone();
                let condition = condition.clone();
                menu.item(PopupMenuItem::new("Edit…").on_click(move |_, window, cx| {
                    let condition = condition.clone();
                    let _ = editing.update(cx, |this, cx| {
                        this.edit_condition(deck, Some(ix), condition, window, cx)
                    });
                }))
                .item(PopupMenuItem::new("Remove").on_click(move |_, window, cx| {
                    let _ =
                        removing.update(cx, |this, cx| this.remove_condition(deck, ix, window, cx));
                }))
            })
        });
        let several = list.len() > 1;
        let muted = cx.theme().muted_foreground;
        self.deck_frame(deck, cx)
            .child(self.render_deck_header(deck, title, cx))
            .child(
                v_flex()
                    .gap_1()
                    .px_1()
                    .pb_1()
                    .min_h(px(28.))
                    .children(chips)
                    .when(several, |el| {
                        el.child(div().pt_1().text_xs().text_color(muted).child("Logic"))
                            .child(Input::new(logic).xsmall())
                    }),
            )
    }

    fn render_list_deck(&self, deck: Deck, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let title = match deck {
            Deck::GroupBy => "Group By",
            _ => "Order By",
        };
        let chips: Vec<AnyElement> = match deck {
            Deck::GroupBy => self
                .query
                .group_by
                .iter()
                .enumerate()
                .map(|(ix, expr)| {
                    let this = this.clone();
                    Self::chip_button(("qb-group", ix), expr.label())
                        .w_full()
                        .dropdown_menu(move |menu, _, _| {
                            let this = this.clone();
                            menu.item(PopupMenuItem::new("Remove").on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    if ix < this.query.group_by.len() {
                                        this.query.group_by.remove(ix);
                                    }
                                    this.refresh(cx);
                                });
                            }))
                        })
                        .into_any_element()
                })
                .collect(),
            _ => self
                .query
                .order_by
                .iter()
                .enumerate()
                .map(|(ix, sort)| {
                    let this = this.clone();
                    let desc = sort.desc;
                    let label = format!(
                        "{} {}",
                        sort.expr.label(),
                        if desc { "DESC" } else { "ASC" }
                    );
                    Self::chip_button(("qb-order", ix), label)
                        .w_full()
                        .dropdown_menu(move |menu, _, _| {
                            let set = |desc: bool| {
                                let this = this.clone();
                                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                    let _ = this.update(cx, |this, cx| {
                                        if let Some(sort) = this.query.order_by.get_mut(ix) {
                                            sort.desc = desc;
                                        }
                                        this.refresh(cx);
                                    });
                                }
                            };
                            let removing = this.clone();
                            menu.item(
                                PopupMenuItem::new("Ascending")
                                    .checked(!desc)
                                    .on_click(set(false)),
                            )
                            .item(
                                PopupMenuItem::new("Descending")
                                    .checked(desc)
                                    .on_click(set(true)),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new("Remove").on_click(move |_, _, cx| {
                                    let _ = removing.update(cx, |this, cx| {
                                        if ix < this.query.order_by.len() {
                                            this.query.order_by.remove(ix);
                                        }
                                        this.refresh(cx);
                                    });
                                }),
                            )
                        })
                        .into_any_element()
                })
                .collect(),
        };
        self.deck_frame(deck, cx)
            .child(self.render_deck_header(deck, title, cx))
            .child(
                v_flex()
                    .gap_1()
                    .px_1()
                    .pb_1()
                    .min_h(px(28.))
                    .children(chips),
            )
    }

    fn render_diagram(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, background, head, muted, primary) = (
            theme.border,
            theme.background,
            theme.secondary,
            theme.muted_foreground,
            theme.primary,
        );
        let mut width: f32 = 600.;
        let mut height: f32 = 400.;
        for source in &self.query.tables {
            if let Some((x, y)) = self.places.get(&source.alias) {
                width = width.max(x + BOX_WIDTH + MARGIN);
                height = height.max(y + Self::box_height(source) + MARGIN);
            }
        }
        // Each join's line, from the side facing the other box.
        let lines: Vec<Line> = self
            .query
            .joins
            .iter()
            .filter_map(|join| {
                let (lx, _) = *self.places.get(&join.left.table)?;
                let (rx, _) = *self.places.get(&join.right.table)?;
                let left_first = lx <= rx;
                let a = self.column_point(&join.left, left_first)?;
                let b = self.column_point(&join.right, !left_first)?;
                let stub = if left_first { 14. } else { -14. };
                let points = vec![a, (a.0 + stub, a.1), (b.0 - stub, b.1), b];
                let middle = ((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
                Some((points, middle))
            })
            .collect();
        let badges = lines
            .iter()
            .enumerate()
            .map(|(ix, (_, (x, y)))| {
                let op = self.query.joins[ix].op.sql();
                let outer = self.query.joins[ix].all_left || self.query.joins[ix].all_right;
                div()
                    .id(("qb-join", ix))
                    .absolute()
                    .left(px(x - 12.))
                    .top(px(y - 10.))
                    .w(px(24.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(primary)
                    .bg(if outer { primary } else { background })
                    .text_color(if outer { background } else { primary })
                    .text_xs()
                    .cursor_pointer()
                    .child(op)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit_join(ix, window, cx)),
                    )
            })
            .collect::<Vec<_>>();
        let paths: Vec<Vec<(f32, f32)>> = lines.into_iter().map(|(points, _)| points).collect();
        let this = cx.entity().downgrade();
        let origin = self.origin.clone();
        let drawing = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                origin.set(bounds.origin);
                let to =
                    |(x, y): (f32, f32)| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                for points in &paths {
                    let mut path = PathBuilder::stroke(px(1.5));
                    let points: Vec<Point<Pixels>> = points.iter().copied().map(to).collect();
                    path.add_polygon(&points, false);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, primary);
                    }
                }
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let held = event.pressed_button == Some(MouseButton::Left);
                        let _ =
                            moving.update(cx, |this, cx| this.move_to(event.position, held, cx));
                    }
                });
                let released = this.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        let _ = released.update(cx, |this, cx| {
                            if this.moving.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let boxes = self
            .query
            .tables
            .iter()
            .enumerate()
            .filter_map(|(ix, source)| {
                let (x, y) = *self.places.get(&source.alias)?;
                let alias = source.alias.clone();
                let title = match source.alias == source.name {
                    true => source.name.clone(),
                    false => format!("{} ({})", source.name, source.alias),
                };
                let all = {
                    let alias = alias.clone();
                    h_flex()
                        .id(("qb-all", ix))
                        .h(px(ROW))
                        .px_2()
                        .text_color(muted)
                        .hover(|row| row.bg(cx.theme().list_hover))
                        .child("* (All Columns)")
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if event.click_count() == 2 {
                                this.query.columns.push(Output {
                                    expr: Expr::All(alias.clone()),
                                    func: None,
                                    alias: String::new(),
                                });
                                this.refresh(cx);
                            }
                        }))
                };
                let rows = source
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(cix, (column, data_type))| {
                        let dragged = DraggedColumn {
                            table: alias.clone(),
                            column: column.clone(),
                            data_type: data_type.clone(),
                        };
                        let (table, name) = (alias.clone(), column.clone());
                        let (join_table, join_column) = (alias.clone(), column.clone());
                        h_flex()
                            .id(("qb-column", ix * 10_000 + cix))
                            .h(px(ROW))
                            .px_2()
                            .gap_2()
                            .hover(|row| row.bg(cx.theme().list_hover))
                            .drag_over::<DraggedColumn>(|style, _, _, cx| {
                                style.bg(cx.theme().drop_target)
                            })
                            .on_drop(cx.listener(move |this, from: &DraggedColumn, _, cx| {
                                this.join(from, &join_table, &join_column, cx)
                            }))
                            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                if event.click_count() == 2 {
                                    this.query.columns.push(Output {
                                        expr: Expr::Column(ColumnRef {
                                            table: table.clone(),
                                            column: name.clone(),
                                        }),
                                        func: None,
                                        alias: String::new(),
                                    });
                                    this.refresh(cx);
                                }
                            }))
                            .child(div().flex_1().min_w_0().truncate().child(column.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(90.))
                                    .truncate()
                                    .text_color(muted)
                                    .child(data_type.clone()),
                            )
                    });
                let closing = alias.clone();
                let moving = alias.clone();
                Some(
                    v_flex()
                        .id(("qb-box", ix))
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(BOX_WIDTH))
                        .bg(background)
                        .border_1()
                        .border_color(border)
                        .rounded(px(4.))
                        .shadow_sm()
                        .text_sm()
                        .overflow_hidden()
                        .child(
                            h_flex()
                                .id(("qb-box-head", ix))
                                .h(px(HEADER))
                                .px_2()
                                .gap_2()
                                .bg(head)
                                .border_b_1()
                                .border_color(border)
                                .cursor_move()
                                .child(
                                    Icon::new(if source.view {
                                        AppIcon::Eye
                                    } else {
                                        AppIcon::Table
                                    })
                                    .small()
                                    .text_color(muted),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    Button::new(("qb-box-close", ix))
                                        .ghost()
                                        .xsmall()
                                        .icon(AppIcon::X)
                                        .tooltip("Remove")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.remove_table(&closing, cx)
                                        })),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, _| {
                                        let at =
                                            this.places.get(&moving).copied().unwrap_or_default();
                                        this.moving = Some(Moving {
                                            alias: moving.clone(),
                                            from: event.position,
                                            at,
                                        });
                                    }),
                                ),
                        )
                        .child(all)
                        .children(rows),
                )
            })
            .collect::<Vec<_>>();
        let empty = self.query.tables.is_empty();
        div()
            .id("qb-diagram")
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .bg(theme.muted.opacity(0.3))
            .drag_over::<DraggedTable>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, table: &DraggedTable, window, cx| {
                let origin = this.origin.get();
                let mouse = window.mouse_position();
                let at = (
                    f32::from(mouse.x - origin.x).max(0.) - BOX_WIDTH / 2.,
                    f32::from(mouse.y - origin.y).max(0.) - HEADER / 2.,
                );
                let t = table.clone();
                this.add_table(
                    t.schema,
                    t.name,
                    t.view,
                    Some((at.0.max(0.), at.1.max(0.))),
                    window,
                    cx,
                );
            }))
            .child(
                div()
                    .relative()
                    .w(px(width))
                    .h(px(height))
                    .child(drawing)
                    .children(boxes)
                    .children(badges),
            )
            .when(empty, |view| {
                view.child(
                    v_flex()
                        .absolute()
                        .inset_0()
                        .p_4()
                        .gap_1()
                        .items_center()
                        .justify_center()
                        .text_center()
                        .text_color(muted)
                        .child("Drop tables here.")
                        .child(
                            div()
                                .text_sm()
                                .child("Drag a column onto another table's column to join them."),
                        ),
                )
            })
            .scrollbar(&self.scroll, ScrollbarAxis::Both)
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let check = |id: &'static str,
                     label: &'static str,
                     on: bool,
                     set: fn(&mut QueryBuilderView, bool)| {
            Checkbox::new(id)
                .label(label)
                .checked(on)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    set(this, *checked);
                    this.refresh(cx);
                }))
        };
        h_flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                tool_button("qb-execute", AppIcon::Play, "Execute")
                    .ghost()
                    .small()
                    .loading(self.running)
                    .on_click(cx.listener(|this, _, window, cx| this.execute(window, cx))),
            )
            .child(
                tool_button("qb-open", AppIcon::FileSearch, "Open in Query Analyzer")
                    .ghost()
                    .small()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_in_query_analyzer(window, cx)),
                    ),
            )
            .child(
                tool_button("qb-copy", AppIcon::Copy, "Copy SQL")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.copy_sql(window, cx))),
            )
            .child(separator(cx))
            .child(
                tool_button("qb-clear", AppIcon::Trash, "Clear")
                    .ghost()
                    .small()
                    .disabled(self.query.tables.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.clear(cx))),
            )
            .child(separator(cx))
            .child(div().text_sm().child("Max rows"))
            .child(Input::new(&self.max_rows).small().w(px(80.)))
            .child(separator(cx))
            .child(
                h_flex()
                    .gap_3()
                    .text_sm()
                    .child(check("qb-quote", "Quote names", self.quote, |this, on| {
                        this.quote = on
                    }))
                    .child(check(
                        "qb-qualify",
                        "With schema",
                        self.qualify,
                        |this, on| this.qualify = on,
                    ))
                    .child(check(
                        "qb-auto-join",
                        "Join on foreign keys",
                        self.auto_join,
                        |this, on| this.auto_join = on,
                    )),
            )
    }

    fn render_bottom(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let page = match self.tab {
            0 => v_flex()
                .size_full()
                .when_some(self.error.clone(), |el, error| {
                    el.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_sm()
                            .text_color(theme.danger)
                            .child(error),
                    )
                })
                .child(
                    Editor::new(&self.sql)
                        .readonly(true)
                        .bordered(false)
                        .flex_1(),
                )
                .into_any_element(),
            1 => match &self.result {
                Some(grid) => DataTable::new(grid)
                    .stripe(true)
                    .column_lines(true)
                    .small()
                    .into_any_element(),
                None => div()
                    .p_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Execute the query to see its rows.")
                    .into_any_element(),
            },
            _ => div()
                .id("qb-messages")
                .size_full()
                .p_2()
                .overflow_y_scroll()
                .font_family(theme.mono_font_family.clone())
                .text_sm()
                .children(self.messages.iter().map(|(text, error)| {
                    div()
                        .when(*error, |el| el.text_color(theme.danger))
                        .child(text.clone())
                }))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(
                TabBar::new("qb-tabs")
                    .underline()
                    .selected_index(self.tab)
                    .children(TABS.map(|label| Tab::new().label(label)))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.tab = *ix;
                        cx.notify();
                    })),
            )
            .child(div().flex_1().min_h_0().child(page))
    }
}

impl EventEmitter<DocumentEvent> for QueryBuilderView {}

impl Focusable for QueryBuilderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for QueryBuilderView {
    fn title(&self, cx: &App) -> SharedString {
        let server = self.services.name(&self.server, cx);
        format!("{TITLE}: {server} › {}", picked(&self.database, cx)).into()
    }

    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }
}

impl Render for QueryBuilderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.sql.read(cx).value() != self.sql_text.as_str() {
            let sql = self.sql_text.clone();
            self.sql
                .update(cx, |editor, cx| editor.set_value(sql, window, cx));
        }
        let border = cx.theme().border;
        let top = h_flex()
            .size_full()
            .child(self.render_objects(cx))
            .child(
                v_flex()
                    .id("qb-decks")
                    .w(px(220.))
                    .flex_none()
                    .h_full()
                    .gap_2()
                    .p_2()
                    .border_r_1()
                    .border_color(border)
                    .overflow_y_scroll()
                    .child(self.render_conditions(Deck::Where, cx))
                    .child(self.render_list_deck(Deck::GroupBy, cx))
                    .child(self.render_conditions(Deck::Having, cx))
                    .child(self.render_list_deck(Deck::OrderBy, cx)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_2()
                    .p_2()
                    .child(self.render_select_deck(cx))
                    .child(self.render_diagram(cx)),
            );
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(self.render_toolbar(cx))
            .child(
                v_resizable(SharedString::from(format!("qb-split-{}", cx.entity_id())))
                    .child(resizable_panel().child(top))
                    .child(
                        resizable_panel()
                            .size(px(260.))
                            .size_range(px(80.)..px(2000.))
                            .child(
                                div()
                                    .size_full()
                                    .border_t_1()
                                    .border_color(border)
                                    .child(self.render_bottom(cx)),
                            ),
                    ),
            )
    }
}
