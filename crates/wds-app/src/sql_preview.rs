//! Statements shown before they run, to read or copy.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::footer;
use gpui_look::dialogs::window as dialog_window;
use wds_catalog::Dialect;

use crate::sql_highlighter;

const WIDTH: f32 = 820.;
const HEIGHT: f32 = 380.;

pub fn open(title: &'static str, sql: String, dialect: Dialect, window: &mut Window, cx: &mut App) {
    let build = move |_, window: &mut Window, cx: &mut App| {
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                .soft_wrap(false)
                .default_value(sql);
            sql_highlighter::install(&mut editor, Some(dialect), cx);
            editor
        });
        cx.new(|_| Preview { editor })
    };
    dialog_window::show(
        title.into(),
        size(px(WIDTH), px(HEIGHT + 80.)),
        window,
        cx,
        build,
        |_, _, _| false,
    );
}

struct Preview {
    editor: Entity<EditorState>,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .gap_3()
            .child(
                div()
                    .h(px(HEIGHT))
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .child(Editor::new(&self.editor).readonly(true).h_full()),
            )
            .child(
                footer(cx).child(
                    Button::new("preview-close")
                        .outline()
                        .label("Close")
                        .min_w(px(80.))
                        .on_click(|_, window, cx| dialog_window::close(window, cx)),
                ),
            )
    }
}
