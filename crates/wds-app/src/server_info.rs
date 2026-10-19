//! Server Support Information: the server's and driver's names and
//! versions, to quote when reporting a problem.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;

const WIDTH: f32 = 740.;
const HEIGHT: f32 = 520.;

/// Opens the (label, value) lines in a modal dialog.
pub fn open(lines: Vec<(&'static str, String)>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let view = cx.new(|_| ServerInfo { lines });
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(HEIGHT);
        dialog
            .title("Server Information")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .child(view.clone())
    });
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
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("copy")
                            .outline()
                            .label("Copy to Clipboard")
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(this.text()))
                            })),
                    )
                    .child(
                        Button::new("close")
                            .primary()
                            .label("Close")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
