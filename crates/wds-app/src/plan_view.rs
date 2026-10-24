//! Execute Explain's page: each statement's plan as a tree of operators,
//! the statement on the left and its inputs to the right, each with its
//! share of the statement's cost and, run, its rows and time; the indexes
//! the statement misses, with the script that makes them; and the chosen
//! operator's properties.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::Dialect;
use wds_catalog::plan::{self, Operator, OperatorKind, Statement};

use crate::icons::AppIcon;

const NODE_WIDTH: f32 = 150.;
const NODE_HEIGHT: f32 = 96.;
/// Room for a line more: what the operator did.
const RUN_LINE: f32 = 16.;
const COLUMN: f32 = 196.;
const ROW: f32 = 112.;
/// The most of a statement shown above its plan, in characters.
const LONGEST_SQL: usize = 400;
/// The widest statements and messages get before they wrap.
const TEXT_WIDTH: f32 = 860.;
const ICON: f32 = 28.;
/// Where an operator's icon is, from the top of its box.
const ICON_MIDDLE: f32 = 4. + ICON / 2.;

/// What one statement or batch gave.
pub enum Entry {
    Plan(Statement),
    Failed { sql: String, message: String },
}

pub struct PlanView {
    dialect: Dialect,
    entries: Vec<Entry>,
    /// Each entry's share of the script's cost, in percent.
    shares: Vec<f64>,
    /// The chosen operator: its entry, and its place in the tree.
    selected: Option<(usize, Vec<usize>)>,
    /// The statements were run.
    run: bool,
}

/// An operator placed in its statement's tree.
struct Placed<'a> {
    op: &'a Operator,
    path: Vec<usize>,
    column: usize,
    row: usize,
    parent: Option<usize>,
}

impl PlanView {
    pub fn new(dialect: Dialect, entries: Vec<Entry>, run: bool) -> Self {
        let statements: Vec<Statement> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Plan(statement) => statement.clone(),
                Entry::Failed { sql, .. } => Statement {
                    text: sql.clone(),
                    cost: 0.,
                    root: None,
                    missing: Vec::new(),
                    time_ms: None,
                },
            })
            .collect();
        Self {
            dialect,
            shares: plan::shares(&statements),
            entries,
            selected: None,
            run,
        }
    }

    /// The height of a row of operators.
    fn row(&self) -> f32 {
        match self.run {
            true => ROW + RUN_LINE,
            false => ROW,
        }
    }

    fn selected_operator(&self) -> Option<(&Statement, &Operator)> {
        let (entry, path) = self.selected.as_ref()?;
        let Entry::Plan(statement) = self.entries.get(*entry)? else {
            return None;
        };
        let mut op = statement.root.as_ref()?;
        for ix in path {
            op = op.children.get(*ix)?;
        }
        Some((statement, op))
    }

    fn render_entry(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        let heading = |text: String| div().text_sm().font_weight(FontWeight::MEDIUM).child(text);
        let sql = |text: &str| {
            let mut text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if let Some((cut, _)) = text.char_indices().nth(LONGEST_SQL) {
                text.truncate(cut);
                text.push('…');
            }
            div()
                .text_xs()
                .font_family(mono.clone())
                .text_color(theme.muted_foreground)
                .child(text)
        };
        match &self.entries[ix] {
            Entry::Failed { sql: text, message } => v_flex()
                .gap_1()
                .child(heading(format!("Statement {}", ix + 1)))
                .child(sql(text).max_w(px(TEXT_WIDTH)))
                .child(
                    div()
                        .max_w(px(TEXT_WIDTH))
                        .text_sm()
                        .text_color(theme.danger)
                        .child(message.clone()),
                )
                .into_any_element(),
            Entry::Plan(statement) => {
                let share = self.shares[ix];
                let mut page = v_flex()
                    .gap_2()
                    .child(heading({
                        let mut told = format!("Statement {}", ix + 1);
                        if statement.cost > 0. {
                            told.push_str(&format!(": {share:.0}% of the script's estimated cost"));
                        }
                        if let Some(time) = statement.time_ms {
                            told.push_str(&format!(", ran in {}", duration(time)));
                        }
                        told
                    }))
                    .child(sql(&statement.text).max_w(px(TEXT_WIDTH)));
                for (n, missing) in statement.missing.iter().enumerate() {
                    let script = missing.script(self.dialect);
                    let told = match missing.impact {
                        Some(impact) => format!(
                            "Missing index: the server estimates it would make this statement {impact:.0}% cheaper."
                        ),
                        None => format!(
                            "Possible index: {} is read whole to keep the rows its condition picks.",
                            match missing.schema.as_str() {
                                "" => missing.table.clone(),
                                schema => format!("{schema}.{}", missing.table),
                            }
                        ),
                    };
                    let copied = script.clone();
                    page = page.child(
                        v_flex()
                            .max_w(px(TEXT_WIDTH))
                            .gap_1()
                            .p_2()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted)
                            .child(
                                h_flex()
                                    .gap_2()
                                    .text_sm()
                                    .text_color(theme.green)
                                    .child(div().flex_1().child(told))
                                    .child(
                                        Button::new(("copy-index", ix * 100 + n))
                                            .xsmall()
                                            .ghost()
                                            .icon(AppIcon::Copy)
                                            .label("Copy Script")
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copied.clone(),
                                                ))
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .whitespace_normal()
                                    .child(script),
                            ),
                    );
                }
                match &statement.root {
                    Some(root) => page.child(self.render_tree(ix, statement, root, cx)),
                    None => page.child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("No plan: the server does not plan this statement."),
                    ),
                }
                .into_any_element()
            }
        }
    }

    fn render_tree(
        &self,
        entry: usize,
        statement: &Statement,
        root: &Operator,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut placed = Vec::new();
        let rows = place(root, Vec::new(), 0, 0, None, &mut placed);
        let row_height = self.row();
        let columns = placed.iter().map(|p| p.column).max().unwrap_or(0) + 1;
        let theme = cx.theme();
        // Opaque, so where pieces meet they are no darker.
        let line = theme.background.blend(theme.muted_foreground.opacity(0.6));
        // Each input's line to the operator it feeds: from the input's
        // icon left, then up or down at the middle, then into its
        // operator's icon.
        let segments: Vec<(Bounds<Pixels>, Hsla)> = placed
            .iter()
            .filter_map(|p| Some((p, &placed[p.parent?])))
            .flat_map(|(child, parent)| {
                let flowed = child.op.actual.map_or(child.op.rows, |run| run.rows);
                let width = (1. + (flowed.max(0.) + 1.).log10() as f32 * 1.5).clamp(1., 8.);
                let from_x = child.column as f32 * COLUMN + (NODE_WIDTH - ICON) / 2. - 6.;
                let to_x = parent.column as f32 * COLUMN + (NODE_WIDTH + ICON) / 2. + 6.;
                let from_y = child.row as f32 * row_height + ICON_MIDDLE;
                let to_y = parent.row as f32 * row_height + ICON_MIDDLE;
                let middle = (from_x + to_x) / 2.;
                let half = width / 2.;
                let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
                    Bounds::from_corners(
                        point(px(x0.min(x1) - half), px(y0.min(y1) - half)),
                        point(px(x0.max(x1) + half), px(y0.max(y1) + half)),
                    )
                };
                [
                    rect(middle, from_y, from_x, from_y),
                    rect(middle, to_y, middle, from_y),
                    rect(to_x, to_y, middle, to_y),
                ]
                .map(|bounds| (bounds, line))
            })
            .collect();
        let lines = canvas(
            |_, _, _| (),
            move |area, _, window, _| {
                for (bounds, color) in &segments {
                    let origin = area.origin + bounds.origin;
                    window.paint_quad(fill(
                        Bounds {
                            origin,
                            size: bounds.size,
                        },
                        *color,
                    ));
                }
            },
        )
        .absolute()
        .inset_0();
        let nodes: Vec<AnyElement> = placed
            .iter()
            .map(|p| self.render_node(entry, statement, p, cx))
            .collect();
        // Sideways on its own; the wheel still scrolls the page.
        div()
            .id(("plan-tree", entry))
            .w_full()
            .restrict_scroll_to_axis()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(columns as f32 * COLUMN))
                    .h(px(rows as f32 * row_height))
                    .child(lines)
                    .children(nodes),
            )
            .overflow_x_scrollbar()
            .id(("plan-tree-scroll", entry))
            .into_any_element()
    }

    fn render_node(
        &self,
        entry: usize,
        statement: &Statement,
        placed: &Placed,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let op = placed.op;
        let selected = self
            .selected
            .as_ref()
            .is_some_and(|(e, path)| *e == entry && *path == placed.path);
        let share = match statement.cost > 0. {
            true => op.own_cost() / statement.cost * 100.,
            false => 0.,
        };
        let path = placed.path.clone();
        let id = SharedString::from(format!("plan-{entry}-{:?}", placed.path));
        v_flex()
            .id(ElementId::Name(id))
            .absolute()
            .left(px(placed.column as f32 * COLUMN))
            .top(px(placed.row as f32 * self.row()))
            .w(px(NODE_WIDTH))
            .h(px(NODE_HEIGHT + if self.run { RUN_LINE } else { 0. }))
            .pt_1()
            .items_center()
            .rounded(theme.radius)
            .text_xs()
            .when(selected, |node| node.bg(theme.accent))
            .hover(|node| node.bg(theme.muted))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some((entry, path.clone()));
                cx.notify();
            }))
            .child(Icon::new(icon(op.kind)).size(px(ICON)))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(op.name.clone()),
            )
            .when(!op.detail.is_empty(), |node| {
                node.child(div().w_full().text_center().truncate().child(
                    match op.detail.starts_with('(') {
                        true => op.detail.clone(),
                        false => format!("({})", op.detail),
                    },
                ))
            })
            .when(!op.object.is_empty(), |node| {
                node.child(
                    div()
                        .w_full()
                        .text_center()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(op.object.clone()),
                )
            })
            // Servers that tell no costs (MariaDB before 11) leave them out.
            .when(statement.cost > 0., |node| {
                node.child(format!("Cost: {share:.0}%"))
            })
            .when_some(op.actual, |node, run| {
                let mut told = format!("{} rows", count(run.rows));
                if let Some(time) = run.time_ms {
                    told.push_str(&format!(", {}", duration(time)));
                }
                // Ten times more or fewer rows than estimated misleads the
                // server's choices.
                let estimated = op.rows * run.loops.max(1.);
                let off = estimated > 0. && run.rows > 0. && {
                    let ratio = run.rows / estimated;
                    !(0.1..=10.).contains(&ratio)
                };
                node.child(
                    div()
                        .w_full()
                        .text_center()
                        .truncate()
                        .when(off, |line| line.text_color(theme.warning))
                        .child(told),
                )
            })
            .into_any_element()
    }

    fn render_properties(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (statement, op) = self.selected_operator()?;
        let theme = cx.theme();
        let share = match statement.cost > 0. {
            true => op.own_cost() / statement.cost * 100.,
            false => 0.,
        };
        let mut rows = Vec::new();
        if let Some(run) = op.actual {
            rows.push(("Rows".to_owned(), count(run.rows)));
            rows.push(("Runs".to_owned(), count(run.loops)));
            if let Some(time) = run.time_ms {
                rows.push(("Time, with inputs".to_owned(), duration(time)));
            }
        }
        rows.extend([
            (
                "Estimated cost".to_owned(),
                format!("{:.6} ({share:.0}%)", op.own_cost()),
            ),
            (
                "Estimated cost with inputs".to_owned(),
                format!("{:.6}", op.total_cost),
            ),
            ("Estimated rows per run".to_owned(), format!("{}", op.rows)),
        ]);
        rows.extend(op.properties.iter().cloned());
        let title = match op.detail.as_str() {
            "" => op.name.clone(),
            detail => format!("{} ({detail})", op.name),
        };
        Some(
            v_flex()
                .id("plan-properties")
                .w(px(340.))
                .flex_none()
                .h_full()
                .border_l_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .pl_2()
                        .pr_1()
                        .py_0p5()
                        .gap_1()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(div().flex_1().truncate().child(title))
                        .child(
                            Button::new("plan-properties-close")
                                .xsmall()
                                .ghost()
                                .icon(AppIcon::X)
                                .tooltip("Close")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    v_flex()
                        .id("plan-property-list")
                        .flex_1()
                        .min_h_0()
                        .p_2()
                        .gap_1()
                        .text_xs()
                        .children(rows.into_iter().map(|(name, value)| {
                            h_flex()
                                .items_start()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(130.))
                                        .flex_none()
                                        .text_color(theme.muted_foreground)
                                        .child(name),
                                )
                                .child(div().flex_1().min_w_0().child(value))
                        }))
                        .overflow_y_scrollbar(),
                )
                .into_any_element(),
        )
    }
}

/// Places `op` at `column` and `row`, its first input beside it and the
/// others below; the rows its tree takes.
fn place<'a>(
    op: &'a Operator,
    path: Vec<usize>,
    column: usize,
    row: usize,
    parent: Option<usize>,
    out: &mut Vec<Placed<'a>>,
) -> usize {
    let me = out.len();
    out.push(Placed {
        op,
        path: path.clone(),
        column,
        row,
        parent,
    });
    let mut next = row;
    for (ix, child) in op.children.iter().enumerate() {
        let mut child_path = path.clone();
        child_path.push(ix);
        next += place(child, child_path, column + 1, next, Some(me), out);
    }
    (next - row).max(1)
}

/// Rows as a whole number where they are one.
fn count(rows: f64) -> String {
    match rows.fract() == 0. {
        true => format!("{rows:.0}"),
        false => format!("{rows:.1}"),
    }
}

fn duration(ms: f64) -> String {
    match ms {
        ms if ms >= 1000. => format!("{:.2} s", ms / 1000.),
        ms if ms >= 10. => format!("{ms:.0} ms"),
        ms => format!("{ms:.2} ms"),
    }
}

fn icon(kind: OperatorKind) -> AppIcon {
    match kind {
        OperatorKind::Result => AppIcon::Rows3,
        OperatorKind::Scan => AppIcon::Table,
        OperatorKind::IndexScan => AppIcon::ListSearch,
        OperatorKind::Seek => AppIcon::Search,
        OperatorKind::Join => AppIcon::Join,
        OperatorKind::Sort => AppIcon::ArrowDownAZ,
        OperatorKind::Aggregate => AppIcon::Sigma,
        OperatorKind::Filter => AppIcon::Filter,
        OperatorKind::Compute => AppIcon::SquareFunction,
        OperatorKind::Hash => AppIcon::Hash,
        OperatorKind::Modify => AppIcon::Pencil,
        OperatorKind::Other => AppIcon::Box,
    }
}

impl Render for PlanView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries: Vec<AnyElement> = (0..self.entries.len())
            .map(|ix| self.render_entry(ix, cx))
            .collect();
        let properties = self.render_properties(cx);
        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("plan-page")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        v_flex()
                            .p_3()
                            .gap_6()
                            .when(self.run, |page| {
                                page.child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(
                                            "Each statement ran in a transaction that was rolled back.",
                                        ),
                                )
                            })
                            .children(entries),
                    )
                    .overflow_y_scrollbar(),
            )
            .children(properties)
    }
}

#[cfg(test)]
mod tests {
    use super::{Operator, place};

    #[test]
    fn inputs_go_right_and_down() {
        let leaf = || Operator::default();
        let join = Operator {
            children: vec![leaf(), leaf()],
            ..Operator::default()
        };
        let root = Operator {
            children: vec![join, leaf()],
            ..Operator::default()
        };
        let mut placed = Vec::new();
        let rows = place(&root, Vec::new(), 0, 0, None, &mut placed);
        let at: Vec<(usize, usize)> = placed.iter().map(|p| (p.column, p.row)).collect();
        assert_eq!(rows, 3);
        assert_eq!(at, [(0, 0), (1, 0), (2, 0), (2, 1), (1, 2)]);
    }
}
