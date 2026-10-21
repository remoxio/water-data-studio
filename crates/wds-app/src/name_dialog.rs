//! Asks for a name, such as a server group's.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

use crate::message::Message;
use crate::register_dialog::field;

const WIDTH: f32 = 440.;

/// `done` gets the name typed; an `Err` is shown and the dialog stays.
type Done = Rc<dyn Fn(String, &mut Window, &mut App) -> Result<(), String>>;

pub fn open(
    title: &'static str,
    label: &'static str,
    value: &str,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(String, &mut Window, &mut App) -> Result<(), String> + 'static,
) {
    let value = value.to_owned();
    let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
    let view = cx.new(|_| NameDialog {
        title,
        label,
        input: input.clone(),
        done: Rc::new(done),
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(200.);
        let confirm = view.clone();
        dialog
            .title(title)
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
            .on_ok(move |_, window, cx| confirm.update(cx, |this, cx| this.finish(window, cx)))
    });
    input.update(cx, |input, cx| input.focus(window, cx));
}

struct NameDialog {
    title: &'static str,
    label: &'static str,
    input: Entity<InputState>,
    done: Done,
}

impl NameDialog {
    /// Whether the dialog may close.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let name = self.input.read(cx).value().trim().to_owned();
        match (self.done)(name, window, cx) {
            Ok(()) => true,
            Err(err) => {
                Message::error(self.title, err).show(window, cx);
                false
            }
        }
    }
}

impl Render for NameDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Room above the field for its focus ring.
        v_flex()
            .w_full()
            .pt_1()
            .gap_3()
            .child(field(self.label, Input::new(&self.input)))
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1())
                    .child(
                        Button::new("name-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.finish(window, cx) {
                                    window.close_dialog(cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("name-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
