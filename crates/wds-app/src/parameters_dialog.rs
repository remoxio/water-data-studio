//! Asks for the values of a run's parameters, filled with the values they
//! were given last.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

const WIDTH: f32 = 520.;
const LIST_HEIGHT: f32 = 360.;

/// The values given last, by parameter.
#[derive(Default)]
struct Given(HashMap<String, String>);

impl Global for Given {}

type Done = Rc<dyn Fn(HashMap<String, String>, &mut Window, &mut App)>;

/// `done` gets each parameter's value, by its name.
pub fn open(
    names: Vec<String>,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(HashMap<String, String>, &mut Window, &mut App) + 'static,
) {
    let given = cx.default_global::<Given>().0.clone();
    let inputs: Vec<(String, Entity<InputState>)> = names
        .into_iter()
        .map(|name| {
            let value = given.get(&name).cloned().unwrap_or_default();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            (name, input)
        })
        .collect();
    let first = inputs.first().map(|(_, input)| input.clone());
    let view = cx.new(|_| ParametersDialog {
        inputs,
        done: Rc::new(done),
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(LIST_HEIGHT + 160.);
        let confirm = view.clone();
        dialog
            .title("Parameters")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                confirm.update(cx, |this, cx| this.finish(window, cx));
                true
            })
    });
    if let Some(first) = first {
        window.defer(cx, move |window, cx| {
            first.update(cx, |input, cx| input.focus(window, cx))
        });
    }
}

struct ParametersDialog {
    inputs: Vec<(String, Entity<InputState>)>,
    done: Done,
}

impl ParametersDialog {
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values: HashMap<String, String> = self
            .inputs
            .iter()
            .map(|(name, input)| (name.clone(), input.read(cx).value().to_string()))
            .collect();
        cx.default_global::<Given>().0.extend(values.clone());
        (self.done)(values, window, cx);
    }
}

impl Render for ParametersDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let rows = self.inputs.iter().map(|(name, input)| {
            h_flex()
                .gap_3()
                .child(
                    div()
                        .w(px(150.))
                        .flex_none()
                        .text_sm()
                        .truncate()
                        .child(name.clone()),
                )
                .child(div().flex_1().min_w_0().child(Input::new(input)))
        });
        v_flex()
            .w_full()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Values go into the SQL as written: put text in quotes, as 'text'."),
            )
            .child(
                div().max_h(px(LIST_HEIGHT)).child(
                    v_flex()
                        .id("parameters")
                        .pt_1()
                        .pr_3()
                        .gap_2()
                        .max_h(px(LIST_HEIGHT))
                        .overflow_y_scrollbar()
                        .children(rows),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1())
                    .child(
                        Button::new("parameters-execute")
                            .primary()
                            .label("Execute")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.close_dialog(cx);
                                this.finish(window, cx);
                            })),
                    )
                    .child(
                        Button::new("parameters-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
