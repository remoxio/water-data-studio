//! Editable grid with cell selection, arrow keys and Ctrl+C.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Copy, Input, InputState};
use gpui_kit::component::scroll::{ScrollableElement, ScrollbarAxis};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, StyledExt, h_flex, v_flex};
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

pub fn header_highlight(cx: &App) -> Hsla {
    cx.theme().secondary_active
}

pub fn section(title: &'static str, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(title)
}

// The toolbar sizes buttons for icons, which would make the title large.
pub fn tool_button(id: impl Into<ElementId>, icon: AppIcon, title: &'static str) -> Button {
    Button::new(id)
        .icon(icon)
        .accessibility_label(title)
        .child(div().text_sm().child(title))
}

pub fn label(text: impl Into<SharedString>) -> Div {
    div()
        .px_2()
        .text_sm()
        .whitespace_nowrap()
        .child(text.into())
}

pub struct Cell {
    content: AnyElement,
    /// What Ctrl+C copies.
    text: SharedString,
}

impl Cell {
    pub fn new(content: impl IntoElement, text: impl Into<SharedString>) -> Self {
        Self {
            content: content.into_any_element(),
            text: text.into(),
        }
    }

    pub fn text(text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self::new(label(text.clone()), text)
    }

    pub fn empty() -> Self {
        Self::new(div(), "")
    }

    pub fn input(state: &Entity<InputState>, read_only: bool, cx: &App) -> Self {
        Self::new(input(state, read_only, cx), state.read(cx).value().clone())
    }

    pub fn select(
        state: &Entity<SelectState<Vec<SharedString>>>,
        read_only: bool,
        cx: &App,
    ) -> Self {
        Self::new(select(state, read_only, cx), selected(state, cx))
    }

    pub fn check(
        id: impl Into<ElementId>,
        checked: bool,
        read_only: bool,
        on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self::new(
            h_flex()
                .size_full()
                .justify_center()
                .child(check(id, checked, read_only, on_change)),
            if checked { "true" } else { "false" },
        )
    }
}

/// Read only, plain text: a disabled input is grey.
pub fn input(state: &Entity<InputState>, read_only: bool, cx: &App) -> AnyElement {
    if read_only {
        label(state.read(cx).value().clone()).into_any_element()
    } else {
        Input::new(state)
            .appearance(false)
            .small()
            .into_any_element()
    }
}

pub fn select(
    state: &Entity<SelectState<Vec<SharedString>>>,
    read_only: bool,
    cx: &App,
) -> AnyElement {
    if read_only {
        label(selected(state, cx)).into_any_element()
    } else {
        Select::new(state)
            .appearance(false)
            .small()
            .into_any_element()
    }
}

pub fn check(
    id: impl Into<ElementId>,
    checked: bool,
    read_only: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Checkbox {
    let checkbox = Checkbox::new(id).checked(checked);
    if read_only {
        checkbox
    } else {
        checkbox.on_change(on_change)
    }
}

fn selected(state: &Entity<SelectState<Vec<SharedString>>>, cx: &App) -> SharedString {
    state.read(cx).selected_value().cloned().unwrap_or_default()
}

pub struct GridState {
    selected: Option<(usize, usize)>,
    widths: HashMap<usize, f32>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Columns wider than the grid scroll sideways, the header with them.
    columns_scroll: ScrollHandle,
}

impl GridState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            selected: None,
            widths: HashMap::new(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            columns_scroll: ScrollHandle::new(),
        }
    }

    pub fn with_selection(row: usize, col: usize, cx: &mut Context<Self>) -> Self {
        Self {
            selected: Some((row, col)),
            ..Self::new(cx)
        }
    }

    fn step(&mut self, (rows, cols): (isize, isize), size: (usize, usize), cx: &mut Context<Self>) {
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let (row, col) = self.selected.unwrap_or((0, 0));
        let clamp = |at: usize, by: isize, len: usize| at.saturating_add_signed(by).min(len - 1);
        let row = clamp(row, rows, size.0);
        self.selected = Some((row, clamp(col, cols, size.1)));
        self.scroll.scroll_to_item(row);
        cx.notify();
    }

    pub fn selected_row(&self) -> Option<usize> {
        self.selected.map(|(row, _)| row)
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        cx.notify();
    }
}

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
    rows: Vec<Vec<Cell>>,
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

    pub fn rows(mut self, rows: impl IntoIterator<Item = Vec<Cell>>) -> Self {
        self.rows.extend(rows);
        self
    }

    pub fn on_add(
        mut self,
        title: &'static str,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_add = Some((title, Box::new(handler)));
        self
    }

    /// Asks [`Self::remove_question`] first.
    pub fn on_remove(
        mut self,
        title: &'static str,
        handler: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_remove = Some((title, Rc::new(handler)));
        self
    }

    pub fn remove_question(mut self, question: impl Into<SharedString>) -> Self {
        self.remove_question = question.into();
        self
    }

    pub fn tool(mut self, button: Button) -> Self {
        self.tools.push(button);
        self
    }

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
                            grid.scroll.scroll_to_item(rows_count);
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

        let focus = self.state.read(cx).focus.clone();
        let scroll = self.state.read(cx).scroll.clone();
        let columns_scroll = self.state.read(cx).columns_scroll.clone();
        let total_width = ROW_HEADER_WIDTH + widths.iter().sum::<f32>();
        let texts: Rc<Vec<Vec<SharedString>>> = Rc::new(
            self.rows
                .iter()
                .map(|cells| cells.iter().map(|cell| cell.text.clone()).collect())
                .collect(),
        );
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
                    |(col_ix, (cell, width))| {
                        let state = self.state.clone();
                        let focus = focus.clone();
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
                            // An input in the cell takes the focus after this.
                            .capture_any_mouse_down(move |_, window, cx| {
                                window.focus(&focus, cx);
                                state.update(cx, |grid, cx| {
                                    if grid.selected != Some((row_ix, col_ix)) {
                                        grid.selected = Some((row_ix, col_ix));
                                        cx.notify();
                                    }
                                })
                            })
                            .child(cell.content)
                    },
                ))
        });

        let size = (rows_count, self.columns.len());
        let state = self.state.clone();
        let copy = {
            let state = self.state.clone();
            move |cx: &mut App| {
                let text = state
                    .read(cx)
                    .selected
                    .and_then(|(row, col)| texts.get(row)?.get(col).cloned());
                if let Some(text) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                }
                cx.stop_propagation();
            }
        };
        let copy = Rc::new(copy);
        v_flex()
            .id(self.id)
            .track_focus(&focus)
            // Before a cell's input, which copies only its selection.
            .capture_action({
                let copy = copy.clone();
                move |_: &Copy, _, cx| copy(cx)
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                if keystroke.modifiers.secondary() && keystroke.key == "c" {
                    return copy(cx);
                }
                if keystroke.modifiers.modified() {
                    return;
                }
                let step = match keystroke.key.as_str() {
                    "up" => (-1, 0),
                    "down" => (1, 0),
                    "left" => (0, -1),
                    "right" => (0, 1),
                    _ => return,
                };
                state.update(cx, |grid, cx| grid.step(step, size, cx));
                cx.stop_propagation();
            })
            .min_h_0()
            .min_w_0()
            .border_1()
            .border_color(theme.border)
            .when(has_toolbar, |grid| {
                grid.child(bar.border_b_1().border_color(theme.border))
            })
            .child(
                div()
                    .id("columns")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_x_scroll()
                    .track_scroll(&columns_scroll)
                    // Out of the flow: the columns' width does not widen the form.
                    .child(
                        v_flex()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(px(total_width))
                            .min_w_full()
                            .child(header)
                            .child(
                                v_flex()
                                    .id("rows")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&scroll)
                                    .children(rows)
                                    .scrollbar(&scroll, ScrollbarAxis::Vertical),
                            ),
                    )
                    .scrollbar(&columns_scroll, ScrollbarAxis::Horizontal),
            )
            .refine_style(&self.style)
    }
}
