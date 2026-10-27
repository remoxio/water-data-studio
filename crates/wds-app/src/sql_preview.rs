//! Statements shown before they run, to read or copy.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use wds_catalog::Dialect;

use crate::sql_highlighter;

const WIDTH: f32 = 820.;
const HEIGHT: f32 = 380.;

pub fn open(title: &'static str, sql: String, dialect: Dialect, window: &mut Window, cx: &mut App) {
    let editor = cx.new(|cx| {
        let mut editor = EditorState::new(window, cx)
            .language("sql")
            .soft_wrap(false)
            .default_value(sql);
        sql_highlighter::install(&mut editor, Some(dialect), cx);
        editor
    });
    window.open_dialog(cx, move |dialog, window, cx| {
        let free = window.viewport_size().height - px(HEIGHT + 140.);
        let theme = cx.theme();
        dialog
            .title(title)
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .h(px(HEIGHT))
                            .border_1()
                            .border_color(theme.border)
                            .rounded(theme.radius)
                            .child(Editor::new(&editor).readonly(true).h_full()),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("preview-close")
                                .outline()
                                .label("Close")
                                .min_w(px(80.))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                    ),
            )
    });
}
