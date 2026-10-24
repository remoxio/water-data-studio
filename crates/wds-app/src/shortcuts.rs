//! Help › Keyboard shortcuts: every shortcut, under the menu its command
//! is in, and the editor's and grids' own.

use gpui_kit::component::v_flex;
use gpui_kit::*;

use crate::menus::{QUERY_WINDOW, SERVER_TREE};
use crate::property_grid::{Property, PropertyGrid, PropertyGridState};
use crate::work_area::{Document, DocumentEvent};

/// A command's shortcut, as the menus bind it.
pub struct Shortcut {
    /// "Edit › Code Folding"; a group of its own for keys of no menu.
    pub group: SharedString,
    pub label: SharedString,
    /// As a key binding writes them; empty for those the command has
    /// elsewhere, as the editor's Undo.
    pub keys: String,
    /// The key context it works in.
    pub context: Option<&'static str>,
    pub action: Option<Box<dyn Action>>,
}

/// The shortcuts, as the menus were built.
#[derive(Default)]
pub struct Shortcuts(pub Vec<Shortcut>);

impl Global for Shortcuts {}

/// Keys of no menu: the server tree's, the grids', the editor's own.
pub const OTHERS: &[(&str, &str, &str, Option<&str>)] = &[
    ("Servers Panel", "Refresh", "f5", Some(SERVER_TREE)),
    ("Grids", "Copy", "secondary-c", Some("DataTable")),
    (
        "Grids",
        "Copy with Headers",
        "secondary-shift-c",
        Some("DataTable"),
    ),
    ("Grids", "Select All", "secondary-a", Some("DataTable")),
    ("Editor", "Show Completions", "ctrl-space", Some("Input")),
    ("Editor", "Indent", "tab", Some("Input")),
    ("Editor", "Indent", "ctrl-]", Some("Input")),
    ("Editor", "Outdent", "shift-tab", Some("Input")),
    ("Editor", "Outdent", "ctrl-[", Some("Input")),
    ("Editor", "Previous Word", "ctrl-left", Some("Input")),
    ("Editor", "Next Word", "ctrl-right", Some("Input")),
    (
        "Editor",
        "Select to Previous Word",
        "ctrl-shift-left",
        Some("Input"),
    ),
    (
        "Editor",
        "Select to Next Word",
        "ctrl-shift-right",
        Some("Input"),
    ),
    (
        "Editor",
        "Delete Previous Word",
        "ctrl-backspace",
        Some("Input"),
    ),
    ("Editor", "Delete Next Word", "ctrl-delete", Some("Input")),
    ("Editor", "Start of Line", "home", Some("Input")),
    ("Editor", "End of Line", "end", Some("Input")),
    (
        "Editor",
        "Select to Start of Line",
        "shift-home",
        Some("Input"),
    ),
    (
        "Editor",
        "Select to End of Line",
        "shift-end",
        Some("Input"),
    ),
    ("Editor", "Start of Text", "ctrl-home", Some("Input")),
    ("Editor", "End of Text", "ctrl-end", Some("Input")),
    (
        "Editor",
        "Select to Start of Text",
        "ctrl-shift-home",
        Some("Input"),
    ),
    (
        "Editor",
        "Select to End of Text",
        "ctrl-shift-end",
        Some("Input"),
    ),
    (
        "Editor",
        "Add Cursor Above",
        ADD_CURSOR_ABOVE,
        Some("Input"),
    ),
    (
        "Editor",
        "Add Cursor Below",
        ADD_CURSOR_BELOW,
        Some("Input"),
    ),
];

#[cfg(target_os = "windows")]
const ADD_CURSOR_ABOVE: &str = "ctrl-alt-up";
#[cfg(not(target_os = "windows"))]
const ADD_CURSOR_ABOVE: &str = "shift-alt-up";
#[cfg(target_os = "windows")]
const ADD_CURSOR_BELOW: &str = "ctrl-alt-down";
#[cfg(not(target_os = "windows"))]
const ADD_CURSOR_BELOW: &str = "shift-alt-down";

/// `secondary-k secondary-0` as people write it: Ctrl+K, Ctrl+0.
pub fn keys_text(keys: &str) -> String {
    keys.split_whitespace()
        .map(|stroke| {
            let mut rest = stroke;
            let mut parts = Vec::new();
            // `secondary--` is the minus key.
            while let Some((modifier, after)) = rest.split_once('-')
                && !after.is_empty()
            {
                let name = match modifier {
                    "secondary" if cfg!(target_os = "macos") => "Cmd",
                    "secondary" | "ctrl" => "Ctrl",
                    "alt" => "Alt",
                    "shift" => "Shift",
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
        "up" => "Up".into(),
        "down" => "Down".into(),
        "left" => "Left".into(),
        "right" => "Right".into(),
        key => key.to_uppercase(),
    }
}

/// Where keys of `context` work.
fn where_text(context: Option<&str>) -> &'static str {
    match context {
        None => "Anywhere in Water Data Studio.",
        Some(context) if context.contains(QUERY_WINDOW) => "In a Query Analyzer.",
        Some(context) if context.contains(SERVER_TREE) => {
            "In the server tree of the Servers panel."
        }
        Some(context) if context.contains("DataTable") => "In a grid of rows.",
        Some(_) => "While typing in an editor or a field.",
    }
}

/// One row: the command, its keys, where they work.
struct Row {
    label: SharedString,
    keys: Vec<String>,
    place: &'static str,
}

pub struct ShortcutsView {
    groups: Vec<(SharedString, Vec<Row>)>,
    grid: Entity<PropertyGridState>,
    focus: FocusHandle,
}

impl ShortcutsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut groups: Vec<(SharedString, Vec<Row>)> = Vec::new();
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        for shortcut in &cx.global::<Shortcuts>().0 {
            // A command without keys of the menu's takes those bound elsewhere.
            let (keys, context) = match (&shortcut.keys, &shortcut.action) {
                (keys, _) if !keys.is_empty() => (keys_text(keys), shortcut.context),
                (_, Some(action)) => {
                    match keymap.bindings_for_action(action.as_ref()).next_back() {
                        Some(binding) => {
                            let strokes: Vec<String> = binding
                                .keystrokes()
                                .iter()
                                .map(|stroke| keys_text(&stroke.inner().unparse()))
                                .collect();
                            let editor = binding.predicate().is_some();
                            (strokes.join(", "), editor.then_some("Input"))
                        }
                        None => continue,
                    }
                }
                _ => continue,
            };
            // A submenu's group after its menu's, whose items may come later.
            if let Some((menu, _)) = shortcut.group.rsplit_once(" › ")
                && !groups.iter().any(|(group, _)| group == menu)
            {
                groups.push((menu.to_owned().into(), Vec::new()));
            }
            if !groups.iter().any(|(group, _)| *group == shortcut.group) {
                groups.push((shortcut.group.clone(), Vec::new()));
            }
            let rows = &mut groups
                .iter_mut()
                .find(|(group, _)| *group == shortcut.group)
                .expect("pushed above")
                .1;
            match rows.iter_mut().find(|row| row.label == shortcut.label) {
                Some(row) if !row.keys.contains(&keys) => row.keys.push(keys),
                Some(_) => {}
                None => rows.push(Row {
                    label: shortcut.label.clone(),
                    keys: vec![keys],
                    place: where_text(context),
                }),
            }
        }
        groups.retain(|(_, rows)| !rows.is_empty());
        Self {
            groups,
            grid: cx.new(|_| PropertyGridState::new(true)),
            focus: cx.focus_handle(),
        }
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
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let grid = self.groups.iter().fold(
            PropertyGrid::new("shortcuts", &self.grid).label_width(280.),
            |grid, (group, rows)| {
                grid.group(
                    group.clone(),
                    rows.iter().map(|row| {
                        Property::new(
                            row.label.clone(),
                            row.place,
                            SharedString::from(row.keys.join("   or   ")),
                        )
                    }),
                )
            },
        );
        v_flex()
            .size_full()
            .p_2()
            .track_focus(&self.focus)
            .child(grid.flex_1())
    }
}

#[cfg(test)]
mod tests {
    use super::keys_text;

    #[test]
    fn keys_as_people_write_them() {
        assert_eq!(keys_text("secondary-k secondary-0"), "Ctrl+K, Ctrl+0");
        assert_eq!(keys_text("secondary-alt--"), "Ctrl+Alt+-");
        assert_eq!(keys_text("secondary-shift-["), "Ctrl+Shift+[");
        assert_eq!(keys_text("f5"), "F5");
        assert_eq!(keys_text("shift-f3"), "Shift+F3");
        assert_eq!(keys_text("ctrl-space"), "Ctrl+Space");
    }
}
