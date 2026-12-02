//! The desktop's look, as Spark Commander has it (gpui-look, from gpui-helper): light or dark
//! (live, unless the Theme option picks one), its fonts, colours and controls. The SQL editor's
//! colours and the selection's tint are WDS's.

use desktop_look::theme;
use gpui_kit::component::{ActiveTheme, Theme};
use gpui_kit::*;

use crate::options::{Options, THEME};

/// Applies the desktop's look now and again whenever the desktop switches
/// between light and dark. Keep the subscription alive.
pub fn follow_system(window: &mut Window, cx: &mut App) -> Subscription {
    apply(window, cx);
    window.observe_window_appearance(apply)
}

/// The one background of everything selected: side tabs, tree rows, grid
/// cells, list rows.
pub fn highlight(cx: &App) -> Hsla {
    cx.theme().list_active
}

pub fn apply(window: &mut Window, cx: &mut App) {
    let dark = match cx.global::<Options>().text(THEME).as_str() {
        "Light mode" => false,
        "Dark mode" => true,
        // Xfce, MATE and Cinnamon follow their GTK theme, not a dark mode.
        _ => theme::desktop_dark().unwrap_or(matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        )),
    };
    let palette = theme::system(dark);
    gpui_look::apply(&palette, None, "en", cx);
    // One tint of the accent for everything selected (rows, cells, the active
    // document tab, menu items), as the desktop's lists: text stays readable on it.
    let selected = Hsla::from(rgb(palette.list().selected_row));
    Theme::update(cx, |kit| {
        kit.list_active = selected;
        kit.table_active = selected;
        kit.tab_active = selected;
        kit.accent = selected;
        // gpui-look leaves the table's header to the schema: dim text on the stock fill.
        kit.table_head = kit.list_head;
        kit.table_head_foreground = kit.foreground;
        kit.highlight_theme = crate::editor_colors::theme(dark);
    });
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    gpui_look::draw_toolkit_controls(window, cx);
    window.refresh();
}
