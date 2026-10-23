//! Convert to Value List: selected values as one quoted, separated list.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use wds_catalog::sql_edit::{ValueList, value_list};

use crate::register_dialog::field;
use crate::table_form::{Choice, choice, input, picked};

const WIDTH: f32 = 600.;
const PREVIEW_CHARS: usize = 4000;
const QUOTES: [(Option<char>, &str); 3] = [
    (Some('\''), "Single quotes ( ' )"),
    (Some('"'), "Double quotes ( \" )"),
    (None, "Nothing"),
];

struct Last(ValueList);

impl Global for Last {}

type Done = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub fn open(
    source: String,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let settings = cx
        .try_global::<Last>()
        .map_or_else(ValueList::default, |l| l.0.clone());
    let view = cx.new(|cx| ValueListDialog::new(source, settings, Rc::new(done), window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(560.);
        let confirm = view.clone();
        dialog
            .title("Convert to Value List")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
            .on_ok(move |_, window, cx| confirm.update(cx, |this, cx| this.finish(window, cx)))
    });
}

struct ValueListDialog {
    source: String,
    /// What the checkboxes set; the rest is read from the controls.
    settings: ValueList,
    quote: Choice,
    separator: Entity<InputState>,
    before: Entity<InputState>,
    after: Entity<InputState>,
    wrap: Entity<InputState>,
    done: Done,
    _subscriptions: Vec<Subscription>,
}

impl ValueListDialog {
    fn new(
        source: String,
        settings: ValueList,
        done: Done,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let labels: Vec<SharedString> = QUOTES.iter().map(|(_, label)| (*label).into()).collect();
        let current = QUOTES
            .iter()
            .find(|(quote, _)| *quote == settings.quote)
            .map_or(QUOTES[0].1, |(_, label)| label);
        let quote = choice(&labels, current, window, cx);
        let separator = input(&settings.separator, window, cx);
        let before = input(&settings.before, window, cx);
        let after = input(&settings.after, window, cx);
        let wrap = input(&settings.wrap.unwrap_or(80).to_string(), window, cx);
        let mut subscriptions =
            vec![cx.subscribe(&quote, |_, _, _: &SelectEvent<_>, cx| cx.notify())];
        for state in [&separator, &before, &after, &wrap] {
            subscriptions.push(cx.subscribe(state, |_, _, event, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }));
        }
        Self {
            source,
            settings,
            quote,
            separator,
            before,
            after,
            wrap,
            done,
            _subscriptions: subscriptions,
        }
    }

    fn read(&self, cx: &App) -> ValueList {
        let text = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let quote = picked(&self.quote, cx);
        ValueList {
            quote: QUOTES
                .iter()
                .find(|(_, label)| *label == quote)
                .map_or(Some('\''), |(quote, _)| *quote),
            separator: text(&self.separator),
            before: text(&self.before),
            after: text(&self.after),
            wrap: match self.settings.wrap {
                Some(_) => text(&self.wrap).trim().parse().ok().filter(|w| *w > 0),
                None => None,
            },
            ..self.settings.clone()
        }
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let settings = self.read(cx);
        let list = value_list(&self.source, &settings);
        cx.set_global(Last(settings));
        (self.done)(list, window, cx);
        true
    }

    fn check(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        set: fn(&mut ValueList, bool),
        cx: &Context<Self>,
    ) -> Checkbox {
        Checkbox::new(id)
            .label(label)
            .checked(checked)
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                set(&mut this.settings, *checked);
                cx.notify();
            }))
    }
}

impl Render for ValueListDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.settings.clone();
        let mut preview = value_list(&self.source, &self.read(cx));
        if preview.len() > PREVIEW_CHARS {
            let end = preview.floor_char_boundary(PREVIEW_CHARS);
            preview.truncate(end);
            preview.push('…');
        }
        let splits = h_flex()
            .gap_4()
            .flex_wrap()
            .child(self.check(
                "vl-lines",
                "Line breaks",
                s.on_lines,
                |s, on| s.on_lines = on,
                cx,
            ))
            .child(self.check(
                "vl-commas",
                "Commas",
                s.on_commas,
                |s, on| s.on_commas = on,
                cx,
            ))
            .child(self.check(
                "vl-semicolons",
                "Semicolons",
                s.on_semicolons,
                |s, on| s.on_semicolons = on,
                cx,
            ))
            .child(self.check("vl-tabs", "Tabs", s.on_tabs, |s, on| s.on_tabs = on, cx))
            .child(self.check(
                "vl-spaces",
                "Spaces",
                s.on_spaces,
                |s, on| s.on_spaces = on,
                cx,
            ));
        let wrap = h_flex()
            .gap_2()
            .text_sm()
            .child(self.check(
                "vl-wrap",
                "Wrap lines at",
                s.wrap.is_some(),
                |s, on| s.wrap = on.then_some(80),
                cx,
            ))
            .child(
                div()
                    .w(px(70.))
                    .child(Input::new(&self.wrap).disabled(s.wrap.is_none())),
            )
            .child("characters");
        let theme = cx.theme();
        v_flex()
            .w_full()
            .pt_1()
            .gap_3()
            .child(field("Values end at:", splits))
            .child(field("Quote values with:", Select::new(&self.quote)))
            .child(field(
                "",
                self.check(
                    "vl-numbers",
                    "Leave numbers unquoted",
                    s.bare_numbers,
                    |s, on| s.bare_numbers = on,
                    cx,
                ),
            ))
            .child(field("Between values:", Input::new(&self.separator)))
            .child(field("Before the list:", Input::new(&self.before)))
            .child(field("After the list:", Input::new(&self.after)))
            .child(field("", wrap))
            .child(
                field(
                    "Preview:",
                    div()
                        .id("value-list-preview")
                        .h(px(120.))
                        .p_2()
                        .border_1()
                        .border_color(theme.border)
                        .rounded(theme.radius)
                        .font_family(theme.mono_font_family.clone())
                        .text_sm()
                        .overflow_y_scrollbar()
                        .child(preview),
                )
                .items_start(),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(div().flex_1())
                    .child(
                        Button::new("value-list-ok")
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
                        Button::new("value-list-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
