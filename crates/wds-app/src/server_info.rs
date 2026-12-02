//! Server Support Information: the server's and driver's names and
//! versions, to quote when reporting a problem.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, WindowExt, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use gpui_look::dialogs::{Role, footer, ordered};

const WIDTH: f32 = 740.;
const HEIGHT: f32 = 520.;

/// Opens the (label, value) lines in a modal dialog.
pub fn open(lines: Vec<(&'static str, String)>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) || dialog_window::any_open(cx) {
        return;
    }
    let build = |_, _: &mut Window, cx: &mut App| cx.new(|_| ServerInfo { lines });
    let size = size(px(WIDTH), px(HEIGHT));
    dialog_window::show(
        "Server Information".into(),
        size,
        window,
        cx,
        build,
        |_, _, _| false,
    );
}

struct ServerInfo {
    lines: Vec<(&'static str, String)>,
}

impl ServerInfo {
    fn text(&self) -> String {
        self.lines
            .iter()
            .map(|(label, value)| format!("{label}: {value}\n"))
            .collect()
    }
}

impl Render for ServerInfo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_4()
            .child(
                v_flex()
                    .id("server-info")
                    .h(px(HEIGHT - 120.))
                    .p_2()
                    .gap_3()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .overflow_y_scrollbar()
                    .text_sm()
                    .children(self.lines.iter().map(|(label, value)| {
                        let bold = HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            ..Default::default()
                        };
                        StyledText::new(format!("{label}: {value}"))
                            .with_highlights([(0..label.len() + 1, bold)])
                    })),
            )
            .child(
                footer(cx).children(ordered([
                    (
                        Role::Other,
                        Button::new("copy")
                            .outline()
                            .label("Copy to Clipboard")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(this.text()))
                            })),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("close")
                            .primary()
                            .label("Close")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                ])),
            )
    }
}
