//! Tree rows that expand by the chevron or a double click, not a single click,
//! and that can be dragged into a query.

use std::rc::Rc;

use gpui_kit::component::list::ListItem;
use gpui_kit::component::tree::TreeEntry;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::icons::AppIcon;

pub enum Click {
    /// Pressed, with the keys held.
    Select(Modifiers),
    /// Released over the row.
    Release,
    /// Expand (`true`) or collapse.
    Toggle(bool),
    /// Double-clicked, and not a folder.
    Open,
}

/// What a row does with dragged objects dropped on it.
pub type OnDrop = Rc<dyn Fn(&DraggedObjects, &mut Window, &mut App)>;

/// Selected tree objects being dragged: their names, comma separated.
#[derive(Clone)]
pub struct DraggedObjects {
    pub text: SharedString,
    /// The servers among them, which a server group takes.
    pub servers: Vec<SharedString>,
    /// The server groups among them, which another group takes.
    pub groups: Vec<SharedString>,
    /// A file from the Files panel, whose text a Query Analyzer takes.
    pub file: Option<std::path::PathBuf>,
}

impl DraggedObjects {
    /// Whether a server group takes any of them.
    fn moves(&self) -> bool {
        !self.servers.is_empty() || !self.groups.is_empty()
    }
}

impl Render for DraggedObjects {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .max_w(px(360.))
            .px_2()
            .py_1()
            .text_sm()
            .text_ellipsis()
            .whitespace_nowrap()
            .overflow_hidden()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .shadow_md()
            .child(self.text.clone())
    }
}

/// Handles the left button itself, so GPUI Kit's click (select and toggle)
/// does not run.
#[allow(clippy::too_many_arguments)]
pub fn tree_row(
    ix: usize,
    entry: &TreeEntry,
    selected: bool,
    content: impl IntoElement,
    drag: Option<DraggedObjects>,
    on_drop: Option<OnDrop>,
    on_click: impl Fn(Click, &mut Window, &mut App) + 'static,
    cx: &App,
) -> ListItem {
    let on_click = Rc::new(on_click);
    let on_chevron = on_click.clone();
    let on_release = on_click.clone();
    let folder = entry.is_folder();
    let expanded = entry.is_expanded();
    let slot = div().w(px(14.)).flex_none().flex().justify_center();
    let chevron = if folder {
        let icon = if expanded {
            AppIcon::ChevronDown
        } else {
            AppIcon::ChevronRight
        };
        slot.child(
            Icon::new(icon)
                .xsmall()
                .text_color(cx.theme().muted_foreground),
        )
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            on_chevron(Click::Toggle(!expanded), window, cx);
        })
    } else {
        slot
    };
    ListItem::new(("tree-row", ix))
        .selected(selected)
        .pl(px(4.) + px(16.) * entry.depth() as f32)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            on_click(Click::Select(event.modifiers), window, cx);
            match (folder, event.click_count) {
                (true, 2) => on_click(Click::Toggle(!expanded), window, cx),
                (false, 2) => on_click(Click::Open, window, cx),
                _ => {}
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, window, cx| {
            on_release(Click::Release, window, cx)
        })
        // Takes dragged servers and server groups, as a server group does.
        .when_some(on_drop, |row, on_drop| {
            row.drag_over::<DraggedObjects>(|style, drag, _, cx| {
                if drag.moves() {
                    style.bg(cx.theme().drop_target)
                } else {
                    style
                }
            })
            .on_drop(move |drag: &DraggedObjects, window, cx| {
                if drag.moves() {
                    on_drop(drag, window, cx)
                }
            })
        })
        .child(
            h_flex()
                .id(("tree-row-content", ix))
                .gap_1p5()
                .child(chevron)
                .child(content)
                .when_some(drag, |row, drag| {
                    row.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                }),
        )
}
