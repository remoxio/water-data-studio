//! An editable grid: an optional toolbar, column headers, numbered rows and
//! cells with lines between them. The selected cell is highlighted, and so
//! are its row number and column header.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::appearance;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::toolbar::{separator, toolbar};

pub const ROW_HEIGHT: f32 = 28.;
pub const HEADER_HEIGHT: f32 = 26.;
const ROW_HEADER_WIDTH: f32 = 36.;
const MIN_COLUMN_WIDTH: f32 = 24.;

/// The row number and column header of the selected cell.
pub fn header_highlight(cx: &App) -> Hsla {
    cx.theme().secondary_active
}

pub fn section(title: &'static str, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

/// A toolbar button with a title. The toolbar sizes its buttons for their
/// icons, which would make the title large.
pub fn tool_button(id: impl Into<ElementId>, icon: AppIcon, title: &'static str) -> Button {
    Button::new(id)
        .icon(icon)
        .accessibility_label(title)
        .child(div().text_sm().child(title))
}

/// Text in a cell, lined up with the text of inputs.
pub fn label(text: impl Into<SharedString>) -> Div {
    div()
        .px_2()
        .text_sm()
        .whitespace_nowrap()
        .child(text.into())
}

#[derive(Default)]
pub struct GridState {
    selected: Option<(usize, usize)>,
    /// Columns resized by the user, by their index.
    widths: HashMap<usize, f32>,
}

impl GridState {
    pub fn with_selection(row: usize, col: usize) -> Self {
        Self {
            selected: Some((row, col)),
            ..Default::default()
        }
    }

    pub fn selected_row(&self) -> Option<usize> {
        self.selected.map(|(row, _)| row)
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        cx.notify();
    }
}

/// A column header's right edge being dragged.
#[derive(Clone)]
struct ColumnResize {
    grid: EntityId,
    col: usize,
}

impl Render for ColumnResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

type AddHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type RemoveHandler = Rc<dyn Fn(&usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct EditGrid {
    id: ElementId,
    state: Entity<GridState>,
    columns: Vec<(SharedString, f32)>,
    rows: Vec<Vec<AnyElement>>,
    tools: Vec<Button>,
    on_add: Option<(&'static str, AddHandler)>,
    on_remove: Option<(&'static str, RemoveHandler)>,
    remove_question: SharedString,
    editable: bool,
    style: StyleRefinement,
}

impl EditGrid {
    pub fn new(id: impl Into<ElementId>, state: &Entity<GridState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            columns: Vec::new(),
            rows: Vec::new(),
            tools: Vec::new(),
            on_add: None,
            on_remove: None,
            remove_question: SharedString::default(),
            editable: true,
            style: StyleRefinement::default(),
        }
    }

    pub fn column(mut self, title: impl Into<SharedString>, width: f32) -> Self {
        self.columns.push((title.into(), width));
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = Vec<AnyElement>>) -> Self {
        self.rows.extend(rows);
        self
    }

    /// A toolbar button titled `title` that appends a row; the new row's
    /// first cell is selected.
    pub fn on_add(
        mut self,
        title: &'static str,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_add = Some((title, Box::new(handler)));
        self
    }

    /// A toolbar button titled `title` that removes the selected row, by its
    /// index, once [`Self::remove_question`] is answered Yes.
    pub fn on_remove(
        mut self,
        title: &'static str,
        handler: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_remove = Some((title, Rc::new(handler)));
        self
    }

    /// What Remove asks about the selected row.
    pub fn remove_question(mut self, question: impl Into<SharedString>) -> Self {
        self.remove_question = question.into();
        self
    }

    /// Another toolbar button, after Add and Remove.
    pub fn tool(mut self, button: Button) -> Self {
        self.tools.push(button);
        self
    }

    /// Whether Add and Remove are enabled.
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }
}

impl Styled for EditGrid {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for EditGrid {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let rows_count = self.rows.len();
        let selected = self
            .state
            .read(cx)
            .selected
            .filter(|&(row, col)| row < rows_count && col < self.columns.len());
        let header_highlight = header_highlight(cx);

        let row_tools = self.on_add.is_some() || self.on_remove.is_some();
        let has_toolbar = row_tools || !self.tools.is_empty();
        let mut bar = toolbar("grid-toolbar");
        if let Some((title, on_add)) = self.on_add {
            let state = self.state.clone();
            bar = bar.child(
                tool_button("add", AppIcon::Plus, title)
                    .disabled(!self.editable)
                    .on_click(move |event, window, cx| {
                        state.update(cx, |grid, cx| {
                            grid.selected = Some((rows_count, 0));
                            cx.notify();
                        });
                        on_add(event, window, cx);
                    }),
            );
        }
        if let Some((title, on_remove)) = self.on_remove {
            let state = self.state.clone();
            let question = self.remove_question;
            bar = bar.child(
                tool_button("remove", AppIcon::Trash, title)
                    .disabled(!self.editable || selected.is_none())
                    .on_click(move |_, window, cx| {
                        let Some((row, col)) = selected else {
                            return;
                        };
                        let state = state.clone();
                        let on_remove = on_remove.clone();
                        Message::question(title, question.clone()).ask(
                            window,
                            cx,
                            move |answer, window, cx| {
                                if answer != Some(0) {
                                    return;
                                }
                                state.update(cx, |grid, cx| {
                                    grid.selected =
                                        (rows_count > 1).then(|| (row.min(rows_count - 2), col));
                                    cx.notify();
                                });
                                on_remove(&row, window, cx);
                            },
                        );
                    }),
            );
        }
        if !self.tools.is_empty() {
            if row_tools {
                bar = bar.content(separator(cx));
            }
            bar = bar.children(self.tools);
        }

        let resized = &self.state.read(cx).widths;
        let widths: Vec<f32> = self
            .columns
            .iter()
            .enumerate()
            .map(|(ix, (_, width))| resized.get(&ix).copied().unwrap_or(*width))
            .collect();
        let grid = self.state.entity_id();
        let header = h_flex()
            .id("grid-header")
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .text_sm()
            .bg(theme.table_head)
            .border_b_1()
            .border_color(theme.table_row_border)
            .on_drag_move({
                let (state, widths) = (self.state.clone(), widths.clone());
                move |event: &DragMoveEvent<ColumnResize>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.grid != grid {
                        return;
                    }
                    let col = drag.col;
                    let left = event.bounds.left()
                        + px(ROW_HEADER_WIDTH + widths[..col].iter().sum::<f32>());
                    let width = f32::from(event.event.position.x - left).max(MIN_COLUMN_WIDTH);
                    state.update(cx, |state, cx| {
                        state.widths.insert(col, width);
                        cx.notify();
                    });
                }
            })
            .child(
                div()
                    .w(px(ROW_HEADER_WIDTH))
                    .h_full()
                    .flex_none()
                    .border_r_1()
                    .border_color(theme.table_row_border),
            )
            .children(self.columns.iter().enumerate().map(|(ix, (title, _))| {
                h_flex()
                    .relative()
                    .w(px(widths[ix]))
                    .h_full()
                    .flex_none()
                    .justify_center()
                    .border_r_1()
                    .border_color(theme.table_row_border)
                    .when(selected.is_some_and(|(_, col)| col == ix), |cell| {
                        cell.bg(header_highlight)
                    })
                    .child(div().overflow_hidden().child(title.clone()))
                    .child(
                        div()
                            .id(("resize-column", ix))
                            .absolute()
                            .top_0()
                            .right(px(-4.))
                            .w(px(8.))
                            .h_full()
                            .cursor_col_resize()
                            .on_drag(ColumnResize { grid, col: ix }, |drag, _, _, cx| {
                                cx.stop_propagation();
                                cx.new(|_| drag.clone())
                            }),
                    )
            }));

        let rows = self.rows.into_iter().enumerate().map(|(row_ix, cells)| {
            h_flex()
                .id(("row", row_ix))
                .flex_none()
                .h(px(ROW_HEIGHT))
                .border_b_1()
                .border_color(theme.table_row_border)
                .when(row_ix % 2 == 1, |row| row.bg(theme.table_even))
                .child(
                    h_flex()
                        .w(px(ROW_HEADER_WIDTH))
                        .h_full()
                        .flex_none()
                        .justify_end()
                        .px_1()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .bg(theme.table_head)
                        .border_r_1()
                        .border_color(theme.table_row_border)
                        .when(selected.is_some_and(|(row, _)| row == row_ix), |cell| {
                            cell.bg(header_highlight)
                        })
                        .child((row_ix + 1).to_string()),
                )
                .children(cells.into_iter().zip(&widths).enumerate().map(
                    |(col_ix, (content, width))| {
                        let state = self.state.clone();
                        h_flex()
                            .w(px(*width))
                            .h_full()
                            .flex_none()
                            .px_1()
                            .overflow_hidden()
                            .border_r_1()
                            .border_color(theme.table_row_border)
                            .when(selected == Some((row_ix, col_ix)), |cell| {
                                cell.bg(appearance::highlight(cx))
                            })
                            .capture_any_mouse_down(move |_, _, cx| {
                                state.update(cx, |grid, cx| {
                                    if grid.selected != Some((row_ix, col_ix)) {
                                        grid.selected = Some((row_ix, col_ix));
                                        cx.notify();
                                    }
                                })
                            })
                            .child(content)
                    },
                ))
        });

        v_flex()
            .id(self.id)
            .min_h_0()
            .border_1()
            .border_color(theme.border)
            .when(has_toolbar, |grid| {
                grid.child(bar.border_b_1().border_color(theme.border))
            })
            .child(header)
            .child(
                v_flex()
                    .id("rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .refine_style(&self.style)
    }
}
