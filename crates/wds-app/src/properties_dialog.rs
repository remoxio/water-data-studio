//! Edits a column's extended properties: names and values.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use crate::grid::{Cell, EditGrid, GridState};

const WIDTH: f32 = 620.;
const BODY_HEIGHT: f32 = 360.;

type Properties = Vec<(String, String)>;
type Done = Rc<RefCell<Option<Box<dyn FnOnce(Properties, &mut Window, &mut App)>>>>;

/// `done` gets the properties with a name, in order.
pub fn open(
    properties: &[(String, String)],
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Properties, &mut Window, &mut App) + 'static,
) {
    let done: Done = Rc::new(RefCell::new(Some(Box::new(done))));
    let view = cx.new(|cx| PropertiesDialog::new(properties, done, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title("Extended Properties")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

struct PropertiesDialog {
    rows: Vec<(Entity<InputState>, Entity<InputState>)>,
    grid: Entity<GridState>,
    done: Done,
}

impl PropertiesDialog {
    fn new(
        properties: &[(String, String)],
        done: Done,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut dialog = Self {
            rows: Vec::new(),
            grid: cx.new(GridState::new),
            done,
        };
        for (name, value) in properties {
            dialog.add(name, value, window, cx);
        }
        dialog
    }

    fn add(&mut self, name: &str, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = |text: &str, window: &mut Window, cx: &mut Context<Self>| {
            let text = text.to_owned();
            cx.new(|cx| InputState::new(window, cx).default_value(text))
        };
        let row = (input(name, window, cx), input(value, window, cx));
        self.rows.push(row);
    }

    fn ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let properties = self
            .rows
            .iter()
            .map(|(name, value)| (text(name), text(value)))
            .filter(|(name, _)| !name.is_empty())
            .collect();
        if let Some(done) = self.done.borrow_mut().take() {
            done(properties, window, cx);
        }
        window.close_dialog(cx);
    }
}

impl Render for PropertiesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self
            .rows
            .iter()
            .map(|(name, value)| vec![Cell::input(name, false, cx), Cell::input(value, false, cx)]);
        let selected = self
            .grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.rows.get(row));
        let question = match selected {
            Some((name, _)) => format!("Remove the property \"{}\"?", name.read(cx).value()),
            None => String::new(),
        };
        let grid = EditGrid::new("extended-properties", &self.grid)
            .column("Name", 200.)
            .column("Value", 320.)
            .rows(rows)
            .editable(true)
            .on_add(
                "Add property",
                cx.listener(|this, _, window, cx| {
                    this.add("", "", window, cx);
                    cx.notify();
                }),
            )
            .on_remove(
                "Remove property",
                cx.listener(|this, row: &usize, _, cx| {
                    if *row < this.rows.len() {
                        this.rows.remove(*row);
                    }
                    cx.notify();
                }),
            )
            .remove_question(question);
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(grid.flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1())
                    .child(
                        Button::new("properties-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.ok(window, cx))),
                    )
                    .child(
                        Button::new("properties-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
