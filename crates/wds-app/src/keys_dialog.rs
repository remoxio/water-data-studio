//! Changes a command's keys: those it has, and new ones pressed in a box,
//! which takes them before any command does.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::icons::AppIcon;
use crate::keymap::{self, Keymap, Os, Place};
use crate::shortcuts::keys_text;

const WIDTH: f32 = 560.;

pub fn open(ix: usize, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| KeysDialog::new(ix, cx));
    let focus = view.read(cx).press.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(360.);
        let save = view.clone();
        dialog
            .title("Keyboard Shortcut")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
            .on_ok(move |_, _, cx| {
                save.update(cx, |this, cx| this.save(cx));
                true
            })
    });
    // After the dialog takes the focus.
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
}

struct KeysDialog {
    ix: usize,
    keys: Vec<String>,
    /// The keystrokes pressed in the box: one, or two for a chord.
    pressed: Vec<String>,
    press: FocusHandle,
    _intercept: Subscription,
}

/// "Query › Execute".
fn name(keymap: &Keymap, ix: usize) -> String {
    let (group, label) = &keymap.commands[ix].entries[0];
    format!("{group} › {label}")
}

fn short(place: Place) -> &'static str {
    match place {
        Place::Anywhere => "anywhere",
        Place::QueryWindow => "in a Query Analyzer",
        Place::Documents => "in Query Analyzers and text editors",
        Place::ServerTree => "in the Servers panel",
        Place::FileTree => "in the Files panel",
        Place::Editor => "in editors and fields",
        Place::Grid => "in grids",
        Place::Diagram => "in ER diagrams",
    }
}

/// A keystroke as kept, if it may be (part of) a shortcut. A shortcut
/// starts with a modifier or a key that types nothing, as F5 or Insert.
fn keystroke(keystroke: &Keystroke, first: bool) -> Option<String> {
    let key = keystroke.key.as_str();
    let modifiers = &keystroke.modifiers;
    let held = modifiers.control || modifiers.alt || modifiers.platform || modifiers.function;
    let modifier = matches!(
        key,
        "" | "shift" | "control" | "alt" | "platform" | "function" | "capslock"
    );
    let plain_ok = key
        .strip_prefix('f')
        .is_some_and(|n| n.parse::<u8>().is_ok())
        || matches!(
            key,
            "insert" | "delete" | "pause" | "home" | "end" | "pageup" | "pagedown"
        );
    let bare = !held && !modifiers.shift;
    if modifier
        || (bare && matches!(key, "escape" | "tab" | "enter"))
        || (first && !held && !plain_ok)
    {
        return None;
    }
    Some(keymap::normal(&keystroke.unparse(), Os::current()))
}

impl KeysDialog {
    fn new(ix: usize, cx: &mut Context<Self>) -> Self {
        let press = cx.focus_handle();
        let this = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes({
            let press = press.clone();
            move |event, window, cx| {
                if !press.is_focused(window) {
                    return;
                }
                let first = this
                    .read_with(cx, |this, _| this.pressed.len() != 1)
                    .unwrap_or(true);
                let Some(stroke) = keystroke(&event.keystroke, first) else {
                    return;
                };
                cx.stop_propagation();
                let _ = this.update(cx, |this, cx| {
                    if this.pressed.len() != 1 {
                        this.pressed.clear();
                    }
                    this.pressed.push(stroke);
                    cx.notify();
                });
            }
        });
        Self {
            ix,
            keys: cx.global::<Keymap>().keys[ix].clone(),
            pressed: Vec::new(),
            press,
            _intercept: intercept,
        }
    }

    fn pressed(&self) -> Option<String> {
        (!self.pressed.is_empty()).then(|| self.pressed.join(" "))
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        if let Some(keys) = self.pressed()
            && !self.keys.contains(&keys)
        {
            self.keys.push(keys);
        }
        self.pressed.clear();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(keys) = self.pressed()
            && !self.keys.contains(&keys)
        {
            self.keys.push(keys);
        }
        if self.keys != cx.global::<Keymap>().keys[self.ix] {
            keymap::set_keys(self.ix, self.keys.clone(), cx);
        }
    }

    /// What saving does with these keys elsewhere, and what the system
    /// does with them.
    fn notes(&self, cx: &App) -> Vec<String> {
        let keymap = cx.global::<Keymap>();
        let command = &keymap.commands[self.ix];
        let os = Os::current();
        let mut notes = Vec::new();
        for keys in self.keys.iter().chain(self.pressed().as_ref()) {
            let text = keys_text(keys);
            for (other, theirs) in keymap.keys.iter().enumerate() {
                let them = &keymap.commands[other];
                if other == self.ix || !theirs.contains(keys) || !them.place.overlaps(command.place)
                {
                    continue;
                }
                notes.push(match them.place == command.place {
                    true => format!("{text}: taken from {}.", name(keymap, other)),
                    false => format!(
                        "{text}: also {}, {}.",
                        name(keymap, other),
                        short(them.place)
                    ),
                });
            }
            if let Some(taken) = keymap::taken(keys, os)
                && taken.owner != Some(command.id.as_ref())
            {
                notes.push(match taken.always {
                    true => format!("{text}: {} Water Data Studio does not get it.", taken.why),
                    false => format!("{text}: {}", taken.why),
                });
            }
        }
        notes
    }
}

impl Render for KeysDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keymap = cx.global::<Keymap>();
        let command = &keymap.commands[self.ix];
        let defaults = keymap.defaults[self.ix].clone();
        let title = name(keymap, self.ix);
        let place = command.place.text();
        let theme = cx.theme();
        let focused = self.press.is_focused(window);
        let pressed = self.pressed();
        let can_add = pressed
            .as_ref()
            .is_some_and(|keys| !self.keys.contains(keys));
        let notes = self.notes(cx);
        let section = |label: &'static str| {
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label)
        };
        v_flex()
            .w_full()
            .gap_3()
            .child(
                v_flex()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(place),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(section("Keys"))
                    .when(self.keys.is_empty(), |list| {
                        list.child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("None"),
                        )
                    })
                    .children(self.keys.iter().enumerate().map(|(ix, keys)| {
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(div().flex_1().child(keys_text(keys)))
                            .child(
                                Button::new(("remove-keys", ix))
                                    .ghost()
                                    .xsmall()
                                    .icon(AppIcon::X)
                                    .tooltip("Remove")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.keys.remove(ix);
                                        cx.notify();
                                    })),
                            )
                    })),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(section("New keys"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .id("press-keys")
                                    .flex_1()
                                    .h(px(28.))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .text_sm()
                                    .border_1()
                                    .rounded(theme.radius)
                                    .border_color(match focused {
                                        true => theme.ring,
                                        false => theme.input,
                                    })
                                    .track_focus(&self.press)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            window.focus(&this.press, cx);
                                            cx.notify();
                                        }),
                                    )
                                    .map(|field| match &pressed {
                                        Some(keys) => field.child(keys_text(keys)),
                                        None => field.text_color(theme.muted_foreground).child(
                                            match focused {
                                                true => "Press the keys",
                                                false => "Click here, then press the keys",
                                            },
                                        ),
                                    }),
                            )
                            .child(
                                Button::new("clear-keys")
                                    .ghost()
                                    .small()
                                    .icon(AppIcon::X)
                                    .tooltip("Clear")
                                    .disabled(pressed.is_none())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.pressed.clear();
                                        window.focus(&this.press, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("add-keys")
                                    .outline()
                                    .small()
                                    .label("Add")
                                    .disabled(!can_add)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add(cx);
                                        window.focus(&this.press, cx);
                                    })),
                            ),
                    )
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        "A second key pressed after the first makes a chord, as Ctrl+K, Ctrl+S.",
                    )),
            )
            .when(!notes.is_empty(), |el| {
                el.child(v_flex().gap_1().children(notes.into_iter().map(|note| {
                    h_flex()
                        .gap_2()
                        .items_start()
                        .text_sm()
                        .child(
                            Icon::new(AppIcon::TriangleAlert)
                                .small()
                                .text_color(theme.warning),
                        )
                        .child(div().flex_1().child(note))
                })))
            })
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        Button::new("profile-keys")
                            .outline()
                            .label(format!("{}'s Keys", keymap.profile.name()))
                            .disabled(self.keys == defaults)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.keys = defaults.clone();
                                this.pressed.clear();
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("keys-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save(cx);
                                window.close_dialog(cx);
                            })),
                    )
                    .child(
                        Button::new("keys-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
