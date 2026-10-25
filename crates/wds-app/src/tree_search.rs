//! Quick search in a tree, as in Total Commander: each character typed goes
//! to the first row below whose name starts with all typed so far; one no
//! row starts with is dropped. Backspace takes the last one back, Escape or
//! moving elsewhere ends it.

use gpui_kit::component::tree::TreeState;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex};
use gpui_kit::*;

use crate::icons::AppIcon;

#[derive(Default)]
pub struct QuickSearch {
    typed: String,
    /// The row it found.
    row: Option<usize>,
}

pub enum Typed {
    /// Not a key the search takes.
    Ignored,
    /// Taken, the selection where it was.
    Kept,
    /// Taken, and the tree's selection moved to this row.
    Moved(usize),
}

impl QuickSearch {
    /// Ends the search; whether it was on.
    pub fn end(&mut self) -> bool {
        self.row = None;
        !std::mem::take(&mut self.typed).is_empty()
    }

    /// Ends the search when the tree's selection moved off the row found;
    /// whether it did.
    pub fn follow(&mut self, tree: &TreeState) -> bool {
        !self.typed.is_empty() && tree.selected_index() != self.row && self.end()
    }

    /// Takes a key pressed in the tree.
    pub fn key(&mut self, event: &KeyDownEvent, tree: &Entity<TreeState>, cx: &mut App) -> Typed {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return Typed::Ignored;
        }
        let typed = match keystroke.key.as_str() {
            "escape" if !self.typed.is_empty() => {
                self.end();
                return Typed::Kept;
            }
            "backspace" if !self.typed.is_empty() => {
                self.typed.pop();
                if self.typed.is_empty() {
                    self.end();
                }
                return Typed::Kept;
            }
            _ => match keystroke.key_char.as_deref() {
                Some(" ") if self.typed.is_empty() => return Typed::Ignored,
                Some(typed) if !typed.is_empty() && !typed.chars().any(char::is_control) => typed,
                _ => return Typed::Ignored,
            },
        };
        let wanted = format!("{}{typed}", self.typed);
        let state = tree.read(cx);
        // A new search starts below the selected row; typing on may stay.
        let from = match state.selected_index() {
            Some(ix) if self.typed.is_empty() => ix + 1,
            Some(ix) => ix,
            None => 0,
        };
        let count = (0..).take_while(|ix| state.entry(*ix).is_some()).count();
        let label = |ix: usize| Some(state.entry(ix)?.item().label.clone());
        let Some(ix) = find(count, label, &wanted, from) else {
            return Typed::Kept;
        };
        self.typed = wanted;
        self.row = Some(ix);
        tree.update(cx, |tree, cx| {
            tree.set_selected_index(Some(ix), cx);
            tree.scroll_to_item(ix, ScrollStrategy::Center);
        });
        Typed::Moved(ix)
    }

    /// What was typed, at the panel's foot, while searching.
    pub fn render(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        if self.typed.is_empty() {
            return None;
        }
        let theme = cx.theme();
        Some(
            h_flex()
                .gap_1p5()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(theme.border)
                .text_sm()
                .child(
                    Icon::new(AppIcon::Search)
                        .small()
                        .text_color(theme.muted_foreground),
                )
                .child(self.typed.clone()),
        )
    }
}

/// The first of `count` rows from `from`, round to the start, whose label
/// starts with `typed`, any case.
fn find(
    count: usize,
    label: impl Fn(usize) -> Option<SharedString>,
    typed: &str,
    from: usize,
) -> Option<usize> {
    let typed = typed.to_lowercase();
    (from..count)
        .chain(0..from.min(count))
        .find(|ix| label(*ix).is_some_and(|label| label.to_lowercase().starts_with(&typed)))
}

#[cfg(test)]
mod tests {
    use gpui_kit::SharedString;

    use super::find;

    #[test]
    fn goes_to_the_first_row_typed() {
        let rows = [
            "Stored Procedures",
            "admin.generate_history",
            "base.EmailKuldes",
            "base.History",
            "Bundles",
        ];
        let label = |ix: usize| rows.get(ix).map(|row| SharedString::from(*row));
        assert_eq!(find(rows.len(), label, "b", 1), Some(2));
        assert_eq!(find(rows.len(), label, "base.", 2), Some(2));
        assert_eq!(find(rows.len(), label, "base.h", 2), Some(3));
        assert_eq!(find(rows.len(), label, "BU", 3), Some(4));
        // Round to the start.
        assert_eq!(find(rows.len(), label, "s", 1), Some(0));
        assert_eq!(find(rows.len(), label, "x", 0), None);
        assert_eq!(find(rows.len(), label, "b", 5), Some(2));
    }
}
