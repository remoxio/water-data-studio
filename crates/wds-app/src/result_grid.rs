//! One result set in a DataTable. The table numbers the rows; a filter
//! shows those with a value that has its text, and filters by a column's
//! values keep or leave out rows. A column sorts the rows shown. A large
//! value shows as a placeholder with a button that reads it. Given an
//! editor, its values can be changed, rows added and removed, till the
//! changes are submitted.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Copy, Escape, Input, InputState, SelectAll};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableSelection, TableState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::*;
use wds_catalog::table_data::{Cell, RowChange};
use wds_jdbc::ResultTable;

use crate::icons::AppIcon;
use crate::large_values::Summary;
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

/// Reads a large value and opens it: by its row in the table, and its
/// column.
pub type OpenValue = Rc<dyn Fn(usize, usize, &mut Window, &mut App)>;

/// Told once a column sorted the rows: by which, and how; `None` as read.
pub type Sorted = Rc<dyn Fn(Option<(usize, ColumnSort)>, &mut Window, &mut App)>;

/// Asked for more rows as the grid nears its last.
pub type LoadMore = Rc<dyn Fn(&mut Window, &mut App)>;

/// Keeps the rows with the value of a shown row's cell, or those without it.
#[derive(Action, Clone, PartialEq)]
#[action(namespace = wds, no_json)]
pub struct FilterByValue {
    pub row: usize,
    pub col: usize,
    pub only: bool,
}

actions!(
    wds,
    [
        ClearFilters,
        EditCell,
        SetNull,
        AddRow,
        RemoveRows,
        RevertRows
    ]
);

/// Changes to the rows not submitted yet, and what may change.
#[derive(Default)]
pub struct Edits {
    /// By column: its values may be changed, and its name in the table.
    writable: Vec<bool>,
    names: Vec<String>,
    /// New values, by row and column in the table.
    values: HashMap<(usize, usize), Option<String>>,
    deleted: BTreeSet<usize>,
    /// Rows added after those read, each shown after a row; deleted ones
    /// are dropped.
    added: BTreeMap<usize, usize>,
    /// The cell being edited, by row and column in the table, with the
    /// text it started with.
    editing: Option<(usize, usize, String)>,
    /// Rows submitted: those added, as the server made them, and those
    /// deleted.
    saved: BTreeSet<usize>,
    gone: BTreeSet<usize>,
}

/// The changes not submitted: rows added, changed and deleted.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Pending {
    pub added: usize,
    pub changed: usize,
    pub deleted: usize,
}

impl Pending {
    pub fn any(&self) -> bool {
        *self != Self::default()
    }

    /// "1 added, 2 changed, 3 to delete".
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        if self.added > 0 {
            parts.push(format!("{} added", self.added));
        }
        if self.changed > 0 {
            parts.push(format!("{} changed", self.changed));
        }
        if self.deleted > 0 {
            parts.push(format!("{} to delete", self.deleted));
        }
        parts.join(", ")
    }
}

/// Typed empty, a value of these types is an empty text; of others NULL.
fn texty(column: &wds_jdbc::Column) -> bool {
    // CHAR, VARCHAR, LONGVARCHAR, NCHAR, NVARCHAR, LONGNVARCHAR, CLOB, NCLOB.
    matches!(column.sql_type, 1 | 12 | -1 | -15 | -9 | -16 | 2005 | 2011)
}

/// Rows kept by their value in a column: those with one of `values`, or
/// with none of them. `None` is NULL.
#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub col: usize,
    pub only: bool,
    pub values: Vec<Option<String>>,
}

/// What a sorted column's value is compared by.
enum Key<'a> {
    Number(f64, &'a str),
    Text(String, &'a str),
}

impl Key<'_> {
    fn order(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Key::Number(a, x), Key::Number(b, y)) => a.total_cmp(b).then_with(|| x.cmp(y)),
            (Key::Number(..), Key::Text(..)) => Ordering::Less,
            (Key::Text(..), Key::Number(..)) => Ordering::Greater,
            (Key::Text(a, x), Key::Text(b, y)) => a.cmp(b).then_with(|| x.cmp(y)),
        }
    }
}

pub struct ResultGrid {
    table: ResultTable,
    /// The rows the filters let through, in the order shown, by their place
    /// in the table.
    shown: Vec<usize>,
    /// The rows with a value containing it, any case.
    search: String,
    filters: Vec<Filter>,
    /// The column the rows are sorted by.
    sort: Option<(usize, ColumnSort)>,
    /// The server sorts them, reading the rows again.
    server_sorted: bool,
    /// Its cells' menu has filters.
    filterable: bool,
    /// The last column takes the room left, as a record's values.
    wide_last: bool,
    /// The values shown as placeholders, by row and column in the table.
    large: HashMap<(usize, usize), Summary>,
    open: Option<OpenValue>,
    sorted: Option<Sorted>,
    /// Reads the rows after the table's, when it was cut off.
    more: Option<LoadMore>,
    edits: Option<Edits>,
    read_only: Option<SharedString>,
    /// Where a value is edited, in its cell.
    editor: Option<Entity<InputState>>,
}

impl ResultGrid {
    /// Summed up values show as placeholders; short binary ones whole.
    pub fn new(mut table: ResultTable) -> Self {
        let mut large = HashMap::new();
        summarize(&mut table, 0, &mut large);
        let shown = (0..table.rows.len()).collect();
        Self {
            table,
            shown,
            search: String::new(),
            filters: Vec::new(),
            sort: None,
            server_sorted: false,
            filterable: false,
            wide_last: false,
            large,
            open: None,
            sorted: None,
            more: None,
            edits: None,
            read_only: None,
            editor: None,
        }
    }

    /// Shows `table`'s rows in place of its own, without the changes to
    /// them.
    pub fn set_rows(&mut self, mut table: ResultTable) {
        self.large.clear();
        summarize(&mut table, 0, &mut self.large);
        self.table = table;
        if let Some(edits) = &mut self.edits {
            edits.values.clear();
            edits.deleted.clear();
            edits.added.clear();
            edits.editing = None;
        }
        self.show();
    }

    /// Adds the rows read after its own; `more` tells whether there are
    /// more still.
    pub fn append(&mut self, mut more: ResultTable) {
        summarize(&mut more, self.table.rows.len(), &mut self.large);
        self.table.rows.append(&mut more.rows);
        self.table.truncated = more.truncated;
        self.show();
    }

    /// Its values can be changed, in `editor`, once columns are writable.
    pub fn set_editor(&mut self, editor: Entity<InputState>) {
        self.edits = Some(Edits::default());
        self.editor = Some(editor);
    }

    /// By column: its values may be changed, and its name in the table.
    pub fn set_writable(&mut self, writable: Vec<bool>, names: Vec<String>) {
        if let Some(edits) = &mut self.edits {
            edits.writable = writable;
            edits.names = names;
        }
    }

    /// Why its values cannot be changed, told in a cell's menu.
    pub fn set_read_only(&mut self, why: impl Into<SharedString>) {
        self.read_only = Some(why.into());
    }

    /// Any value may be changed.
    pub fn editable(&self) -> bool {
        self.edits
            .as_ref()
            .is_some_and(|edits| edits.writable.iter().any(|w| *w))
    }

    fn writable(&self, row: usize, col: usize) -> bool {
        self.edits.as_ref().is_some_and(|edits| {
            edits.writable.get(col).copied().unwrap_or_default()
                && !edits.deleted.contains(&row)
                && !edits.saved.contains(&row)
                && !self.large.contains_key(&(row, col))
        })
    }

    pub fn first_writable(&self) -> Option<usize> {
        self.edits.as_ref()?.writable.iter().position(|w| *w)
    }

    /// The rows read from the server, not those added.
    pub fn read_rows(&self) -> usize {
        self.table.rows.len() - self.edits.as_ref().map_or(0, |edits| edits.added.len())
    }

    pub fn pending(&self) -> Pending {
        let Some(edits) = &self.edits else {
            return Pending::default();
        };
        let changed: BTreeSet<usize> = edits
            .values
            .keys()
            .map(|(row, _)| *row)
            .filter(|row| !edits.added.contains_key(row) && !edits.deleted.contains(row))
            .collect();
        Pending {
            added: edits
                .added
                .keys()
                .filter(|row| !edits.deleted.contains(row))
                .count(),
            changed: changed.len(),
            deleted: edits
                .deleted
                .iter()
                .filter(|row| !edits.added.contains_key(row))
                .count(),
        }
    }

    /// Edits a shown row's value in its cell; not a large one, nor one
    /// over more lines.
    pub fn start_edit(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(row) = self.table_row(row) else {
            return;
        };
        let text = self.value(row, col).unwrap_or_default().to_owned();
        if !self.writable(row, col) || text.contains('\n') {
            return;
        }
        let (Some(edits), Some(editor)) = (&mut self.edits, &self.editor) else {
            return;
        };
        if edits.editing.is_some() {
            return;
        }
        edits.editing = Some((row, col, text.clone()));
        editor.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    /// Ends editing a cell, keeping the value typed with `keep`. Typed
    /// empty, a text is empty, any other value NULL.
    pub fn finish_edit(&mut self, keep: bool, cx: &mut Context<TableState<Self>>) {
        let Some((row, col, text)) = self.edits.as_mut().and_then(|edits| edits.editing.take())
        else {
            return;
        };
        let typed = self
            .editor
            .as_ref()
            .map(|editor| editor.read(cx).value().to_string());
        if keep && let Some(typed) = typed.filter(|typed| *typed != text) {
            let value = match typed.is_empty() && !texty(&self.table.columns[col]) {
                true => None,
                false => Some(typed),
            };
            self.set_value(row, col, value);
        }
        cx.notify();
    }

    /// A value of row `row` in the table, as changed; the same as read
    /// drops the change.
    fn set_value(&mut self, row: usize, col: usize, value: Option<String>) {
        let read = self.table.rows[row][col].clone();
        let Some(edits) = &mut self.edits else {
            return;
        };
        if !edits.added.contains_key(&row) && value == read {
            edits.values.remove(&(row, col));
        } else {
            edits.values.insert((row, col), value);
        }
    }

    /// The selected cells' rows and columns in the table.
    fn selected_cells(state: &TableState<Self>, cx: &App) -> Vec<(usize, usize)> {
        let grid = state.delegate();
        let (rows, cols) = match state.selection() {
            TableSelection::Row(row) => (row..row + 1, 0..grid.columns_count(cx)),
            TableSelection::Cell(..) => match state.selected_range() {
                Some(range) => range,
                None => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        rows.filter_map(|row| grid.table_row(row))
            .flat_map(|row| cols.clone().map(move |col| (row, col)))
            .collect()
    }

    /// Edits the selected cell.
    pub fn edit_selected(
        state: &mut TableState<Self>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if let Some((rows, cols)) = state.selected_range() {
            state
                .delegate_mut()
                .start_edit(rows.start, cols.start, window, cx);
        }
    }

    /// Adds a row after the selected one, else after the last, and edits
    /// its first value.
    pub fn add_row_after_selection(
        state: &mut TableState<Self>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(col) = state.delegate().first_writable() else {
            return;
        };
        let after = state.selected_range().map(|(rows, _)| rows.end - 1);
        let Some(row) = state.delegate_mut().add_row(after) else {
            return;
        };
        state.scroll_to_row(row, cx);
        state.set_selected_range((row, col), (row, col), cx);
        state.delegate_mut().start_edit(row, col, window, cx);
    }

    /// The selected cells that may change become NULL.
    pub fn set_null(state: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        let cells = Self::selected_cells(state, cx);
        let grid = state.delegate_mut();
        for (row, col) in cells {
            if grid.writable(row, col) {
                grid.set_value(row, col, None);
            }
        }
        cx.notify();
    }

    /// Adds an empty row after shown row `after`, else after the last
    /// shown; its place among those shown.
    pub fn add_row(&mut self, after: Option<usize>) -> Option<usize> {
        let row = self.table.rows.len();
        let after = after.or(self.shown.len().checked_sub(1));
        let after = after.and_then(|after| self.table_row(after)).unwrap_or(row);
        self.edits.as_mut()?.added.insert(row, after);
        self.table.rows.push(vec![None; self.table.columns.len()]);
        self.show();
        self.shown.iter().position(|shown| *shown == row)
    }

    /// The selected rows are deleted on submit; those added are dropped.
    pub fn remove_rows(state: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        let rows: BTreeSet<usize> = Self::selected_cells(state, cx)
            .into_iter()
            .map(|(row, _)| row)
            .collect();
        let grid = state.delegate_mut();
        let Some(edits) = &mut grid.edits else {
            return;
        };
        if edits
            .editing
            .as_ref()
            .is_some_and(|(row, ..)| rows.contains(row))
        {
            edits.editing = None;
        }
        edits.deleted.extend(rows);
        grid.show();
        state.clear_selection(cx);
        cx.notify();
    }

    /// The selected rows as read again; those added are dropped.
    pub fn revert_rows(state: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        let rows: BTreeSet<usize> = Self::selected_cells(state, cx)
            .into_iter()
            .map(|(row, _)| row)
            .collect();
        state.delegate_mut().revert(Some(&rows));
        state.clear_selection(cx);
        cx.notify();
    }

    /// Drops the changes to `rows`, or to every row.
    pub fn revert(&mut self, rows: Option<&BTreeSet<usize>>) {
        let Some(edits) = &mut self.edits else {
            return;
        };
        let reverted = |row: &usize| rows.is_none_or(|rows| rows.contains(row));
        edits.values.retain(|(row, _), _| !reverted(row));
        let added: Vec<usize> = edits.added.keys().copied().filter(reverted).collect();
        edits.deleted.retain(|row| !reverted(row));
        edits.deleted.extend(added);
        edits.editing = None;
        self.show();
    }

    /// The changes as rows to delete, change and add, each found by the
    /// values read of the columns `key`; a row added with no values is
    /// left out.
    pub fn row_changes(&self, key: &[usize]) -> Vec<RowChange<'_>> {
        let Some(edits) = &self.edits else {
            return Vec::new();
        };
        fn cell<'a>(
            columns: &'a [wds_jdbc::Column],
            names: &'a [String],
            col: usize,
            value: Option<&'a str>,
        ) -> Cell<'a> {
            let name = names.get(col).unwrap_or(&columns[col].name);
            (name.as_str(), columns[col].sql_type, value)
        }
        let (columns, names) = (&self.table.columns, &edits.names);
        let key_of = |row: usize| -> Vec<Cell<'_>> {
            key.iter()
                .map(|&col| cell(columns, names, col, self.table.rows[row][col].as_deref()))
                .collect()
        };
        let values_of = |row: usize| -> Vec<Cell<'_>> {
            (0..self.table.columns.len())
                .filter_map(|col| {
                    let value = edits.values.get(&(row, col))?;
                    Some(cell(columns, names, col, value.as_deref()))
                })
                .collect()
        };
        let deletes = edits
            .deleted
            .iter()
            .filter(|row| !edits.added.contains_key(row))
            .map(|&row| RowChange::Delete { key: key_of(row) });
        let changed: BTreeSet<usize> = edits.values.keys().map(|(row, _)| *row).collect();
        let updates = changed
            .into_iter()
            .filter(|row| !edits.added.contains_key(row) && !edits.deleted.contains(row))
            .map(|row| RowChange::Update {
                key: key_of(row),
                set: values_of(row),
            });
        let inserts = edits
            .added
            .keys()
            .filter(|row| !edits.deleted.contains(row))
            .map(|&row| values_of(row))
            .filter(|values| !values.is_empty())
            .map(RowChange::Insert);
        deletes.chain(updates).chain(inserts).collect()
    }

    /// The changes as submitted: values kept, rows deleted gone, rows added
    /// read only, with the values not given as the server made them.
    pub fn accept(&mut self) {
        let Some(edits) = &mut self.edits else {
            return;
        };
        for ((row, col), value) in edits.values.drain() {
            self.table.rows[row][col] = value;
        }
        let added: Vec<usize> = edits.added.keys().copied().collect();
        edits.added.clear();
        for row in added {
            match edits.deleted.contains(&row) {
                true => edits.gone.insert(row),
                false => edits.saved.insert(row),
            };
        }
        edits.gone.append(&mut edits.deleted);
        edits.editing = None;
        self.show();
    }

    pub fn set_server_sorted(&mut self) {
        self.server_sorted = true;
    }

    pub fn set_load_more(&mut self, more: LoadMore) {
        self.more = Some(more);
    }

    /// No more rows are read, though there are more.
    pub fn stop_loading(&mut self) {
        self.more = None;
    }

    pub fn set_filterable(&mut self) {
        self.filterable = true;
    }

    pub fn set_sorted(&mut self, sorted: Sorted) {
        self.sorted = Some(sorted);
    }

    pub fn table(&self) -> &ResultTable {
        &self.table
    }

    pub fn set_open(&mut self, open: OpenValue) {
        self.open = Some(open);
    }

    pub fn take_open(&mut self) -> Option<OpenValue> {
        self.open.take()
    }

    /// A shown row's place in the table.
    pub fn table_row(&self, row: usize) -> Option<usize> {
        self.shown.get(row).copied()
    }

    /// The summary of a value shown as a placeholder, by its place in the
    /// table.
    pub fn large(&self, row: usize, col: usize) -> Option<&Summary> {
        self.large.get(&(row, col))
    }

    /// What opens a shown row's large value; `None` when it is not one.
    fn opener(&self, row: usize, col: usize) -> Option<impl FnOnce(&mut Window, &mut App) + use<>> {
        let row = self.table_row(row)?;
        let open = self.open.clone()?;
        self.large
            .contains_key(&(row, col))
            .then_some(move |window: &mut Window, cx: &mut App| open(row, col, window, cx))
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
            summarized: false,
        };
        let large = record
            .and_then(|row| grid.table_row(row))
            .map(|row| {
                (0..grid.table.columns.len())
                    .filter_map(|col| Some(((col, 1), grid.large(row, col)?.clone())))
                    .collect()
            })
            .unwrap_or_default();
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
            large,
            ..Self::new(table)
        }
    }

    /// Shows the rows with a value containing `filter`, any case; all for
    /// an empty one.
    pub fn set_filter(&mut self, filter: &str) {
        self.search = filter.trim().to_lowercase();
        self.show();
    }

    pub fn filters(&self) -> &[Filter] {
        &self.filters
    }

    /// Keeps the rows with `value` in column `col`, or with `only` false
    /// those without it; with the column's other values kept or left out
    /// the same way.
    pub fn filter_by(&mut self, col: usize, value: Option<String>, only: bool) {
        match self.filters.iter_mut().find(|filter| filter.col == col) {
            Some(filter) if filter.only == only => {
                if !filter.values.contains(&value) {
                    filter.values.push(value);
                }
            }
            Some(filter) => {
                filter.only = only;
                filter.values = vec![value];
            }
            None => self.filters.push(Filter {
                col,
                only,
                values: vec![value],
            }),
        }
        self.show();
    }

    pub fn remove_filter(&mut self, ix: usize) {
        if ix < self.filters.len() {
            self.filters.remove(ix);
            self.show();
        }
    }

    pub fn clear_filters(&mut self) {
        self.filters.clear();
        self.show();
    }

    /// The rows the filters let through, sorted.
    fn show(&mut self) {
        let added = |row: &usize| {
            self.edits
                .as_ref()
                .is_some_and(|e| e.added.contains_key(row))
        };
        let gone = |row: &usize| self.edits.as_ref().is_some_and(|e| e.gone.contains(row));
        let mut shown: Vec<usize> = (0..self.table.rows.len())
            .filter(|row| !added(row) && !gone(row))
            .filter(|row| self.searched(*row) && self.filters.iter().all(|f| self.kept(*row, f)))
            .collect();
        if let Some((col, sort)) = self.sort.filter(|_| !self.server_sorted) {
            let descending = sort == ColumnSort::Descending;
            let mut keyed: Vec<_> = shown
                .iter()
                .map(|row| (self.key(*row, col), *row))
                .collect();
            // NULLs last either way.
            keyed.sort_by(|(a, _), (b, _)| match (a, b) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) if descending => b.order(a),
                (Some(a), Some(b)) => a.order(b),
            });
            shown = keyed.into_iter().map(|(_, row)| row).collect();
        }
        // Rows added follow theirs, the others' last; but those dropped.
        if let Some(edits) = &self.edits {
            for (&row, after) in &edits.added {
                if edits.deleted.contains(&row) {
                    continue;
                }
                let at = shown.iter().position(|shown| shown == after);
                shown.insert(at.map_or(shown.len(), |at| at + 1), row);
            }
        }
        self.shown = shown;
    }

    fn searched(&self, row: usize) -> bool {
        self.search.is_empty()
            || (0..self.table.columns.len()).any(|col| {
                self.value(row, col)
                    .is_some_and(|value| value.to_lowercase().contains(&self.search))
            })
    }

    fn kept(&self, row: usize, filter: &Filter) -> bool {
        let value = self.value(row, filter.col);
        filter.values.iter().any(|kept| kept.as_deref() == value) == filter.only
    }

    fn key(&self, row: usize, col: usize) -> Option<Key<'_>> {
        let value = self.value(row, col)?;
        let number = match self.numeric(col) {
            true => value.trim().parse::<f64>().ok(),
            false => None,
        };
        Some(match number {
            Some(number) => Key::Number(number, value),
            None => Key::Text(value.to_lowercase(), value),
        })
    }

    /// Sorts the rows shown by column `col`; as read with `Default`.
    pub fn set_sort(&mut self, col: usize, sort: ColumnSort) {
        self.sort = (sort != ColumnSort::Default).then_some((col, sort));
        self.show();
    }

    /// Only the rows read are sorted, when there are more.
    pub fn sorted_partly(&self) -> bool {
        self.sort.is_some() && self.table.truncated && !self.server_sorted
    }

    /// A filter as SQL would say it, its values cut short.
    pub fn condition(&self, filter: &Filter) -> String {
        let name = &self.table.columns[filter.col].name;
        let literal = |value: &str| {
            let short: String = match value.chars().count() > 30 {
                true => value.chars().take(30).chain(['…']).collect(),
                false => value.to_owned(),
            };
            match self.numeric(filter.col) {
                true => short,
                false => format!("'{}'", short.replace('\'', "''")),
            }
        };
        let values: Vec<String> = filter.values.iter().flatten().map(|v| literal(v)).collect();
        let mut parts = Vec::new();
        match (values.len(), filter.only) {
            (0, _) => {}
            (1, true) => parts.push(format!("{name} = {}", values[0])),
            (1, false) => parts.push(format!("{name} <> {}", values[0])),
            (_, true) => parts.push(format!("{name} in ({})", values.join(", "))),
            (_, false) => parts.push(format!("{name} not in ({})", values.join(", "))),
        }
        if filter.values.contains(&None) {
            parts.push(match filter.only {
                true => format!("{name} is NULL"),
                false => format!("{name} is not NULL"),
            });
        }
        parts.join(if filter.only { " or " } else { " and " })
    }

    /// The rows shown, and all of them.
    pub fn counts(&self) -> (usize, usize) {
        (self.shown.len(), self.table.rows.len())
    }

    /// The first `limit` rows shown, as a table of their own.
    /// The rows shown, as changed.
    pub(crate) fn shown_table(&self, limit: usize) -> ResultTable {
        ResultTable {
            columns: self.table.columns.clone(),
            rows: self
                .shown
                .iter()
                .take(limit)
                .map(|&row| {
                    (0..self.table.columns.len())
                        .map(|col| self.value(row, col).map(str::to_owned))
                        .collect()
                })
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

    /// As changed, if it is.
    fn value(&self, row: usize, col: usize) -> Option<&str> {
        if let Some(changed) = self.edits.as_ref().and_then(|e| e.values.get(&(row, col))) {
            return changed.as_deref();
        }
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
        // Room for a placeholder's button.
        let button =
            (0..self.table.rows.len().min(100)).any(|row| self.large.contains_key(&(row, col)));
        let width = widest as f32 * 7.5 + if button { 52. } else { 24. };
        // And for the sort button.
        let width = width + if self.wide_last { 0. } else { 18. };
        match self.wide_last && col == self.table.columns.len() - 1 {
            true => px(width.clamp(480., 1600.)),
            false => px(width.clamp(60., 360.)),
        }
    }
}

/// Shows summed up values from row `first` on as placeholders, which
/// `large` keeps; short ones whole.
fn summarize(table: &mut ResultTable, first: usize, large: &mut HashMap<(usize, usize), Summary>) {
    let summarized: Vec<usize> = (0..table.columns.len())
        .filter(|col| table.columns[*col].summarized)
        .collect();
    for (row, values) in table.rows.iter_mut().enumerate() {
        for &col in &summarized {
            let Some(summary) = values[col].as_deref().and_then(Summary::parse) else {
                continue;
            };
            values[col] = Some(match summary.short() {
                Some(short) => short,
                None => {
                    let placeholder = summary.placeholder();
                    large.insert((first + row, col), summary);
                    placeholder
                }
            });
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

/// The selected cells as text, onto the clipboard.
pub fn copy(grid: &Entity<TableState<ResultGrid>>, headers: bool, cx: &mut App) {
    if let Some(text) = selected_text(grid.read(cx), headers, cx) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}

/// Opens the selected cell's value in a viewer.
pub fn view_value(grid: &Entity<TableState<ResultGrid>>, window: &mut Window, cx: &mut App) {
    let state = grid.read(cx);
    let Some((rows, cols)) = state.selected_range() else {
        return;
    };
    let (row, col) = (rows.start, cols.start);
    let delegate = state.delegate();
    if let Some(open) = delegate.opener(row, col) {
        open(window, cx);
        return;
    }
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

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.set_sort(col_ix, sort);
        if let Some(sorted) = self.sorted.clone() {
            sorted(self.sort, window, cx);
        }
    }

    fn has_more(&self, _: &App) -> bool {
        self.more.is_some() && self.table.truncated
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<TableState<Self>>) {
        if let Some(more) = self.more.clone() {
            more(window, cx);
        }
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let column = &self.table.columns[col_ix];
        let header =
            Column::new(format!("col{col_ix}"), column.name.clone()).width(self.width(col_ix));
        let header = match self.sort {
            _ if self.wide_last => header,
            Some((col, sort)) if col == col_ix => header.sort(sort),
            _ => header.sortable(),
        };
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
        let row = self.table_row(row_ix);
        if let (Some(edits), Some(editor)) = (&self.edits, &self.editor)
            && let Some((editing, col, _)) = &edits.editing
            && Some(*editing) == row
            && *col == col_ix
        {
            // The grid's font size and the value where the cell shows it.
            let input = Input::new(editor).small().appearance(false).px_0();
            let input = if self.numeric(col_ix) {
                input.text_right()
            } else {
                input
            };
            return div()
                .w_full()
                .on_action(cx.listener(|grid, _: &Escape, window, cx| {
                    grid.delegate_mut().finish_edit(false, cx);
                    window.focus(&grid.focus_handle(cx), cx);
                }))
                .child(input)
                .into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let changed = row.is_some_and(|row| {
            self.edits
                .as_ref()
                .is_some_and(|edits| edits.values.contains_key(&(row, col_ix)))
        });
        // Its values not given take the server's defaults.
        let added = row.is_some_and(|row| {
            self.edits
                .as_ref()
                .is_some_and(|edits| edits.added.contains_key(&row) || edits.saved.contains(&row))
        });
        let cell = h_flex().w_full().overflow_hidden().whitespace_nowrap();
        let cell = if self.numeric(col_ix) {
            cell.justify_end()
        } else {
            cell
        };
        // A double click opens JSON, XML and pictures.
        // A value that may change is edited instead.
        let cell = cell.id(("value", col_ix)).on_click(cx.listener(
            move |grid, event: &ClickEvent, window, cx| {
                let delegate = grid.delegate();
                let writable = delegate
                    .table_row(row_ix)
                    .is_some_and(|row| delegate.writable(row, col_ix));
                if event.click_count() == 2 && writable {
                    grid.delegate_mut().start_edit(row_ix, col_ix, window, cx);
                    return;
                }
                let col = match delegate.wide_last {
                    true => delegate.table.columns.len() - 1,
                    false => col_ix,
                };
                if event.click_count() == 2
                    && let Some(open) = delegate.opener(row_ix, col)
                {
                    open(window, cx);
                    return;
                }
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
        let large = row.is_some_and(|row| self.large.contains_key(&(row, col_ix)));
        let cell = match self.shown_value(row_ix, col_ix) {
            Some(value) if large => cell
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_color(muted)
                        .child(value.to_owned()),
                )
                .child(
                    Button::new("open-value")
                        .ghost()
                        .xsmall()
                        .label("…")
                        .tooltip("Read the value and open it")
                        .on_click(cx.listener(move |grid, _, window, cx| {
                            if let Some(open) = grid.delegate().opener(row_ix, col_ix) {
                                open(window, cx);
                            }
                        })),
                ),
            Some(value) => cell.text_ellipsis().child(value.replace('\n', " ")),
            None if added && !changed => cell.text_color(muted).child("DEFAULT"),
            None => cell.text_color(muted).child("NULL"),
        };
        cell.into_any_element()
    }

    /// A changed value's cell is tinted.
    fn cell_background(&self, row_ix: usize, col_ix: usize, cx: &App) -> Option<Hsla> {
        let row = self.table_row(row_ix)?;
        self.edits
            .as_ref()?
            .values
            .contains_key(&(row, col_ix))
            .then(|| cx.theme().warning.opacity(0.25))
    }

    /// Rows to delete struck through, rows added tinted.
    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let tr = div().id(("row", row_ix));
        let (Some(edits), Some(row)) = (&self.edits, self.table_row(row_ix)) else {
            return tr;
        };
        let theme = cx.theme();
        if edits.deleted.contains(&row) {
            tr.bg(theme.danger.opacity(0.12))
                .line_through()
                .text_color(theme.muted_foreground)
        } else if edits.added.contains_key(&row) {
            tr.bg(theme.success.opacity(0.12))
        } else {
            tr
        }
    }

    fn context_menu(
        &mut self,
        _: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let menu = menu
            .menu_with_icon("Copy", AppIcon::Copy, Box::new(Copy))
            .menu("Copy with Headers", Box::new(CopyWithHeaders))
            .menu_with_icon("Select All", AppIcon::SelectAll, Box::new(SelectAll))
            .separator()
            .menu("View Value…", Box::new(ViewValue));
        match self.editable() {
            true => menu
                .separator()
                .menu_with_icon("Add Row", AppIcon::ListPlus, Box::new(AddRow))
                .menu_with_icon("Remove Rows", AppIcon::ListX, Box::new(RemoveRows))
                .menu_with_icon("Revert Rows", AppIcon::Undo2, Box::new(RevertRows)),
            false => menu,
        }
    }

    /// With filters by its value, but for a placeholder's.
    fn cell_context_menu(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let writable = self
            .table_row(row_ix)
            .is_some_and(|row| self.writable(row, col_ix));
        let menu = match (writable, &self.read_only) {
            (true, _) => menu
                .menu_with_icon("Edit Cell", AppIcon::Pencil, Box::new(EditCell))
                .menu("Set to NULL", Box::new(SetNull))
                .separator(),
            (false, Some(why)) => menu.label(format!("Read only: {why}")).separator(),
            (false, None) => menu,
        };
        let menu = self.context_menu(row_ix, menu, window, cx);
        let large = self
            .table_row(row_ix)
            .is_some_and(|row| self.large.contains_key(&(row, col_ix)));
        if !self.filterable || large || row_ix >= self.shown.len() {
            return menu;
        }
        let value = self.shown_value(row_ix, col_ix).map(str::to_owned);
        let condition = |only: bool| {
            self.condition(&Filter {
                col: col_ix,
                only,
                values: vec![value.clone()],
            })
        };
        let filter = |only: bool| {
            Box::new(FilterByValue {
                row: row_ix,
                col: col_ix,
                only,
            })
        };
        let menu = menu
            .separator()
            .menu_with_icon(
                format!("Filter: {}", condition(true)),
                AppIcon::Filter,
                filter(true),
            )
            .menu(format!("Filter: {}", condition(false)), filter(false));
        match self.filters.is_empty() {
            true => menu,
            false => menu.menu("Clear Filters", Box::new(ClearFilters)),
        }
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        self.shown_value(row_ix, col_ix)
            .unwrap_or_default()
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::table::ColumnSort;
    use wds_jdbc::{Column, ResultTable};

    use super::ResultGrid;

    fn grid() -> ResultGrid {
        let column = |name: &str, type_name: &str, sql_type| Column {
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            sql_type,
            auto_increment: false,
            source: Default::default(),
            summarized: false,
        };
        let row = |id: Option<&str>, name: Option<&str>| {
            vec![id.map(str::to_owned), name.map(str::to_owned)]
        };
        ResultGrid::new(ResultTable {
            columns: vec![column("ID", "int4", 4), column("NAME", "varchar", 12)],
            rows: vec![
                row(Some("10"), Some("beta")),
                row(None, Some("Alpha")),
                row(Some("9"), None),
                row(Some("-2"), Some("gamma")),
                row(Some("10"), Some("alpha")),
            ],
            truncated: false,
        })
    }

    fn column(grid: &ResultGrid, col: usize) -> Vec<Option<&str>> {
        (0..grid.counts().0)
            .map(|row| grid.shown_value(row, col))
            .collect()
    }

    #[test]
    fn sorts_numbers_and_text_with_nulls_last() {
        let mut grid = grid();
        grid.set_sort(0, ColumnSort::Ascending);
        assert_eq!(
            column(&grid, 0),
            [Some("-2"), Some("9"), Some("10"), Some("10"), None]
        );
        // Equal values keep their order.
        assert_eq!(grid.shown_value(2, 1), Some("beta"));
        grid.set_sort(0, ColumnSort::Descending);
        assert_eq!(
            column(&grid, 0),
            [Some("10"), Some("10"), Some("9"), Some("-2"), None]
        );
        grid.set_sort(1, ColumnSort::Ascending);
        assert_eq!(
            column(&grid, 1),
            [
                Some("Alpha"),
                Some("alpha"),
                Some("beta"),
                Some("gamma"),
                None
            ]
        );
        grid.set_sort(1, ColumnSort::Default);
        assert_eq!(column(&grid, 0)[..2], [Some("10"), None]);
        assert!(!grid.sorted_partly());
    }

    #[test]
    fn keeps_changes_till_submitted() {
        use wds_catalog::table_data::RowChange;

        let mut grid = grid();
        grid.edits = Some(super::Edits {
            writable: vec![true, true],
            ..Default::default()
        });
        grid.set_value(0, 1, Some("BETA".into()));
        grid.set_value(1, 1, Some("Alpha".into()));
        grid.set_value(2, 1, None);
        grid.edits.as_mut().unwrap().deleted.insert(3);
        // Added after the second row shown; one dropped.
        let row = grid.add_row(Some(1)).unwrap();
        assert_eq!(row, 2);
        grid.set_value(5, 0, Some("11".into()));
        grid.add_row(None);
        grid.edits.as_mut().unwrap().deleted.insert(6);
        grid.show();
        assert_eq!(grid.counts(), (6, 7));
        assert_eq!(grid.read_rows(), 5);
        assert_eq!(grid.pending().text(), "1 added, 1 changed, 1 to delete");
        // What is saved to a file shows the changes.
        assert_eq!(
            grid.shown_table(1).rows[0][1].as_deref(),
            grid.shown_value(0, 1)
        );

        let changes = grid.row_changes(&[0]);
        let text: Vec<String> = changes
            .iter()
            .map(|change| match change {
                RowChange::Delete { key } => format!("delete {key:?}"),
                RowChange::Update { key, set } => format!("update {set:?} at {key:?}"),
                RowChange::Insert(values) => format!("insert {values:?}"),
            })
            .collect();
        assert_eq!(
            text,
            [
                r#"delete [("ID", 4, Some("-2"))]"#,
                r#"update [("NAME", 12, Some("BETA"))] at [("ID", 4, Some("10"))]"#,
                r#"insert [("ID", 4, Some("11"))]"#,
            ]
        );

        grid.revert(None);
        assert!(!grid.pending().any());
        assert_eq!(grid.counts(), (5, 7));
    }

    #[test]
    fn filters_by_values() {
        let mut grid = grid();
        grid.filter_by(0, Some("10".into()), true);
        assert_eq!(column(&grid, 1), [Some("beta"), Some("alpha")]);
        assert_eq!(grid.condition(&grid.filters()[0]), "ID = 10");

        // The other way round replaces it; more values add up.
        grid.filter_by(0, Some("10".into()), false);
        grid.filter_by(0, None, false);
        assert_eq!(column(&grid, 0), [Some("9"), Some("-2")]);
        assert_eq!(
            grid.condition(&grid.filters()[0]),
            "ID <> 10 and ID is not NULL"
        );

        // With the quick filter and a sort.
        grid.set_filter("GAM");
        assert_eq!(column(&grid, 1), [Some("gamma")]);
        grid.set_filter("");
        grid.filter_by(1, Some("it's".into()), false);
        assert_eq!(grid.condition(&grid.filters()[1]), "NAME <> 'it''s'");
        grid.set_sort(0, ColumnSort::Ascending);
        assert_eq!(column(&grid, 0), [Some("-2"), Some("9")]);

        grid.remove_filter(0);
        assert_eq!(grid.counts(), (5, 5));
        grid.filter_by(1, None, true);
        assert_eq!(grid.condition(&grid.filters()[0]), "NAME is NULL");
        assert_eq!(column(&grid, 0), [Some("9")]);
        grid.clear_filters();
        assert_eq!(grid.counts(), (5, 5));
    }
}
