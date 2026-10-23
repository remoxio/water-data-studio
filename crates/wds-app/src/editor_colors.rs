//! The SQL editor's colours: VS Code's Dark Modern and Light Modern themes
//! (github.com/microsoft/vscode, extensions/theme-defaults; MIT, © Microsoft).

use std::sync::Arc;

use gpui_kit::component::highlighter::HighlightTheme;
use serde_json::json;

struct Colors {
    background: &'static str,
    foreground: &'static str,
    line_number: &'static str,
    active_line_number: &'static str,
    /// VS Code's border around the current line.
    active_line: &'static str,
    keyword: &'static str,
    string: &'static str,
    comment: &'static str,
    number: &'static str,
    function: &'static str,
    operator: &'static str,
}

const DARK: Colors = Colors {
    background: "#1F1F1F",
    foreground: "#CCCCCC",
    line_number: "#6E7681",
    active_line_number: "#CCCCCC",
    active_line: "#282828",
    keyword: "#569CD6",
    string: "#CE9178",
    comment: "#6A9955",
    number: "#B5CEA8",
    function: "#DCDCAA",
    operator: "#D4D4D4",
};

const LIGHT: Colors = Colors {
    background: "#FFFFFF",
    foreground: "#3B3B3B",
    line_number: "#6E7681",
    active_line_number: "#171184",
    active_line: "#EEEEEE",
    keyword: "#0000FF",
    string: "#A31515",
    comment: "#008000",
    number: "#098658",
    function: "#795E26",
    operator: "#000000",
};

pub fn theme(dark: bool) -> Arc<HighlightTheme> {
    let (name, appearance, c) = match dark {
        true => ("VS Code Dark Modern", "dark", DARK),
        false => ("VS Code Light Modern", "light", LIGHT),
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
            }
        }
    });
    Arc::new(serde_json::from_value(theme).expect("the editor colours are a valid theme"))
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
