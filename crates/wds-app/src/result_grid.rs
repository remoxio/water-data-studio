//! One result set in a DataTable. The table numbers the rows; a filter
//! shows those with a value that has its text.

use gpui_kit::component::input::{Copy, SelectAll};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, TableDelegate, TableSelection, TableState};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use wds_jdbc::ResultTable;

use crate::icons::AppIcon;
use crate::menus::{CopyWithHeaders, ViewValue};
use crate::value_viewer;

const NUMERIC: &[&str] = &[
    "int2",
    "int4",
    "int8",
    "serial",
    "bigserial",
    "smallserial",
    "numeric",
    "decimal",
    "float4",
    "float8",
    "oid",
];

/// By the JDBC type, as every driver gives it, or PostgreSQL's name.
pub(crate) fn is_numeric(column: &wds_jdbc::Column) -> bool {
    // TINYINT, SMALLINT, INTEGER, BIGINT, FLOAT, REAL, DOUBLE, NUMERIC,
    // DECIMAL.
    matches!(column.sql_type, -6 | 5 | 4 | -5 | 6 | 7 | 8 | 2 | 3)
        || NUMERIC.contains(&column.type_name.as_str())
}

pub struct ResultGrid {
    table: ResultTable,
    /// The rows the filter lets through, by their place in the table.
    shown: Vec<usize>,
    /// The last column takes the room left, as a record's values.
    wide_last: bool,
}

impl ResultGrid {
    pub fn new(table: ResultTable) -> Self {
        let shown = (0..table.rows.len()).collect();
        Self {
            table,
            shown,
            wide_last: false,
        }
    }

    /// Record `record` of the rows `grid` shows, as a column of names and
    /// one of values.
    pub fn record(grid: &ResultGrid, record: Option<usize>) -> Self {
        let column = |name: &str| wds_jdbc::Column {
            name: name.to_owned(),
            type_name: "varchar".to_owned(),
            sql_type: 12,
            auto_increment: false,
            source: Default::default(),
        };
        let rows = grid
            .columns()
            .iter()
            .enumerate()
            .map(|(col, c)| {
                let value = match record {
                    Some(row) => grid.shown_value(row, col).map(str::to_owned),
                    None => Some(String::new()),
                };
                vec![Some(c.name.clone()), value]
            })
            .collect();
        let table = ResultTable {
            columns: vec![column("Name"), column("Value")],
            rows,
            truncated: false,
        };
        Self {
            wide_last: true,
            ..Self::new(table)
        }
    }

    /// Shows the rows with a value containing `filter`, any case; all for
    /// an empty one.
    pub fn set_filter(&mut self, filter: &str) {
        let filter = filter.trim().to_lowercase();
        self.shown = (0..self.table.rows.len())
            .filter(|row| {
                filter.is_empty()
                    || (0..self.table.columns.len()).any(|col| {
                        self.value(*row, col)
                            .is_some_and(|value| value.to_lowercase().contains(&filter))
                    })
            })
            .collect();
    }

    /// The rows shown, and all of them.
    pub fn counts(&self) -> (usize, usize) {
        (self.shown.len(), self.table.rows.len())
    }

    /// The first `limit` rows shown, as a table of their own.
    pub(crate) fn shown_table(&self, limit: usize) -> ResultTable {
        ResultTable {
            columns: self.table.columns.clone(),
            rows: self
                .shown
                .iter()
                .take(limit)
                .map(|row| self.table.rows[*row].clone())
                .collect(),
            truncated: false,
        }
    }

    pub(crate) fn columns(&self) -> &[wds_jdbc::Column] {
        &self.table.columns
    }

    /// A shown row's value.
    pub(crate) fn shown_value(&self, row: usize, col: usize) -> Option<&str> {
        self.value(*self.shown.get(row)?, col)
    }

    fn value(&self, row: usize, col: usize) -> Option<&str> {
        let value = self.table.rows.get(row)?.get(col)?.as_deref()?;
        // PostgreSQL's text form of a boolean.
        Some(match (self.table.columns[col].type_name.as_str(), value) {
            ("bool", "t") => "true",
            ("bool", "f") => "false",
            _ => value,
        })
    }

    /// What a value is called in its viewer: its column, or in a record
    /// its row's name.
    fn title(&self, row: usize, col: usize) -> String {
        match self.wide_last {
            true => self.shown_value(row, 0).unwrap_or_default().to_owned(),
            false => self.table.columns[col].name.clone(),
        }
    }

    pub(crate) fn numeric(&self, col: usize) -> bool {
        is_numeric(&self.table.columns[col])
    }

    /// Wide enough for the header and the first rows.
    fn width(&self, col: usize) -> Pixels {
        let header = self.table.columns[col].name.chars().count();
        let widest = self
            .table
            .rows
            .iter()
            .take(100)
            .filter_map(|row| row[col].as_deref())
            .map(|value| value.chars().count())
            .fold(header, usize::max);
        match self.wide_last && col == self.table.columns.len() - 1 {
            true => px((widest as f32 * 7.5 + 24.).clamp(480., 1600.)),
            false => px((widest as f32 * 7.5 + 24.).clamp(60., 360.)),
        }
    }
}

/// The selected cells, a row or a column as tab-separated lines; the
/// column names first with `headers`.
pub fn selected_text(grid: &TableState<ResultGrid>, headers: bool, cx: &App) -> Option<String> {
    let delegate = grid.delegate();
    let (rows, cols) = match grid.selection() {
        TableSelection::Row(row) => (row..row + 1, 0..delegate.columns_count(cx)),
        TableSelection::Column(col) => (0..delegate.rows_count(cx), col..col + 1),
        TableSelection::Cell(..) => grid.selected_range()?,
        TableSelection::None => return None,
    };
    let names = headers.then(|| {
        cols.clone()
            .map(|col| delegate.table.columns[col].name.clone())
            .collect::<Vec<_>>()
            .join("\t")
    });
    let lines: Vec<String> = names
        .into_iter()
        .chain(rows.map(|row| {
            cols.clone()
                .map(|col| delegate.cell_text(row, col, cx))
                .collect::<Vec<_>>()
                .join("\t")
        }))
        .collect();
    Some(lines.join("\n"))
}

/// Opens the selected cell's value in a viewer.
pub fn view_value(grid: &Entity<TableState<ResultGrid>>, window: &mut Window, cx: &mut App) {
    let state = grid.read(cx);
    let Some((rows, cols)) = state.selected_range() else {
        return;
    };
    let (row, col) = (rows.start, cols.start);
    let delegate = state.delegate();
    let Some(value) = delegate.shown_value(row, col).map(str::to_owned) else {
        return;
    };
    let title = delegate.title(row, col);
    let type_name = delegate.table.columns[col].type_name.clone();
    value_viewer::open(title, &type_name, value, window, cx);
}

/// Selects every cell.
pub fn select_all(grid: &mut TableState<ResultGrid>, cx: &mut Context<TableState<ResultGrid>>) {
    let rows = grid.delegate().rows_count(cx);
    let cols = grid.delegate().columns_count(cx);
    if rows > 0 && cols > 0 {
        grid.set_selected_range((0, 0), (rows - 1, cols - 1), cx);
    }
}

impl TableDelegate for ResultGrid {
    fn columns_count(&self, _: &App) -> usize {
        self.table.columns.len()
    }

    /// No rows: the header alone, not GPUI Kit's picture of an empty tray.
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.shown.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &self.table.columns[col_ix];
        let header =
            Column::new(format!("col{col_ix}"), column.name.clone()).width(self.width(col_ix));
        if self.numeric(col_ix) {
            header.text_right()
        } else {
            header
        }
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let cell = h_flex().w_full().overflow_hidden().whitespace_nowrap();
        let cell = if self.numeric(col_ix) {
            cell.justify_end()
        } else {
            cell
        };
        // A double click opens JSON, XML and pictures.
        let cell = cell.id(("value", col_ix)).on_click(cx.listener(
            move |grid, event: &ClickEvent, window, cx| {
                let delegate = grid.delegate();
                let col = match delegate.wide_last {
                    true => delegate.table.columns.len() - 1,
                    false => col_ix,
                };
                let Some(value) = delegate.shown_value(row_ix, col) else {
                    return;
                };
                let type_name = &delegate.table.columns[col].type_name;
                if event.click_count() == 2 && value_viewer::opens(type_name, value) {
                    let (title, type_name, value) = (
                        delegate.title(row_ix, col),
                        type_name.clone(),
                        value.to_owned(),
                    );
                    value_viewer::open(title, &type_name, value, window, cx);
                }
            },
        ));
        match self.shown_value(row_ix, col_ix) {
            Some(value) => cell.text_ellipsis().child(value.replace('\n', " ")),
            None => cell.text_color(muted).child("NULL"),
        }
    }

    fn context_menu(
        &mut self,
        _: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        menu.menu_with_icon("Copy", AppIcon::Copy, Box::new(Copy))
            .menu("Copy with Headers", Box::new(CopyWithHeaders))
            .menu_with_icon("Select All", AppIcon::SelectAll, Box::new(SelectAll))
            .separator()
            .menu("View Value…", Box::new(ViewValue))
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.shown_value(row_ix, col_ix)
            .unwrap_or_default()
            .to_owned()
    }
}
