//! Help › Keyboard shortcuts: every command under the menu it is in, with
//! its keys in the chosen profile, which a double click changes; and the
//! editor's own keys.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IndexPath, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::icons::AppIcon;
use crate::keymap::{self, Keymap, Os, PROFILES, Place, Profile};
use crate::message::Message;
use crate::property_grid::{Property, PropertyGrid, PropertyGridState};
use crate::work_area::{Document, DocumentEvent};

/// The editor's own keys, which stay.
const EDITOR: &[(&str, &str)] = &[
    ("Indent", "tab"),
    ("Indent", "secondary-]"),
    ("Outdent", "shift-tab"),
    ("Outdent", "secondary-["),
    ("Previous Word", WORD_LEFT),
    ("Next Word", WORD_RIGHT),
    ("Select to Previous Word", SELECT_WORD_LEFT),
    ("Select to Next Word", SELECT_WORD_RIGHT),
    ("Delete Previous Word", WORD_BACKSPACE),
    ("Delete Next Word", WORD_DELETE),
    ("Start of Line", "home"),
    ("End of Line", "end"),
    ("Select to Start of Line", "shift-home"),
    ("Select to End of Line", "shift-end"),
    ("Start of Text", TEXT_START),
    ("End of Text", TEXT_END),
    ("Select to Start of Text", SELECT_TEXT_START),
    ("Select to End of Text", SELECT_TEXT_END),
    ("Add Cursor Above", ADD_CURSOR_ABOVE),
    ("Add Cursor Below", ADD_CURSOR_BELOW),
];

#[cfg(target_os = "macos")]
const WORD_LEFT: &str = "alt-left";
#[cfg(not(target_os = "macos"))]
const WORD_LEFT: &str = "ctrl-left";
#[cfg(target_os = "macos")]
const WORD_RIGHT: &str = "alt-right";
#[cfg(not(target_os = "macos"))]
const WORD_RIGHT: &str = "ctrl-right";
#[cfg(target_os = "macos")]
const SELECT_WORD_LEFT: &str = "alt-shift-left";
#[cfg(not(target_os = "macos"))]
const SELECT_WORD_LEFT: &str = "ctrl-shift-left";
#[cfg(target_os = "macos")]
const SELECT_WORD_RIGHT: &str = "alt-shift-right";
#[cfg(not(target_os = "macos"))]
const SELECT_WORD_RIGHT: &str = "ctrl-shift-right";
#[cfg(target_os = "macos")]
const WORD_BACKSPACE: &str = "alt-backspace";
#[cfg(not(target_os = "macos"))]
const WORD_BACKSPACE: &str = "ctrl-backspace";
#[cfg(target_os = "macos")]
const WORD_DELETE: &str = "alt-delete";
#[cfg(not(target_os = "macos"))]
const WORD_DELETE: &str = "ctrl-delete";
#[cfg(target_os = "macos")]
const TEXT_START: &str = "cmd-up";
#[cfg(not(target_os = "macos"))]
const TEXT_START: &str = "ctrl-home";
#[cfg(target_os = "macos")]
const TEXT_END: &str = "cmd-down";
#[cfg(not(target_os = "macos"))]
const TEXT_END: &str = "ctrl-end";
#[cfg(target_os = "macos")]
const SELECT_TEXT_START: &str = "cmd-shift-up";
#[cfg(not(target_os = "macos"))]
const SELECT_TEXT_START: &str = "ctrl-shift-home";
#[cfg(target_os = "macos")]
const SELECT_TEXT_END: &str = "cmd-shift-down";
#[cfg(not(target_os = "macos"))]
const SELECT_TEXT_END: &str = "ctrl-shift-end";
#[cfg(target_os = "windows")]
const ADD_CURSOR_ABOVE: &str = "ctrl-alt-up";
#[cfg(target_os = "macos")]
const ADD_CURSOR_ABOVE: &str = "cmd-alt-up";
#[cfg(target_os = "linux")]
const ADD_CURSOR_ABOVE: &str = "shift-alt-up";
#[cfg(target_os = "windows")]
const ADD_CURSOR_BELOW: &str = "ctrl-alt-down";
#[cfg(target_os = "macos")]
const ADD_CURSOR_BELOW: &str = "cmd-alt-down";
#[cfg(target_os = "linux")]
const ADD_CURSOR_BELOW: &str = "shift-alt-down";

/// `ctrl-k ctrl-0` as people write it: Ctrl+K, Ctrl+0.
pub fn keys_text(keys: &str) -> String {
    let mac = Os::current() == Os::Mac;
    keys.split_whitespace()
        .map(|stroke| {
            let mut rest = stroke;
            let mut parts = Vec::new();
            // `ctrl--` is the minus key.
            while let Some((modifier, after)) = rest.split_once('-')
                && !after.is_empty()
            {
                let name = match modifier {
                    "secondary" if mac => "Cmd",
                    "secondary" | "ctrl" => "Ctrl",
                    "alt" if mac => "Option",
                    "alt" => "Alt",
                    "shift" => "Shift",
                    "cmd" | "super" | "win" if mac => "Cmd",
                    "cmd" | "super" | "win" => "Super",
                    "fn" => "Fn",
                    _ => break,
                };
                parts.push(name.to_owned());
                rest = after;
            }
            parts.push(key_name(rest));
            parts.join("+")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn key_name(key: &str) -> String {
    match key {
        "enter" => "Enter".into(),
        "escape" => "Esc".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Delete".into(),
        "insert" => "Insert".into(),
        "space" => "Space".into(),
        "tab" => "Tab".into(),
        "home" => "Home".into(),
        "end" => "End".into(),
        "pageup" => "Page Up".into(),
        "pagedown" => "Page Down".into(),
        "pause" => "Pause".into(),
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        key => key.to_uppercase(),
    }
}

/// Several keys, each as people write it.
pub fn all_keys_text(keys: &[String]) -> String {
    keys.iter()
        .map(|keys| keys_text(keys))
        .collect::<Vec<_>>()
        .join("   or   ")
}

/// The profile and the main commands' keys, for the AI assistant.
pub fn summary(cx: &App) -> String {
    use crate::menus::{
        Execute, KeyboardShortcuts, QueryAnalyzer, ResultsGrid, ResultsText, ResultsToggle,
        SaveResults, ShowSettings,
    };
    let keymap = cx.global::<Keymap>();
    let actions: [&dyn Action; 8] = [
        &QueryAnalyzer,
        &Execute,
        &ResultsGrid,
        &ResultsText,
        &ResultsToggle,
        &SaveResults,
        &ShowSettings,
        &KeyboardShortcuts,
    ];
    let keys: Vec<String> = actions
        .into_iter()
        .filter_map(|action| {
            let ix = keymap.index_of(action)?;
            let (group, label) = &keymap.commands[ix].entries[0];
            match keymap.keys[ix].as_slice() {
                [] => None,
                keys => Some(format!(
                    "{group} › {label}: {}",
                    keys.iter()
                        .map(|keys| keys_text(keys))
                        .collect::<Vec<_>>()
                        .join(" or ")
                )),
            }
        })
        .collect();
    let changed = match keymap.custom() {
        true => ", with the user's changes",
        false => "",
    };
    format!(
        "Keyboard shortcuts: the {} profile{changed}. {}.",
        keymap.profile.name(),
        keys.join("; ")
    )
}

/// One row: a command, or one of the editor's own keys.
struct Row {
    label: SharedString,
    keys: String,
    place: SharedString,
    command: Option<usize>,
    changed: bool,
}

type ProfileSelect = Entity<SelectState<SearchableVec<&'static str>>>;

pub struct ShortcutsView {
    profile: ProfileSelect,
    search: Entity<InputState>,
    grid: Entity<PropertyGridState>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ShortcutsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = cx.global::<Keymap>().profile as usize;
        let profile = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(PROFILES.to_vec()),
                Some(IndexPath::new(current)),
                window,
                cx,
            )
        });
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscriptions = vec![
            cx.subscribe(&profile, |_, _, event, cx| {
                if let SelectEvent::Confirm(Some(name)) = event {
                    keymap::set_profile(Profile::named(name), cx);
                }
            }),
            cx.subscribe(&search, |_, _, event, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            // Settings may pick another profile.
            cx.observe_global_in::<Keymap>(window, |this, window, cx| {
                let current = cx.global::<Keymap>().profile as usize;
                this.profile.update(cx, |select, cx| {
                    if select.selected_index(cx).map(|ix| ix.row) != Some(current) {
                        select.set_selected_index(Some(IndexPath::new(current)), window, cx);
                    }
                });
                cx.notify();
            }),
        ];
        Self {
            profile,
            search,
            grid: cx.new(|_| PropertyGridState::new(true)),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn groups(&self, cx: &App) -> Vec<(SharedString, Vec<Row>)> {
        let keymap = cx.global::<Keymap>();
        let mut groups: Vec<(SharedString, Vec<Row>)> = keymap
            .groups
            .iter()
            .map(|group| (group.clone(), Vec::new()))
            .collect();
        let mut add = |group: &SharedString, row: Row| match groups
            .iter_mut()
            .find(|(name, _)| name == group)
        {
            Some((_, rows)) => rows.push(row),
            None => groups.push((group.clone(), vec![row])),
        };
        for (ix, command) in keymap.commands.iter().enumerate() {
            if command.pending {
                continue;
            }
            // Without keys of its own, those GPUI Kit gives it, as Copy's.
            let (keys, place) = match &keymap.keys[ix] {
                keys if keys.is_empty() => match keymap::built_in(command.action.as_ref(), cx) {
                    built_in if built_in.is_empty() => (Vec::new(), command.place),
                    built_in => (built_in, Place::Editor),
                },
                keys => (keys.clone(), command.place),
            };
            for (group, label) in &command.entries {
                add(
                    group,
                    Row {
                        label: label.clone(),
                        keys: all_keys_text(&keys),
                        place: format!("{} Double-click to change its keys.", place.text()).into(),
                        command: Some(ix),
                        changed: keymap.changed(ix),
                    },
                );
            }
        }
        let editor: SharedString = "Editor".into();
        for (label, keys) in EDITOR {
            add(
                &editor,
                Row {
                    label: (*label).into(),
                    keys: keys_text(&keymap::normal(keys, Os::current())),
                    place: "In an editor. These keys stay as they are.".into(),
                    command: None,
                    changed: false,
                },
            );
        }
        // An editor command's keys in one row.
        for (_, rows) in &mut groups {
            let mut merged: Vec<Row> = Vec::new();
            for row in rows.drain(..) {
                match merged.iter_mut().find(|other| {
                    other.command.is_none() && row.command.is_none() && other.label == row.label
                }) {
                    Some(other) => other.keys = format!("{}   or   {}", other.keys, row.keys),
                    None => merged.push(row),
                }
            }
            *rows = merged;
        }
        let query = self.search.read(cx).value().to_lowercase();
        if !query.is_empty() {
            for (group, rows) in &mut groups {
                let in_group = group.to_lowercase().contains(&query);
                rows.retain(|row| {
                    in_group
                        || row.label.to_lowercase().contains(&query)
                        || row.keys.to_lowercase().contains(&query)
                });
            }
        }
        groups.retain(|(_, rows)| !rows.is_empty());
        groups
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.global::<Keymap>().profile.name();
        let text = format!("Drop your changes and take {name}'s keys again?");
        Message::question("Keyboard shortcuts", text).ask(window, cx, |answer, _, cx| {
            if answer == Some(0) {
                keymap::reset(cx);
            }
        });
    }
}

impl EventEmitter<DocumentEvent> for ShortcutsView {}

impl Focusable for ShortcutsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for ShortcutsView {
    fn title(&self, _: &App) -> SharedString {
        "Keyboard shortcuts".into()
    }
}

impl Render for ShortcutsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keymap = cx.global::<Keymap>();
        let custom = keymap.custom();
        let name = keymap.profile.name();
        let muted = cx.theme().muted_foreground;
        let grid = self.groups(cx).into_iter().fold(
            PropertyGrid::new("shortcuts", &self.grid).label_width(280.),
            |grid, (group, rows)| {
                grid.group(
                    group,
                    rows.into_iter().map(|row| {
                        let keys = h_flex().gap_2().child(row.keys).when(row.changed, |keys| {
                            keys.child(div().text_xs().text_color(muted).child("changed"))
                        });
                        let property = Property::new(row.label, row.place, keys);
                        match row.command {
                            Some(ix) => property.on_open(move |window, cx| {
                                crate::keys_dialog::open(ix, window, cx)
                            }),
                            None => property.disabled(true),
                        }
                    }),
                )
            },
        );
        v_flex()
            .size_full()
            .p_2()
            .gap_2()
            .track_focus(&self.focus)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child("Profile")
                    .child(
                        div()
                            .w(px(280.))
                            .flex_none()
                            .child(Select::new(&self.profile).small()),
                    )
                    .child(
                        Button::new("reset-keys")
                            .small()
                            .outline()
                            .flex_none()
                            .label(format!("Reset to {name}"))
                            .disabled(!custom)
                            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        div().w(px(240.)).flex_none().child(
                            Input::new(&self.search)
                                .small()
                                .prefix(Icon::new(AppIcon::Search).small()),
                        ),
                    ),
            )
            .child(grid.flex_1())
    }
}

#[cfg(test)]
mod tests {
    use super::keys_text;

    #[test]
    fn keys_as_people_write_them() {
        assert_eq!(keys_text("ctrl-k ctrl-0"), "Ctrl+K, Ctrl+0");
        assert_eq!(keys_text("ctrl-alt--"), "Ctrl+Alt+-");
        assert_eq!(keys_text("ctrl-shift-["), "Ctrl+Shift+[");
        assert_eq!(keys_text("f5"), "F5");
        assert_eq!(keys_text("shift-f3"), "Shift+F3");
        assert_eq!(keys_text("ctrl-space"), "Ctrl+Space");
        assert_eq!(keys_text("alt-pause"), "Alt+Pause");
    }
}
