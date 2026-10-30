//! A table's rows in a tab of their own, read a page at a time as the grid
//! scrolls. A typed WHERE condition filters them and a typed ORDER BY
//! sorts them on the server; a column header and a cell's filters fill
//! those in. With a primary key its rows can be changed, added and
//! deleted, and the changes submitted in one transaction.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Copy, Editor, EditorState, InputEvent, InputState, SelectAll};
use gpui_kit::component::table::{ColumnSort, DataTable, TableState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::data_compare::{primary_key, table_columns};
use wds_catalog::table_data::{Page, RowChange};
use wds_catalog::{Dialect, Quote};
use wds_jdbc::{Connection, ResultTable, StatementResult, Values};

use crate::completion::{Location, PartCompletions, SqlCompletions};
use crate::grid::tool_button;
use crate::icons::AppIcon;
use crate::large_values::{self, Origin, Request};
use crate::menus::{CopyWithHeaders, Execute, ViewValue};
use crate::message::Message;
use crate::options::Options;
use crate::result_grid::{
    self, AddRow, EditCell, FilterByValue, Pending, RemoveRows, ResultGrid, RevertRows, SetNull,
};
use crate::servers::Registration;
use crate::servers_panel::{ServersPanel, error_text};
use crate::session::{self, Session};
use crate::sql_highlighter;
use crate::sql_preview;
use crate::toolbar::{separator, toolbar};
use crate::value_viewer::{self, SaveWhole};
use crate::work_area::{Document, DocumentEvent};

/// Rows read at a time.
pub(crate) const PAGE: usize = 500;

const CLOSED: &str = "The connection thread stopped unexpectedly.";

/// The table a tab shows.
pub struct TableAt {
    pub server: String,
    pub database: String,
    pub schema: String,
    pub table: String,
}

/// What a read reads.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// The first page, as typed.
    Typed,
    /// The page after the rows read.
    More,
    /// The rows read, again, after the changes are submitted.
    Again,
}

/// A page read.
struct Read {
    sql: String,
    rows: ResultTable,
    millis: u128,
    /// The table's primary key and generated columns, read with the first.
    key: Vec<String>,
    generated: Vec<String>,
    /// The columns data masking hid.
    masked: Vec<usize>,
}

pub struct TableData {
    at: TableAt,
    dialect: Dialect,
    reg: Registration,
    session: Session,
    /// The primary key's columns, which order the rows unless told; known
    /// once the first page is read.
    key: Option<Vec<String>>,
    generated: Vec<String>,
    /// The key's columns among those read, which find a row to change.
    key_cols: Vec<usize>,
    /// Why the rows cannot be changed.
    read_only: Option<&'static str>,
    saving: bool,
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
    count: Option<Result<u64, String>>,
    /// Stops the count under way, for rows read again.
    count_stop: Arc<AtomicBool>,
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
                this.read_typed(window, cx);
            }
        };
        let editor = cx.new(|cx| InputState::new(window, cx));
        let edited = |this: &mut Self,
                      _: &Entity<InputState>,
                      event: &InputEvent,
                      window: &mut Window,
                      cx: &mut Context<Self>| {
            match event {
                InputEvent::PressEnter { .. } => this.grid.update(cx, |grid, cx| {
                    grid.delegate_mut().finish_edit(true, cx);
                    window.focus(&grid.focus_handle(cx), cx);
                }),
                InputEvent::Blur => this
                    .grid
                    .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx)),
                _ => return,
            }
            cx.notify();
        };
        let subscriptions = vec![
            cx.subscribe_in(&filter, window, submit),
            cx.subscribe_in(&order, window, submit),
            cx.subscribe_in(&editor, window, edited),
        ];
        let this = cx.entity().downgrade();
        let grid = cx.new(|cx| {
            let mut grid = ResultGrid::new(ResultTable {
                columns: Vec::new(),
                rows: Vec::new(),
                truncated: false,
            });
            grid.set_editor(editor);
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
                    this.read(How::More, window, cx)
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
            generated: Vec::new(),
            key_cols: Vec::new(),
            read_only: None,
            saving: false,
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
            count_stop: Arc::default(),
            error: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.read(How::Typed, window, cx);
        this
    }

    /// Reads the first page as typed, asking first to drop the changes
    /// not submitted.
    fn read_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grid
            .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx));
        let pending = self.grid.read(cx).delegate().pending();
        if !pending.any() {
            return self.read(How::Typed, window, cx);
        }
        let this = cx.entity().downgrade();
        let text = format!(
            "Read the rows again, dropping the changes not submitted ({})?",
            pending.text()
        );
        Message::question("Read Again", text).ask(window, cx, move |answer, window, cx| {
            if answer == Some(0) {
                let _ = this.update(cx, |this, cx| this.read(How::Typed, window, cx));
            }
        });
    }

    fn read(&mut self, how: How, window: &mut Window, cx: &mut Context<Self>) {
        let grid = self.grid.read(cx).delegate();
        let read_rows = grid.read_rows();
        if how == How::More && (self.reading.is_some() || !grid.table().truncated) {
            return;
        }
        let (filter, order) = match how {
            How::Typed => (
                self.filter.read(cx).value().trim().to_owned(),
                self.order.read(cx).value().trim().to_owned(),
            ),
            How::More | How::Again => self.read_with.clone(),
        };
        // An order typed over a header's leaves the header unsorted.
        if how == How::Typed && self.header_order.as_ref().is_some_and(|by| *by != order) {
            self.header_order = None;
            self.grid.update(cx, |grid, cx| {
                grid.delegate_mut().set_sort(0, ColumnSort::Default);
                grid.refresh(cx);
            });
        }
        let (dialect, reg) = (self.dialect, self.reg.clone());
        let described = self.key.clone().map(|key| (key, self.generated.clone()));
        let (schema, table) = (self.at.schema.clone(), self.at.table.clone());
        let quote = cx.global::<Options>().quote(dialect);
        let (offset, rows) = match how {
            How::Typed => (0, PAGE),
            How::More => (read_rows, PAGE),
            How::Again => (0, read_rows.max(PAGE)),
        };
        let done = self.session.run(move |conn| -> Result<Read, String> {
            session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))?;
            let conn = conn.as_ref().expect("connected above");
            let (key, generated) = match described {
                Some(described) => described,
                None => {
                    let columns = conn
                        .query(dialect.data_columns(), &[&schema, &table])
                        .map(|described| table_columns(&described.rows))
                        .unwrap_or_default();
                    let generated = columns
                        .iter()
                        .filter(|column| column.generated)
                        .map(|column| column.name.clone())
                        .collect();
                    (primary_key(&columns), generated)
                }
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
                    rows: rows + 1,
                },
                quote,
            );
            let start = Instant::now();
            let mut results = conn
                .execute_as(&sql, Some(rows), Values::Summary)
                .map_err(|err| error_text(&err.to_string()))?;
            let millis = start.elapsed().as_millis();
            let masked = crate::data_masking::apply(&reg, &sql, &mut results);
            let rows = results
                .into_iter()
                .find_map(|result| match result {
                    StatementResult::Rows(table) => Some(table),
                    _ => None,
                })
                .ok_or_else(|| "The query returns no rows.".to_owned())?;
            Ok(Read {
                sql,
                rows,
                millis,
                key,
                generated,
                masked: masked.into_iter().next().unwrap_or_default(),
            })
        });
        self.reads += 1;
        let read = self.reads;
        self.reading = Some(read);
        if how != How::More {
            self.count = None;
            self.count_stop.store(true, Ordering::Release);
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
                    this.show(how, typed, result, window, cx);
                }
            });
        })
        .detach();
    }

    fn show(
        &mut self,
        how: How,
        typed: (String, String),
        result: Result<Read, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Read {
            sql,
            rows,
            millis,
            key,
            generated,
            masked,
        } = match result {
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
        self.generated = generated;
        self.millis = millis;
        let first = self.grid.read(cx).delegate().table().rows.len();
        self.grid.update(cx, |grid, cx| {
            if how == How::More {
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
            if how == How::Typed {
                grid.scroll_to_row(0, cx);
            }
        });
        match how {
            How::More => self.pages.push((sql, first)),
            How::Typed => {
                self.pages = vec![(sql, 0)];
                self.read_with = typed;
                self.writable(&masked, cx);
            }
            How::Again => {
                self.pages = vec![(sql, 0)];
                self.writable(&masked, cx);
            }
        }
        if how != How::More && self.grid.read(cx).delegate().table().truncated {
            self.count(window, cx);
        }
        cx.notify();
    }

    /// Which columns may change: with a primary key read, not masked, and
    /// neither numbered nor computed by the server.
    fn writable(&mut self, masked: &[usize], cx: &mut Context<Self>) {
        let key = self.key.clone().unwrap_or_default();
        let grid = self.grid.read(cx).delegate();
        let columns = grid.columns();
        let index = |name: &str| {
            columns.iter().position(|c| c.name == name).or_else(|| {
                columns
                    .iter()
                    .position(|c| c.name.eq_ignore_ascii_case(name))
            })
        };
        let key_cols: Option<Vec<usize>> = key.iter().map(|name| index(name)).collect();
        self.read_only = match &key_cols {
            _ if key.is_empty() => Some("Read only: the table has no primary key."),
            None => Some("Read only: the primary key's columns are not read."),
            Some(cols) if cols.iter().any(|col| masked.contains(col)) => {
                Some("Read only: the primary key is masked.")
            }
            Some(_) => None,
        };
        self.key_cols = key_cols.unwrap_or_default();
        let writable = columns
            .iter()
            .enumerate()
            .map(|(ix, column)| {
                self.read_only.is_none()
                    && !column.auto_increment
                    && !masked.contains(&ix)
                    && !self
                        .generated
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(&column.name))
            })
            .collect();
        let names = columns.iter().map(|column| column.name.clone()).collect();
        self.grid.update(cx, |grid, _| {
            grid.delegate_mut().set_writable(writable, names)
        });
    }

    fn edit_cell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grid
            .update(cx, |grid, cx| ResultGrid::edit_selected(grid, window, cx));
    }

    fn add_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            ResultGrid::add_row_after_selection(grid, window, cx)
        });
        cx.notify();
    }

    fn statements(&self, cx: &App) -> Vec<(String, bool)> {
        let quote = cx.global::<Options>().quote(self.dialect);
        let at = (self.at.schema.as_str(), self.at.table.as_str());
        statements(
            self.grid.read(cx).delegate(),
            self.dialect,
            at,
            &self.key_cols,
            quote,
        )
    }

    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grid
            .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx));
        preview(&self.statements(cx), self.dialect, window, cx);
    }

    /// Submits the changes, asking first when rows are to be deleted.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grid
            .update(cx, |grid, cx| grid.delegate_mut().finish_edit(true, cx));
        let pending = self.grid.read(cx).delegate().pending();
        if !pending.any() || self.saving {
            return;
        }
        let this = cx.entity().downgrade();
        confirm(pending, window, cx, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.save(window, cx));
        });
    }

    /// Runs the statements in one transaction; the rows are read again
    /// once they ran, and the changes kept when one failed.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let statements = self.statements(cx);
        if statements.is_empty() {
            self.grid
                .update(cx, |grid, _| grid.delegate_mut().revert(None));
            return cx.notify();
        }
        let reg = self.reg.clone();
        let done = self
            .session
            .run(move |conn| run_changes(conn, &reg, &statements, false));
        self.saving = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved = done.await.unwrap_or_else(|_| Err(CLOSED.into()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match saved {
                    Ok(()) => this.read(How::Again, window, cx),
                    Err(err) => Message::error("Submit Changes", err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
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
        self.read_typed(window, cx);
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
        self.read_typed(window, cx);
    }

    /// Counts the rows the condition lets through, once there are more
    /// than a page.
    fn count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (dialect, reg) = (self.dialect, self.reg.clone());
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect.table_count(&self.at.schema, &self.at.table, &self.read_with.0, quote);
        self.count_stop = Arc::default();
        let stop = self.count_stop.clone();
        let done = self.session.run(move |conn| -> Result<u64, String> {
            session::connect(conn, &reg).map_err(|err| error_text(&err.to_string()))?;
            count_rows(conn.as_ref().expect("connected above"), &sql, &stop)
        });
        let reads = self.reads;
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
        let grid = self.grid.read(cx).delegate();
        let (table, read) = (grid.table(), grid.read_rows());
        let time = format!(" [Time: {}ms]", self.millis);
        match &self.count {
            Some(Ok(total)) if table.truncated => format!("{read} of {total} record(s){time}"),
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

    fn has_changes(&self, cx: &App) -> bool {
        self.grid.read(cx).delegate().pending().any()
    }
}

impl Render for TableData {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, danger) = (theme.border, theme.muted_foreground, theme.danger);
        let label = |text: &'static str| div().flex_none().text_sm().text_color(muted).child(text);
        let reading = self.reading.is_some();
        let grid = self.grid.clone();
        let pending = grid.read(cx).delegate().pending();
        let editable = grid.read(cx).delegate().editable();
        let selected = grid.read(cx).selected_range().is_some();
        let tools = toolbar("data-tools")
            .child(
                tool_button("add-row", AppIcon::ListPlus, "Add Row")
                    .tooltip("Add a row after the selected one (Insert)")
                    .on_click(cx.listener(|this, _, window, cx| this.add_row(window, cx))),
            )
            .child(
                tool_button("remove-rows", AppIcon::ListX, "Remove Rows")
                    .tooltip("Delete the selected rows on Submit (Delete)")
                    .disabled(!selected)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.grid.update(cx, ResultGrid::remove_rows);
                        cx.notify();
                    })),
            )
            .content(separator(cx))
            .child(
                tool_button("revert", AppIcon::Undo2, "Revert")
                    .tooltip("Drop the changes not submitted")
                    .disabled(!pending.any())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.grid
                            .update(cx, |grid, _| grid.delegate_mut().revert(None));
                        cx.notify();
                    })),
            )
            .child(
                tool_button("preview", AppIcon::FileCode, "Preview SQL")
                    .tooltip("Show the statements Submit runs")
                    .disabled(!pending.any())
                    .on_click(cx.listener(|this, _, window, cx| this.preview(window, cx))),
            )
            .child(
                tool_button("submit", AppIcon::Check, "Submit")
                    .tooltip("Save the changes in one transaction")
                    .disabled(!pending.any())
                    .loading(self.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            );
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Execute, window, cx| this.read_typed(window, cx)))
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
                                cx.listener(|this, _, window, cx| this.read_typed(window, cx)),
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
                    .when(editable, |bar| bar.child(tools))
                    .when(pending.any(), |bar| {
                        bar.child(div().flex_none().child(pending.text()))
                    })
                    .when_some(self.read_only, |bar, note| {
                        bar.child(div().flex_none().child(note))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_right()
                            .child(self.summary(cx)),
                    )
                    .when_some(
                        self.count.as_ref().and_then(|count| count.as_ref().err()),
                        |bar, err| bar.child(div().text_color(danger).child(err.clone())),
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
                    .on_action(
                        cx.listener(|this, _: &EditCell, window, cx| this.edit_cell(window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &SetNull, _, cx| {
                        this.grid.update(cx, ResultGrid::set_null);
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &AddRow, window, cx| this.add_row(window, cx)))
                    .on_action(cx.listener(|this, _: &RemoveRows, _, cx| {
                        this.grid.update(cx, ResultGrid::remove_rows);
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &RevertRows, _, cx| {
                        this.grid.update(cx, ResultGrid::revert_rows);
                        cx.notify();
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

/// The statements of a grid's changes to table `at`, finding rows by the
/// columns `key`; each with whether it must change exactly one row.
pub(crate) fn statements(
    grid: &ResultGrid,
    dialect: Dialect,
    at: (&str, &str),
    key: &[usize],
    quote: Quote,
) -> Vec<(String, bool)> {
    grid.row_changes(key)
        .iter()
        .map(|change| {
            let sql = dialect.row_change(at.0, at.1, change, quote);
            (sql, !matches!(change, RowChange::Insert(_)))
        })
        .collect()
}

pub(crate) fn preview(
    statements: &[(String, bool)],
    dialect: Dialect,
    window: &mut Window,
    cx: &mut App,
) {
    let sql: Vec<String> = statements
        .iter()
        .map(|(sql, _)| format!("{sql};"))
        .collect();
    sql_preview::open("Preview SQL", sql.join("\n"), dialect, window, cx);
}

/// Asks before rows are deleted ("Delete 3 row(s) and change 5?"), then
/// submits, once the view asking is done.
pub(crate) fn confirm(
    pending: Pending,
    window: &mut Window,
    cx: &mut App,
    submit: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    if pending.deleted == 0 {
        return window.defer(cx, submit);
    }
    let mut parts = vec![format!("delete {} row(s)", pending.deleted)];
    if pending.changed > 0 {
        parts.push(format!("change {}", pending.changed));
    }
    if pending.added > 0 {
        parts.push(format!("add {}", pending.added));
    }
    let last = parts.pop().expect("deletes");
    let text = match parts.is_empty() {
        true => last,
        false => format!("{} and {last}", parts.join(", ")),
    };
    let mut text = format!("{text}?");
    text[..1].make_ascii_uppercase();
    Message::question("Submit Changes", text).ask(window, cx, move |answer, window, cx| {
        if answer == Some(0) {
            submit(window, cx);
        }
    });
}

/// Runs the statements in one transaction; none is kept when one fails,
/// or changes no row or more than one where it must change one. `joined`:
/// in the connection's open transaction, back to a savepoint when one
/// fails, and not committed.
pub(crate) fn run_changes(
    conn: &mut Option<Connection>,
    reg: &Registration,
    statements: &[(String, bool)],
    joined: bool,
) -> Result<(), String> {
    session::connect(conn, reg).map_err(|err| error_text(&err.to_string()))?;
    let conn = conn.as_ref().expect("connected above");
    let savepoint = match joined {
        true => conn.savepoint().map(Some),
        false => conn.begin().map(|_| None),
    }
    .map_err(|err| error_text(&err.to_string()))?;
    for (sql, one) in statements {
        let failed = match conn.execute_update(sql) {
            // Not told, as with SET NOCOUNT ON.
            Ok(n) if n == 1 || n < 0 || !one => None,
            Ok(0) => Some(
                "No row was found to change: it may have changed since it was read.".to_owned(),
            ),
            Ok(n) => Some(format!("It would change {n} rows instead of one.")),
            Err(err) => Some(error_text(&err.to_string())),
        };
        if let Some(failed) = failed {
            let _ = match &savepoint {
                Some(point) => conn.rollback_to(point),
                None => conn.rollback(),
            };
            return Err(format!("{failed}\n\n{sql}\n\nNothing was saved."));
        }
    }
    match savepoint {
        Some(_) => Ok(()),
        None => conn.commit().map_err(|err| error_text(&err.to_string())),
    }
}

/// The number `sql` counts, unless `stop` stops it first.
pub(crate) fn count_rows(conn: &Connection, sql: &str, stop: &AtomicBool) -> Result<u64, String> {
    let results = conn
        .execute_stoppable(sql, Some(1), |_| {}, stop)
        .map_err(|err| error_text(&err.to_string()))?;
    results
        .into_iter()
        .find_map(|result| match result {
            StatementResult::Rows(table) => table.rows.into_iter().next()?.into_iter().next()?,
            _ => None,
        })
        .and_then(|count| count.trim().parse().ok())
        .ok_or_else(|| "The count gave no number.".to_owned())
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
