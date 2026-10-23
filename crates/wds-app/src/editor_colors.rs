//! The SQL editor's colours: VS Code's default Dark 2026 and Light 2026 themes
//! (github.com/microsoft/vscode, extensions/theme-defaults; MIT, © Microsoft).

use std::sync::Arc;

use gpui_kit::Hsla;
use gpui_kit::component::highlighter::HighlightTheme;
use serde_json::json;

struct Colors {
    background: &'static str,
    foreground: &'static str,
    line_number: &'static str,
    active_line_number: &'static str,
    /// The current line.
    active_line: &'static str,
    keyword: &'static str,
    string: &'static str,
    comment: &'static str,
    number: &'static str,
    function: &'static str,
    operator: &'static str,
    /// `schema.table` names.
    constant: &'static str,
}

// The background is the theme's panel colour; its editor.background, #121314, is darker
// than VS Code shows the editor.
const DARK: Colors = Colors {
    background: "#191A1B",
    foreground: "#BBBEBF",
    line_number: "#858889",
    active_line_number: "#BBBEBF",
    active_line: "#242526",
    keyword: "#FF7B72",
    string: "#A5D6FF",
    comment: "#8B949E",
    number: "#B5CEA8",
    function: "#DCDCAA",
    operator: "#D4D4D4",
    constant: "#79C0FF",
};

const LIGHT: Colors = Colors {
    background: "#FFFFFF",
    foreground: "#202020",
    line_number: "#606060",
    active_line_number: "#202020",
    // #EAEAEA at 25% on white.
    active_line: "#FAFAFA",
    keyword: "#CF222E",
    string: "#0A3069",
    comment: "#6E7781",
    number: "#098658",
    function: "#795E26",
    operator: "#000000",
    constant: "#0550AE",
};

pub fn theme(dark: bool) -> Arc<HighlightTheme> {
    let (name, appearance, c) = match dark {
        true => ("VS Code Dark 2026", "dark", DARK),
        false => ("VS Code Light 2026", "light", LIGHT),
    };
    let color = |color: &str| json!({ "color": color });
    let theme = json!({
        "name": name,
        "appearance": appearance,
        "style": {
            "editor.background": c.background,
            "editor.foreground": c.foreground,
            "editor.active_line.background": c.active_line,
            "editor.line_number": c.line_number,
            "editor.active_line_number": c.active_line_number,
            "syntax": {
                "keyword": color(c.keyword),
                "boolean": color(c.keyword),
                "string": color(c.string),
                "comment": color(c.comment),
                "number": color(c.number),
                "function": color(c.function),
                "operator": color(c.operator),
                "constant": color(c.constant),
            }
        }
    });
    Arc::new(serde_json::from_value(theme).expect("the editor colours are a valid theme"))
}

/// What Find marks: the current match, the others, the range searched in,
/// and matches in the minimap.
pub struct FindColors {
    pub current: Hsla,
    pub other: Hsla,
    pub scope: Hsla,
    pub minimap: Hsla,
}

pub fn find_colors(dark: bool) -> FindColors {
    let (current, other, scope) = match dark {
        true => (0x27678290, 0x27678280, 0xFFFFFF13),
        false => (0x0069CC40, 0x0069CC1A, 0x00000015),
    };
    let rgba = |c: u32| Hsla::from(gpui_kit::rgba(c));
    FindColors {
        current: rgba(current),
        other: rgba(other),
        scope: rgba(scope),
        minimap: rgba(0xD18616FF),
    }
}

#[cfg(test)]
mod tests {
    use super::theme;

    #[test]
    fn both_themes_load() {
        for dark in [true, false] {
            let theme = theme(dark);
            assert!(theme.style.editor_background.is_some());
            assert!(theme.keyword.is_some());
        }
    }
}
