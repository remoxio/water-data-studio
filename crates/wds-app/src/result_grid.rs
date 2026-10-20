//! One result set in a DataTable. The table numbers the rows.

use gpui_kit::component::input::Copy;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, TableDelegate, TableSelection, TableState};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use wds_jdbc::ResultTable;

use crate::icons::AppIcon;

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

pub struct ResultGrid {
    table: ResultTable,
}

impl ResultGrid {
    pub fn new(table: ResultTable) -> Self {
        Self { table }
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

    fn numeric(&self, col: usize) -> bool {
        NUMERIC.contains(&self.table.columns[col].type_name.as_str())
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
        px((widest as f32 * 7.5 + 24.).clamp(60., 360.))
    }
}

/// The selected cells, a row or a column as tab-separated lines.
pub fn selected_text(grid: &TableState<ResultGrid>, cx: &App) -> Option<String> {
    let delegate = grid.delegate();
    let (rows, cols) = match grid.selection() {
        TableSelection::Row(row) => (row..row + 1, 0..delegate.columns_count(cx)),
        TableSelection::Column(col) => (0..delegate.rows_count(cx), col..col + 1),
        TableSelection::Cell(..) => grid.selected_range()?,
        TableSelection::None => return None,
    };
    let lines: Vec<String> = rows
        .map(|row| {
            cols.clone()
                .map(|col| delegate.cell_text(row, col, cx))
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect();
    Some(lines.join("\n"))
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

    fn rows_count(&self, _: &App) -> usize {
        self.table.rows.len()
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
        match self.value(row_ix, col_ix) {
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
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.value(row_ix, col_ix).unwrap_or_default().to_owned()
    }
}
