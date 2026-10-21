//! Data Compare's Columns dialog: which columns of a table are compared,
//! which match the rows, and how the rows are sorted.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use wds_catalog::data_compare::TableColumn;

use crate::data_compare::SideSettings;
use crate::grid::{Cell, EditGrid, GridState};
use crate::table_form::{Choice, choice, picked};

const WIDTH: f32 = 640.;
const BODY_HEIGHT: f32 = 420.;
const NONE: &str = "None";
const ASCENDING: &str = "Ascending";
const DESCENDING: &str = "Descending";

/// Gets the key columns, the compared ones (`*` for all) and the sort.
type Done = Rc<RefCell<Option<Box<dyn FnOnce(String, String, String, &mut Window, &mut App)>>>>;

struct Row {
    column: TableColumn,
    compared: bool,
    key: bool,
    sort: Choice,
}

pub fn open(
    columns: Vec<TableColumn>,
    side: &SideSettings,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(String, String, String, &mut Window, &mut App) + 'static,
) {
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let side = side.clone();
    let view = cx.new(|cx| ColumnsDialog::new(columns, &side, done, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title("Columns")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

fn names(list: &str) -> Vec<String> {
    list.split(',')
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

struct ColumnsDialog {
    rows: Vec<Row>,
    grid: Entity<GridState>,
    done: Done,
}

impl ColumnsDialog {
    fn new(
        columns: Vec<TableColumn>,
        side: &SideSettings,
        done: Done,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let compared = names(&side.columns);
        let all = compared.is_empty() || compared == ["*"];
        let key = names(&side.key);
        // "name" or "name DESC".
        let sort: Vec<(String, &str)> = names(&side.sort)
            .into_iter()
            .map(|item| {
                let mut words = item.split_whitespace();
                let name = words.next().unwrap_or_default().to_owned();
                let order = match words.next() {
                    Some(word) if word.eq_ignore_ascii_case("desc") => DESCENDING,
                    _ => ASCENDING,
                };
                (name, order)
            })
            .collect();
        let has = |list: &[String], name: &str| list.iter().any(|n| n.eq_ignore_ascii_case(name));
        let orders: Vec<SharedString> = [NONE, ASCENDING, DESCENDING].map(Into::into).into();
        let rows = columns
            .into_iter()
            .map(|column| {
                let order = sort
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(&column.name))
                    .map_or(NONE, |(_, order)| *order);
                Row {
                    compared: all || has(&compared, &column.name),
                    key: has(&key, &column.name),
                    sort: choice(&orders, order, window, cx),
                    column,
                }
            })
            .collect();
        Self {
            rows,
            grid: cx.new(GridState::new),
            done,
        }
    }

    fn ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let join = |names: Vec<String>| names.join(", ");
        let key = join(
            self.rows
                .iter()
                .filter(|r| r.key)
                .map(|r| r.column.name.clone())
                .collect(),
        );
        let columns = if self.rows.iter().all(|r| r.compared) {
            "*".to_owned()
        } else {
            join(
                self.rows
                    .iter()
                    .filter(|r| r.compared)
                    .map(|r| r.column.name.clone())
                    .collect(),
            )
        };
        let sort = join(
            self.rows
                .iter()
                .filter_map(|r| match picked(&r.sort, cx).as_str() {
                    ASCENDING => Some(r.column.name.clone()),
                    DESCENDING => Some(format!("{} DESC", r.column.name)),
                    _ => None,
                })
                .collect(),
        );
        if let Some(done) = self.done.borrow_mut().take() {
            done(key, columns, sort, window, cx);
        }
        window.close_dialog(cx);
    }
}

impl Render for ColumnsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let rows = self.rows.iter().enumerate().map(|(ix, row)| {
            let toggle = |set: fn(&mut Row, bool)| {
                let this = this.clone();
                move |checked: &bool, _: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        set(&mut this.rows[ix], *checked);
                        cx.notify();
                    });
                }
            };
            vec![
                Cell::text(row.column.name.clone()),
                Cell::text(row.column.data_type.clone()),
                Cell::check(
                    ("compared", ix),
                    row.compared,
                    false,
                    toggle(|r, on| r.compared = on),
                ),
                Cell::check(("key", ix), row.key, false, toggle(|r, on| r.key = on)),
                Cell::select(&row.sort, false, cx),
            ]
        });
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(
                EditGrid::new("compare-columns", &self.grid)
                    .column("Column", 180.)
                    .column("Type", 150.)
                    .column("Compared", 80.)
                    .column("Key", 60.)
                    .column("Sort", 120.)
                    .rows(rows.collect::<Vec<_>>())
                    .editable(false)
                    .flex_1(),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1())
                    .child(
                        Button::new("columns-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.ok(window, cx))),
                    )
                    .child(
                        Button::new("columns-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
