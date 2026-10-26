//! A table's rows in a tab of their own, read a page at a time as the grid
//! scrolls. A typed WHERE condition filters them and a typed ORDER BY
//! sorts them on the server; a column header and a cell's filters fill
//! those in.

use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Copy, Editor, EditorState, InputEvent, SelectAll};
use gpui_kit::component::table::{ColumnSort, DataTable, TableState};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::Dialect;
use wds_catalog::data_compare::{primary_key, table_columns};
use wds_catalog::table_data::Page;
use wds_jdbc::{ResultTable, StatementResult, Values};

use crate::completion::{Location, PartCompletions, SqlCompletions};
use crate::icons::AppIcon;
use crate::large_values::{self, Origin, Request};
use crate::menus::{CopyWithHeaders, Execute, ViewValue};
use crate::message::Message;
use crate::options::Options;
use crate::result_grid::{self, FilterByValue, ResultGrid};
use crate::servers::Registration;
use crate::servers_panel::{ServersPanel, error_text};
use crate::session::{self, Session};
use crate::sql_highlighter;
use crate::value_viewer::{self, SaveWhole};
use crate::work_area::{Document, DocumentEvent};

/// Rows read at a time.
const PAGE: usize = 500;

const CLOSED: &str = "The connection thread stopped unexpectedly.";

/// The table a tab shows.
pub struct TableAt {
    pub server: String,
    pub database: String,
    pub schema: String,
    pub table: String,
}

/// A page read: its SELECT, the rows, the time it took, and the table's
/// primary key, read with the first.
type Read = Result<(String, ResultTable, u128, Vec<String>), String>;

pub struct TableData {
    at: TableAt,
    dialect: Dialect,
    reg: Registration,
    session: Session,
    /// The primary key's columns, which order the rows unless told; known
    /// once the first page is read.
    key: Option<Vec<String>>,
    filter: Entity<EditorState>,
    order: Entity<EditorState>,
    grid: Entity<TableState<ResultGrid>>,
    /// Each page's SELECT and its first row, to read a large value again.
    pages: Vec<(String, usize)>,
    /// The condition and order the rows shown were read with.
    read_with: (String, String),
    /// What a column header put into ORDER BY.
    header_order: Option<String>,
    /// The read under way, by its number; older ones' rows are dropped.
    reading: Option<usize>,
    reads: usize,
    millis: u128,
    /// The rows the condition lets through, once counted.
    count: Option<Result<String, String>>,
    error: Option<String>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl TableData {
    pub fn new(
        at: TableAt,
        dialect: Dialect,
        reg: Registration,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let completions = Rc::new(SqlCompletions::new(
            servers,
            dialect,
            Location {
                server: at.server.clone(),
                database: at.database.clone(),
                schema: Some(at.schema.clone()),
            },
        ));
        completions.preload(cx);
        let quote = cx.global::<Options>().quote(dialect);
        let from = format!(
            "SELECT * FROM {} ",
            dialect.qualified(&at.schema, &at.table, quote)
        );
        let part = |prefix: &str, placeholder: &str, window: &mut Window, cx: &mut App| {
            let provider = Rc::new(PartCompletions {
                inner: completions.clone(),
                prefix: format!("{from}{prefix} "),
            });
            let placeholder = placeholder.to_owned();
            cx.new(|cx| {
                let mut editor = EditorState::new(window, cx)
                    .language("sql")
                    .line_number(false)
                    .submit_on_enter(true)
                    .soft_wrap(false)
                    .scroll_beyond_last_line(Some(0))
                    .folding(false)
                    .placeholder(placeholder);
                sql_highlighter::install(&mut editor, Some(dialect), cx);
                let lsp = editor.lsp_mut();
                lsp.completion_provider = Some(provider);
                lsp.completion_menu.max_width = px(360.);
                editor
            })
        };
        let filter = part("WHERE", "Every row", window, cx);
        let order = part("ORDER BY", "", window, cx);
        let submit = |this: &mut Self,
                      _: &Entity<EditorState>,
                      event: &InputEvent,
                      window: &mut Window,
                      cx: &mut Context<Self>| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                this.read(false, window, cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&filter, window, submit),
            cx.subscribe_in(&order, window, submit),
        ];
        let this = cx.entity().downgrade();
        let grid = cx.new(|cx| {
            let mut grid = ResultGrid::new(ResultTable {
                columns: Vec::new(),
                rows: Vec::new(),
                truncated: false,
            });
            grid.set_filterable();
            grid.set_server_sorted();
            let tab = this.clone();
            grid.set_sorted(Rc::new(move |by, window, cx| {
                later(&tab, window, cx, move |this, window, cx| {
                    this.sort_by(by, window, cx)
                })
            }));
            let tab = this.clone();
            grid.set_load_more(Rc::new(move |window, cx| {
                later(&tab, window, cx, |this, window, cx| {
                    this.read(true, window, cx)
                })
            }));
            grid.set_open(Rc::new(move |row, col, window, cx| {
                later(&this, window, cx, move |this, window, cx| {
                    this.read_value(row, col, window, cx)
                })
            }));
            TableState::new(grid, window, cx).cell_selectable(true)
        });
        let mut this = Self {
            at,
            dialect,
            reg,
            session: Session::new(),
            key: None,
            filter,
            order,
            grid,
            pages: Vec::new(),
            read_with: Default::default(),
            header_order: None,
            reading: None,
            reads: 0,
            millis: 0,
            count: None,
            error: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.read(false, window, cx);
        this
    }

    /// Reads the first page as typed, or with `more` the page after the
    /// rows read.
    fn read(&mut self, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.grid.read(cx).delegate().table().rows.len();
        if more && (self.reading.is_some() || !self.grid.read(cx).delegate().table().truncated) {
            return;
        }
        let (filter, order) = match more {
            true => self.read_with.clone(),
            false => (
                self.filter.read(cx).value().trim().to_owned(),
                self.order.read(cx).value().trim().to_owned(),
            ),
        };
        // An order typed over a header's leaves the header unsorted.
        if !more && self.header_order.as_ref().is_some_and(|by| *by != order) {
            self.header_order = None;
            self.grid.update(cx, |grid, cx| {
                grid.delegate_mut().set_sort(0, ColumnSort::Default);
                grid.refresh(cx);
            });
        }
        let (dialect, reg, key) = (self.dialect, self.reg.clone(), self.key.clone());
        let (schema, table) = (self.at.schema.clone(), self.at.table.clone());
        let quote = cx.global::<Options>().quote(dialect);
        let offset = if more { rows } else { 0 };
        let done = self.session.run(move |conn| -> Read {
            session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))?;
            let conn = conn.as_ref().expect("connected above");
            let key = match key {
                Some(key) => key,
                None => conn
                    .query(dialect.data_columns(), &[&schema, &table])
                    .map(|described| primary_key(&table_columns(&described.rows)))
                    .unwrap_or_default(),
            };
            let sql = dialect.table_page(
                &Page {
                    schema: &schema,
                    table: &table,
                    filter: &filter,
                    order: &order,
                    key: &key,
                    offset,
                    // One more tells there are more.
                    rows: PAGE + 1,
                },
                quote,
            );
            let start = Instant::now();
            let mut results = conn
                .execute_as(&sql, Some(PAGE), Values::Summary)
                .map_err(|err| error_text(&err.to_string()))?;
            let millis = start.elapsed().as_millis();
            crate::data_masking::apply(&reg, &sql, &mut results);
            let rows = results
                .into_iter()
                .find_map(|result| match result {
                    StatementResult::Rows(table) => Some(table),
                    _ => None,
                })
                .ok_or_else(|| "The query returns no rows.".to_owned())?;
            Ok((sql, rows, millis, key))
        });
        self.reads += 1;
        let read = self.reads;
        self.reading = Some(read);
        if !more {
            self.count = None;
        }
        cx.notify();
        let typed = (
            self.filter.read(cx).value().trim().to_owned(),
            self.order.read(cx).value().trim().to_owned(),
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await.unwrap_or_else(|_| Err(CLOSED.into()));
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reading == Some(read) {
                    this.reading = None;
                    this.show(more, typed, result, window, cx);
                }
            });
        })
        .detach();
    }

    fn show(
        &mut self,
        more: bool,
        typed: (String, String),
        result: Read,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (sql, rows, millis, key) = match result {
            Ok(read) => read,
            Err(err) => {
                self.error = Some(err);
                return cx.notify();
            }
        };
        self.error = None;
        if self.key.is_none() {
            let quote = cx.global::<Options>().quote(self.dialect);
            let names: Vec<String> = key.iter().map(|k| self.dialect.name(k, quote)).collect();
            let hint = match names.is_empty() {
                true => "As the server reads them".to_owned(),
                false => format!("{}, the primary key", names.join(", ")),
            };
            self.order
                .update(cx, |editor, cx| editor.set_placeholder(hint, window, cx));
        }
        self.key = Some(key);
        self.millis = millis;
        let first = self.grid.read(cx).delegate().table().rows.len();
        self.grid.update(cx, |grid, cx| {
            if more {
                grid.delegate_mut().append(rows);
                return cx.notify();
            }
            let columns = |table: &ResultTable| -> Vec<String> {
                table.columns.iter().map(|c| c.name.clone()).collect()
            };
            let new_columns = columns(grid.delegate().table()) != columns(&rows);
            grid.clear_selection(cx);
            grid.delegate_mut().set_rows(rows);
            if new_columns {
                grid.refresh(cx);
            }
            grid.scroll_to_row(0, cx);
        });
        match more {
            true => self.pages.push((sql, first)),
            false => {
                self.pages = vec![(sql, 0)];
                self.read_with = typed;
            }
        }
        cx.notify();
    }

    /// A column header sorted the rows: its order, read on the server.
    fn sort_by(
        &mut self,
        by: Option<(usize, ColumnSort)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let quote = cx.global::<Options>().quote(self.dialect);
        let order = by.and_then(|(col, sort)| {
            let column = self.grid.read(cx).delegate().columns().get(col)?;
            let name = self.dialect.name(&column.name, quote);
            Some(match sort {
                ColumnSort::Descending => format!("{name} DESC"),
                _ => format!("{name} ASC"),
            })
        });
        let text = order.clone().unwrap_or_default();
        self.order
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
        self.header_order = order;
        self.read(false, window, cx);
    }

    /// Adds a cell's value to the condition, and reads again.
    fn filter_by(&mut self, action: &FilterByValue, window: &mut Window, cx: &mut Context<Self>) {
        let grid = self.grid.read(cx).delegate();
        let Some(column) = grid.columns().get(action.col) else {
            return;
        };
        let quote = cx.global::<Options>().quote(self.dialect);
        let name = self.dialect.name(&column.name, quote);
        let condition = match (grid.shown_value(action.row, action.col), action.only) {
            (None, true) => format!("{name} IS NULL"),
            (None, false) => format!("{name} IS NOT NULL"),
            (Some(value), only) => {
                let value = self.dialect.value_literal(value, column.sql_type);
                format!("{name} {} {value}", if only { "=" } else { "<>" })
            }
        };
        let typed = self.filter.read(cx).value().trim().to_owned();
        let text = match typed.as_str() {
            "" => condition,
            typed if typed.to_lowercase().contains(" or ") => {
                format!("({typed}) AND {condition}")
            }
            typed => format!("{typed} AND {condition}"),
        };
        self.filter
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
        self.read(false, window, cx);
    }

    /// Counts the rows the condition lets through.
    fn count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (dialect, reg) = (self.dialect, self.reg.clone());
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect.table_count(&self.at.schema, &self.at.table, &self.read_with.0, quote);
        let done = self.session.run(move |conn| -> Result<String, String> {
            session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))?;
            let counted = conn
                .as_ref()
                .expect("connected above")
                .query(&sql, &[])
                .map_err(|err| error_text(&err.to_string()))?;
            Ok(counted
                .rows
                .first()
                .and_then(|row| row.first().cloned().flatten())
                .unwrap_or_default())
        });
        self.count = Some(Ok("…".into()));
        let reads = self.reads;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let counted = done.await.unwrap_or_else(|_| Err(CLOSED.into()));
            let _ = this.update(cx, |this, cx| {
                // Rows read since have a count of their own.
                if this.reads == reads {
                    this.count = Some(counted);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads row `row`'s large value in column `col` again, and opens it.
    fn read_value(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let grid = self.grid.read(cx).delegate();
        let Some(summary) = grid.large(row, col).cloned() else {
            return;
        };
        let Some((sql, first)) = self.pages.iter().rev().find(|(_, first)| *first <= row) else {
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
            origin: Origin {
                sql: sql.clone(),
                result: 0,
            },
            row: row - first,
            column: col,
            summary,
            columns: table.columns.clone(),
            values,
            dialect: Some(self.dialect),
        };
        let session = self.session.clone();
        let read = session.run(move |conn| match conn {
            Some(conn) => large_values::read(conn, &request),
            None => Err(CLOSED.into()),
        });
        cx.spawn_in(window, async move |_, cx| {
            let read = read.await.unwrap_or_else(|_| Err(CLOSED.into()));
            let _ = cx.update(|window, cx| match read {
                Ok((Some(value), at)) => {
                    let save: SaveWhole = Rc::new(move |path| {
                        let at = at.clone();
                        session.run(move |conn| match conn {
                            Some(conn) => conn
                                .save_value(&at, &path)
                                .map_err(|err| error_text(&err.to_string())),
                            None => Err(CLOSED.into()),
                        })
                    });
                    value_viewer::open_read(title, &type_name, value, save, window, cx);
                }
                Ok((None, _)) => {
                    let text = "The value is NULL now. Read the rows again.";
                    Message::information("View Value", text).show(window, cx);
                }
                Err(text) => Message::error("View Value", error_text(&text)).show(window, cx),
            });
        })
        .detach();
    }

    /// The rows read, with how many there are once counted.
    fn summary(&self, cx: &App) -> String {
        let table = self.grid.read(cx).delegate().table();
        let read = table.rows.len();
        let time = format!(" [Time: {}ms]", self.millis);
        match &self.count {
            Some(Ok(total)) if total != "…" => format!("{read} of {total} record(s){time}"),
            _ if table.truncated => format!("{read} record(s), more as you scroll{time}"),
            _ => format!("{read} record(s){time}"),
        }
    }
}

impl EventEmitter<DocumentEvent> for TableData {}

impl Focusable for TableData {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for TableData {
    fn title(&self, _: &App) -> SharedString {
        format!("Data: {}", self.at.table).into()
    }

    fn server(&self) -> Option<&str> {
        Some(&self.at.server)
    }
}

impl Render for TableData {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, danger) = (theme.border, theme.muted_foreground, theme.danger);
        let label = |text: &'static str| div().flex_none().text_sm().text_color(muted).child(text);
        let reading = self.reading.is_some();
        let counting = matches!(&self.count, Some(Ok(text)) if text == "…");
        let grid = self.grid.clone();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Execute, window, cx| this.read(false, window, cx)))
            .child(
                h_flex()
                    .flex_none()
                    .items_start()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(border)
                    .child(label("WHERE").pt_1())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Editor::new(&self.filter).h(px(28.))),
                    )
                    .child(label("ORDER BY").pt_1())
                    .child(div().w(px(260.)).child(Editor::new(&self.order).h(px(28.))))
                    .child(
                        Button::new("read")
                            .small()
                            .icon(Icon::new(AppIcon::Play))
                            .label("Run")
                            .tooltip("Read the rows with this condition and order (Enter)")
                            .loading(reading)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.read(false, window, cx)),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(muted)
                    .child(div().flex_1().child(self.summary(cx)))
                    .when_some(
                        self.count.as_ref().and_then(|count| count.as_ref().err()),
                        |bar, err| bar.child(div().text_color(danger).child(err.clone())),
                    )
                    .child(
                        Button::new("count")
                            .ghost()
                            .small()
                            .icon(Icon::new(AppIcon::Hash))
                            .label("Count")
                            .tooltip("Count the rows the condition lets through")
                            .loading(counting)
                            .on_click(cx.listener(|this, _, window, cx| this.count(window, cx))),
                    ),
            )
            .when_some(self.error.clone(), |page, err| {
                page.child(
                    div()
                        .flex_none()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(danger)
                        .child(err),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .on_action({
                        let grid = grid.clone();
                        move |_: &Copy, _, cx| result_grid::copy(&grid, false, cx)
                    })
                    .on_action({
                        let grid = grid.clone();
                        move |_: &CopyWithHeaders, _, cx| result_grid::copy(&grid, true, cx)
                    })
                    .on_action({
                        let grid = grid.clone();
                        move |_: &SelectAll, _, cx| grid.update(cx, result_grid::select_all)
                    })
                    .on_action({
                        let grid = grid.clone();
                        move |_: &ViewValue, window, cx| result_grid::view_value(&grid, window, cx)
                    })
                    .on_action(cx.listener(|this, action: &FilterByValue, window, cx| {
                        this.filter_by(action, window, cx)
                    }))
                    .child(
                        DataTable::new(&self.grid)
                            .stripe(true)
                            .column_lines(true)
                            .small(),
                    ),
            )
    }
}

/// Runs `f` on the tab once the grid asking for it is done.
fn later(
    this: &WeakEntity<TableData>,
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(&mut TableData, &mut Window, &mut Context<TableData>) + 'static,
) {
    let this = this.clone();
    window.defer(cx, move |window, cx| {
        let _ = this.update(cx, |this, cx| f(this, window, cx));
    });
}
