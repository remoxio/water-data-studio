//! Data Compare's results: both sides' rows in key order, those that differ
//! tinted, and the selected cell's source and target values below.

use std::rc::Rc;

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::data_compare::{self, Direction, RowStatus};

use crate::data_compare::{self as setup, Outcome, Services};
use crate::grid::tool_button;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::work_area::{Document, DocumentEvent};

const STATUSES: [RowStatus; 4] = [
    RowStatus::Different,
    RowStatus::OnlySource,
    RowStatus::OnlyTarget,
    RowStatus::Same,
];

fn status_label(status: RowStatus) -> &'static str {
    match status {
        RowStatus::Same => "Same",
        RowStatus::Different => "Different",
        RowStatus::OnlySource => "Only in source",
        RowStatus::OnlyTarget => "Only in target",
    }
}

fn tint(status: RowStatus, cx: &App) -> Option<Hsla> {
    let theme = cx.theme();
    match status {
        RowStatus::Same => None,
        RowStatus::Different => Some(theme.blue.opacity(0.14)),
        RowStatus::OnlySource => Some(theme.red.opacity(0.14)),
        RowStatus::OnlyTarget => Some(theme.green.opacity(0.14)),
    }
}

/// The grid's rows: those of the comparison the filter shows.
struct RowsGrid {
    outcome: Rc<Outcome>,
    shown: Vec<usize>,
}

impl RowsGrid {
    fn diff(&self, row: usize) -> Option<&data_compare::RowDiff> {
        self.outcome.comparison.rows.get(*self.shown.get(row)?)
    }

    /// The value shown: the source's, the target's when only it has the row.
    fn value(&self, row: usize, col: usize) -> Option<&str> {
        let diff = self.diff(row)?;
        let (s, t) = *self.outcome.comparison.columns.get(col)?;
        match (diff.source, diff.target) {
            (Some(r), _) => self.outcome.source.side.rows[r].get(s)?.as_deref(),
            (None, Some(r)) => self.outcome.target.side.rows[r].get(t)?.as_deref(),
            (None, None) => None,
        }
    }

    fn name(&self, col: usize) -> &str {
        let (s, _) = self.outcome.comparison.columns[col];
        &self.outcome.source.side.columns[s].name
    }

    /// Wide enough for the header and the first rows.
    fn width(&self, col: usize) -> Pixels {
        let widest = (0..self.shown.len().min(100))
            .filter_map(|row| self.value(row, col))
            .map(|value| value.chars().count())
            .fold(self.name(col).chars().count(), usize::max);
        px((widest as f32 * 7.5 + 24.).clamp(60., 360.))
    }
}

impl TableDelegate for RowsGrid {
    fn columns_count(&self, _: &App) -> usize {
        self.outcome.comparison.columns.len() + 1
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
        match col_ix {
            0 => Column::new("row", "Row").width(px(110.)),
            col => Column::new(format!("col{col}"), self.name(col - 1).to_owned())
                .width(self.width(col - 1)),
        }
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let tint = self.diff(row_ix).and_then(|diff| tint(diff.status, cx));
        div()
            .id(("row", row_ix))
            .when_some(tint, |row, tint| row.bg(tint))
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let cell = h_flex().size_full().overflow_hidden().whitespace_nowrap();
        let Some(diff) = self.diff(row_ix) else {
            return cell.into_any_element();
        };
        if col_ix == 0 {
            return cell
                .text_color(theme.muted_foreground)
                .child(status_label(diff.status))
                .into_any_element();
        }
        let col = col_ix - 1;
        let changed = diff.different.contains(&col);
        let cell = cell.when(changed, |cell| {
            cell.bg(theme.blue.opacity(0.3))
                .font_weight(FontWeight::SEMIBOLD)
        });
        match self.value(row_ix, col) {
            Some(value) => cell.text_ellipsis().child(value.replace('\n', " ")),
            None => cell.text_color(theme.muted_foreground).child("NULL"),
        }
        .into_any_element()
    }

    fn cell_text(&self, row_ix: usize, col_ix: usize, _: &App) -> String {
        match (col_ix, self.diff(row_ix)) {
            (0, Some(diff)) => status_label(diff.status).to_owned(),
            (0, None) => String::new(),
            (col, _) => self.value(row_ix, col - 1).unwrap_or_default().to_owned(),
        }
    }
}

pub struct DataCompareView {
    services: Services,
    outcome: Rc<Outcome>,
    grid: Entity<TableState<RowsGrid>>,
    /// Which statuses the grid shows, as [`STATUSES`].
    shown: [bool; 4],
    source_value: Entity<EditorState>,
    target_value: Entity<EditorState>,
    refreshing: bool,
    focus: FocusHandle,
    _grid_events: Subscription,
}

impl DataCompareView {
    pub fn new(
        services: Services,
        outcome: Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let outcome = Rc::new(outcome);
        let shown = [true, true, true, !outcome.settings.only_different];
        let grid = cx.new(|cx| {
            let rows = RowsGrid {
                outcome: outcome.clone(),
                shown: filtered(&outcome, shown),
            };
            TableState::new(rows, window, cx).cell_selectable(true)
        });
        let source_value = cx.new(|cx| EditorState::new(window, cx));
        let target_value = cx.new(|cx| EditorState::new(window, cx));
        let events = cx.subscribe_in(&grid, window, |this, _, event: &TableEvent, window, cx| {
            if let TableEvent::SelectCell(row, col) = event {
                this.show_values(*row, *col, window, cx);
            }
        });
        Self {
            services,
            outcome,
            grid,
            shown,
            source_value,
            target_value,
            refreshing: false,
            focus: cx.focus_handle(),
            _grid_events: events,
        }
    }

    pub fn set_outcome(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        self.outcome = Rc::new(outcome);
        self.shown = [true, true, true, !self.outcome.settings.only_different];
        self.refilter(cx);
        self.clear_values(window, cx);
        cx.notify();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let (outcome, shown) = (self.outcome.clone(), filtered(&self.outcome, self.shown));
        self.grid.update(cx, |grid, cx| {
            let rows = grid.delegate_mut();
            rows.outcome = outcome;
            rows.shown = shown;
            grid.clear_selection(cx);
            grid.refresh(cx);
        });
    }

    fn clear_values(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for editor in [&self.source_value, &self.target_value] {
            editor.update(cx, |editor, cx| editor.set_value("", window, cx));
        }
    }

    fn show_values(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.grid.read(cx).delegate();
        let Some(diff) = rows.diff(row).cloned() else {
            return;
        };
        let outcome = self.outcome.clone();
        let text = |side: &setup::Read, at: Option<usize>, index: usize| -> String {
            match at {
                None => "(no row)".into(),
                Some(r) => side.side.rows[r]
                    .get(index)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| "NULL".into()),
            }
        };
        let (source, target) = match col.checked_sub(1) {
            Some(c) => {
                let (s, t) = outcome.comparison.columns[c];
                (
                    text(&outcome.source, diff.source, s),
                    text(&outcome.target, diff.target, t),
                )
            }
            None => (
                diff.source
                    .map_or("(no row)".into(), |_| status_label(diff.status).into()),
                diff.target
                    .map_or("(no row)".into(), |_| status_label(diff.status).into()),
            ),
        };
        self.source_value
            .update(cx, |editor, cx| editor.set_value(source, window, cx));
        self.target_value
            .update(cx, |editor, cx| editor.set_value(target, window, cx));
    }

    /// Selects the next row that differs, or the previous one.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            let (row, col) = grid.selected_cell().unwrap_or((usize::MAX, 1));
            let rows = grid.delegate();
            let count = rows.shown.len();
            let differs = |r: usize| rows.diff(r).is_some_and(|d| d.status != RowStatus::Same);
            let next = if forward {
                let start = if row == usize::MAX { 0 } else { row + 1 };
                (start..count).find(|&r| differs(r))
            } else {
                (0..row.min(count)).rev().find(|&r| differs(r))
            };
            if let Some(next) = next {
                grid.set_selected_cell(next, col.max(1), cx);
            }
        });
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.outcome.settings.clone();
        setup::open(
            self.services.clone(),
            settings,
            Some(cx.entity().downgrade()),
            window,
            cx,
        );
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        cx.notify();
        let done = setup::start(&self.services, self.outcome.settings.clone(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.refreshing = false;
                match result {
                    Ok(outcome) => this.set_outcome(outcome, window, cx),
                    Err(err) => Message::error("Data Compare", err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The statements that make one side like the other, in a new Query
    /// Analyzer on the side they change.
    pub fn open_script(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outcome = self.outcome.clone();
        let settings = &outcome.settings;
        let (changed, other) = match direction {
            Direction::TargetLikeSource => (&settings.target, &settings.source),
            Direction::SourceLikeTarget => (&settings.source, &settings.target),
        };
        let (Some((schema, table)), None) = (&changed.table, &changed.query) else {
            let text = "A query's rows have no table to change: compare tables to get a script.";
            return Message::warning("Data Compare", text).show(window, cx);
        };
        let Some(dialect) = self.services.dialect(&changed.server, cx) else {
            return;
        };
        let options = cx.global::<Options>();
        let quote = options.quote(dialect);
        let separator = options.separator(dialect);
        let statements = data_compare::script(
            &outcome.comparison,
            &outcome.source.side,
            &outcome.target.side,
            direction,
            settings.statements,
            &dialect.qualified(schema, table, quote),
            dialect,
            quote,
        );
        let mut text = format!(
            "-- Makes {} › {} like {} › {}\n",
            self.services.name(&changed.server, cx),
            changed.label(),
            self.services.name(&other.server, cx),
            other.label()
        );
        if outcome.source.truncated || outcome.target.truncated {
            text.push_str("-- Only the first rows were compared: rows past them are not here.\n");
        }
        if statements.is_empty() {
            text.push_str("-- Nothing to change.\n");
        } else {
            text.push_str(&wds_catalog::script(&statements, &separator));
        }
        let (server, database) = (changed.server.clone(), changed.database.clone());
        let _ = self.services.workspace.update(cx, |workspace, cx| {
            workspace.open_query(&server, database, None, &text, window, cx)
        });
    }

    fn render_header(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let outcome = &self.outcome;
        let side_line = |title: &str, side: &setup::SideSettings, read: &setup::Read| {
            let more = if read.truncated {
                ", more not read"
            } else {
                ""
            };
            format!(
                "{title}: {} › {}, {} rows{more}",
                self.services.name(&side.server, cx),
                side.label(),
                read.side.rows.len()
            )
        };
        let mut notes = Vec::new();
        let comparison = &outcome.comparison;
        if !comparison.source_only.is_empty() {
            notes.push(format!(
                "Only the source has {}.",
                comparison.source_only.join(", ")
            ));
        }
        if !comparison.target_only.is_empty() {
            notes.push(format!(
                "Only the target has {}.",
                comparison.target_only.join(", ")
            ));
        }
        v_flex()
            .px_2()
            .py_1()
            .gap_0p5()
            .text_sm()
            .child(side_line(
                "Source",
                &outcome.settings.source,
                &outcome.source,
            ))
            .child(side_line(
                "Target",
                &outcome.settings.target,
                &outcome.target,
            ))
            .children(
                notes
                    .into_iter()
                    .map(|note| div().text_color(theme.muted_foreground).child(note)),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let comparison = &self.outcome.comparison;
        let filters = STATUSES.iter().enumerate().map(|(ix, status)| {
            Checkbox::new(("show", ix))
                .label(format!(
                    "{} ({})",
                    status_label(*status),
                    comparison.count(*status)
                ))
                .checked(self.shown[ix])
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    this.shown[ix] = *checked;
                    this.refilter(cx);
                    cx.notify();
                }))
        });
        let view = cx.entity().downgrade();
        let buttons = h_flex()
            .flex_wrap()
            .gap_1()
            .child(
                tool_button("edit", AppIcon::SlidersHorizontal, "Edit Compare")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
            )
            .child(
                tool_button("refresh", AppIcon::RefreshCw, "Compare Again")
                    .ghost()
                    .small()
                    .loading(self.refreshing)
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
            .child(
                tool_button("script", AppIcon::FileCode, "Script")
                    .ghost()
                    .small()
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, direction: Direction| {
                            let view = view.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = view
                                    .update(cx, |view, cx| view.open_script(direction, window, cx));
                            })
                        };
                        menu.item(item(
                            "Make the Target Like the Source",
                            Direction::TargetLikeSource,
                        ))
                        .item(item(
                            "Make the Source Like the Target",
                            Direction::SourceLikeTarget,
                        ))
                    }),
            )
            .child(
                tool_button("previous", AppIcon::ChevronsUp, "Previous Difference")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
            )
            .child(
                tool_button("next", AppIcon::ChevronsDown, "Next Difference")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
            );
        v_flex()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(buttons)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .px_1()
                    .children(filters),
            )
    }

    fn render_values(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let pane = |title: &'static str, editor: &Entity<EditorState>| {
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(title),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .child(Editor::new(editor).readonly(true).size_full()),
                )
        };
        h_flex()
            .size_full()
            .items_start()
            .overflow_hidden()
            .p_1()
            .gap_2()
            .child(pane("Source value", &self.source_value))
            .child(pane("Target value", &self.target_value))
    }
}

/// The rows the filter keeps: indexes into the comparison's rows.
fn filtered(outcome: &Outcome, shown: [bool; 4]) -> Vec<usize> {
    outcome
        .comparison
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            STATUSES
                .iter()
                .position(|status| *status == row.status)
                .is_some_and(|ix| shown[ix])
        })
        .map(|(ix, _)| ix)
        .collect()
}

impl EventEmitter<DocumentEvent> for DataCompareView {}

impl Focusable for DataCompareView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for DataCompareView {
    fn title(&self, _: &App) -> SharedString {
        format!("Data Compare: {}", self.outcome.settings.source.label()).into()
    }

    fn has_changes(&self, _: &App) -> bool {
        false
    }
}

impl Render for DataCompareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Clipped: wide columns scroll inside the grid, not the tab.
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(self.render_toolbar(cx))
            .child(self.render_header(cx))
            .child(
                v_resizable(SharedString::from(format!(
                    "compare-split-{}",
                    cx.entity_id()
                )))
                .child(
                    resizable_panel().child(
                        div().size_full().p_1().overflow_hidden().child(
                            DataTable::new(&self.grid)
                                .stripe(true)
                                .column_lines(true)
                                .small(),
                        ),
                    ),
                )
                .child(
                    resizable_panel()
                        .size(px(160.))
                        .size_range(px(80.)..px(600.))
                        .child(self.render_values(cx)),
                ),
            )
    }
}
