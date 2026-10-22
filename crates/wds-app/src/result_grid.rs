//! One result set in a DataTable. The table numbers the rows; a filter
//! shows those with a value that has its text.

use std::path::Path;

use gpui_kit::component::input::{Copy, SelectAll};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, TableDelegate, TableSelection, TableState};
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::*;
use wds_jdbc::ResultTable;

use crate::icons::AppIcon;
use crate::menus::CopyWithHeaders;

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
    /// The rows the filter lets through, by their place in the table.
    shown: Vec<usize>,
}

impl ResultGrid {
    pub fn new(table: ResultTable) -> Self {
        let shown = (0..table.rows.len()).collect();
        Self { table, shown }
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

    /// A shown row's value.
    fn shown_value(&self, row: usize, col: usize) -> Option<&str> {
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

    /// By the JDBC type, as every driver gives it, or PostgreSQL's name.
    fn numeric(&self, col: usize) -> bool {
        let column = &self.table.columns[col];
        // TINYINT, SMALLINT, INTEGER, BIGINT, FLOAT, REAL, DOUBLE, NUMERIC,
        // DECIMAL.
        matches!(column.sql_type, -6 | 5 | 4 | -5 | 6 | 7 | 8 | 2 | 3)
            || NUMERIC.contains(&column.type_name.as_str())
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

/// The rows shown as CSV: the column names, then the rows; a value with a
/// comma, a quote or a line break quoted, an empty one for NULL.
pub fn csv(grid: &ResultGrid) -> String {
    let field = |value: &str| {
        if value.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_owned()
        }
    };
    let columns = 0..grid.table.columns.len();
    let header: Vec<String> = grid.table.columns.iter().map(|c| field(&c.name)).collect();
    let mut text = header.join(",");
    text.push_str("\r\n");
    for row in 0..grid.shown.len() {
        let values: Vec<String> = columns
            .clone()
            .map(|col| field(grid.shown_value(row, col).unwrap_or_default()))
            .collect();
        text.push_str(&values.join(","));
        text.push_str("\r\n");
    }
    text
}

/// The rows shown as JSON: an array of an object a row, its values by
/// column name; numbers of numeric columns as numbers, NULL as null.
pub fn json(grid: &ResultGrid) -> String {
    use serde_json::{Map, Value};
    let rows: Vec<Value> = (0..grid.shown.len())
        .map(|row| {
            let mut object = Map::new();
            for (col, column) in grid.table.columns.iter().enumerate() {
                let value = match grid.shown_value(row, col) {
                    None => Value::Null,
                    Some(text) if grid.numeric(col) => match text.parse::<serde_json::Number>() {
                        Ok(number) => Value::Number(number),
                        Err(_) => Value::String(text.to_owned()),
                    },
                    Some(text) => Value::String(text.to_owned()),
                };
                object.insert(column.name.clone(), value);
            }
            Value::Object(object)
        })
        .collect();
    serde_json::to_string_pretty(&Value::Array(rows)).unwrap_or_default()
}

/// The rows shown as XML: a `row` element a row, a `value` element a
/// value with its column's name; NULL marked as such.
pub fn xml(grid: &ResultGrid) -> String {
    // XML 1.0 takes no control characters but tab and line breaks.
    let escape = |text: &str| -> String {
        text.chars()
            .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
            .map(|c| match c {
                '&' => "&amp;".to_owned(),
                '<' => "&lt;".to_owned(),
                '>' => "&gt;".to_owned(),
                '"' => "&quot;".to_owned(),
                c => c.to_string(),
            })
            .collect()
    };
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rows>\n");
    for row in 0..grid.shown.len() {
        out.push_str("  <row>\n");
        for (col, column) in grid.table.columns.iter().enumerate() {
            let name = escape(&column.name);
            match grid.shown_value(row, col) {
                Some(value) => out.push_str(&format!(
                    "    <value column=\"{name}\">{}</value>\n",
                    escape(value)
                )),
                None => out.push_str(&format!("    <value column=\"{name}\" null=\"true\"/>\n")),
            }
        }
        out.push_str("  </row>\n");
    }
    out.push_str("</rows>\n");
    out
}

/// The rows shown as an Excel workbook at `path`: the column names in bold,
/// numbers of numeric columns as numbers, NULL as an empty cell.
pub fn write_xlsx(grid: &ResultGrid, path: &Path) -> Result<(), String> {
    use rust_xlsxwriter::{Format, Workbook};
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    let bold = Format::new().set_bold();
    let failed = |err: rust_xlsxwriter::XlsxError| err.to_string();
    for (col, column) in grid.table.columns.iter().enumerate() {
        sheet
            .write_string_with_format(0, col as u16, &column.name, &bold)
            .map_err(failed)?;
    }
    for row in 0..grid.shown.len() {
        for col in 0..grid.table.columns.len() {
            let Some(value) = grid.shown_value(row, col) else {
                continue;
            };
            let (at_row, at_col) = (row as u32 + 1, col as u16);
            match value.parse::<f64>() {
                Ok(number) if grid.numeric(col) => sheet.write_number(at_row, at_col, number),
                _ => sheet.write_string(at_row, at_col, value),
            }
            .map_err(failed)?;
        }
    }
    sheet.set_freeze_panes(1, 0).map_err(failed)?;
    workbook.save(path).map_err(failed)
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
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.shown_value(row_ix, col_ix)
            .unwrap_or_default()
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use wds_jdbc::{Column, ResultTable};

    use super::{ResultGrid, csv, json, xml};

    fn grid() -> ResultGrid {
        let column = |name: &str| Column {
            name: name.into(),
            ..Column::default()
        };
        ResultGrid::new(ResultTable {
            columns: vec![column("name"), column("note")],
            rows: vec![
                vec![Some("Duna".into()), Some("long, \"blue\"".into())],
                vec![Some("Tisza".into()), None],
            ],
            truncated: false,
        })
    }

    #[test]
    fn csv_quotes_what_needs_it() {
        assert_eq!(
            csv(&grid()),
            "name,note\r\nDuna,\"long, \"\"blue\"\"\"\r\nTisza,\r\n"
        );
    }

    #[test]
    fn xml_has_an_element_a_row() {
        let text = xml(&grid());
        assert!(text.contains("<value column=\"note\">long, &quot;blue&quot;</value>"));
        assert!(text.contains("<value column=\"note\" null=\"true\"/>"));
        assert_eq!(text.matches("<row>").count(), 2);
    }

    #[test]
    fn json_has_an_object_a_row() {
        let rows: serde_json::Value = serde_json::from_str(&json(&grid())).expect("JSON");
        assert_eq!(rows[0]["note"], "long, \"blue\"");
        assert_eq!(rows[1]["name"], "Tisza");
        assert!(rows[1]["note"].is_null());
    }

    #[test]
    fn the_filter_keeps_rows_with_its_text() {
        let mut grid = grid();
        grid.set_filter("BLUE");
        assert_eq!(grid.counts(), (1, 2));
        assert_eq!(csv(&grid), "name,note\r\nDuna,\"long, \"\"blue\"\"\"\r\n");
        grid.set_filter(" ");
        assert_eq!(grid.counts(), (2, 2));
    }
}
