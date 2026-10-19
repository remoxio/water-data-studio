//! Follows the operating system's look: light or dark mode (live), the
//! desktop's UI and fixed-width fonts, its accent colour and its palette
//! (KDE's own colour scheme, or each platform's typical colours).

use std::collections::HashSet;

use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::{ActiveTheme, Theme, ThemeColor};
use gpui_kit::*;
use wds_desktop::{Font, Palette, Rgb};

/// GPUI Kit draws ordinary text at 0.875 rem; the base size is chosen so
/// that text comes out at the desktop's font size.
const TEXT_REM: f32 = 0.875;

/// Applies the desktop's look now and again whenever the desktop switches
/// between light and dark. Keep the subscription alive.
pub fn follow_system(window: &mut Window, cx: &mut App) -> Subscription {
    apply(window, cx);
    window.observe_window_appearance(apply)
}

/// How much of the accent the highlight is.
const HIGHLIGHT: f32 = 0.32;

/// The one background of everything selected: side tabs, tree rows, document
/// tabs, menu and dropdown items, completions, grid cells, pressed toggles.
pub fn highlight(cx: &App) -> Hsla {
    cx.theme().list_active
}

fn apply(window: &mut Window, cx: &mut App) {
    let style = wds_desktop::detect();
    Theme::sync_system_appearance(Some(window), cx);

    let installed: HashSet<String> = cx.text_system().all_font_names().into_iter().collect();
    // ".SystemUIFont" and similar are GPUI's own names for the platform font.
    let usable = |font: &&Font| font.family.starts_with('.') || installed.contains(&font.family);
    Theme::update(cx, |theme| {
        if let Some(font) = style.font.as_ref().filter(usable) {
            theme.font_family = font.family.clone().into();
            theme.font_size = px(font.points * style.pixels_per_point / TEXT_REM);
        }
        if let Some(mono) = style.mono_font.as_ref().filter(usable) {
            theme.mono_font_family = mono.family.clone().into();
            theme.mono_font_size = px(mono.points * style.pixels_per_point);
        }
        let dark = theme.is_dark();
        if let Some(palette) = style.palette(dark) {
            apply_palette(&mut theme.colors, &palette);
        }
        if let Some(accent) = style.accent.or(style.palette(dark).map(|p| p.selection)) {
            apply_accent(&mut theme.colors, accent);
        }
        // Opaque, so it looks the same on every background.
        let highlight = theme.colors.list.blend(theme.primary.opacity(HIGHLIGHT));
        theme.list_active = highlight;
        theme.table_active = highlight;
        theme.tab_active = highlight;
        theme.accent = highlight;
        theme.scrollbar_mode = ScrollbarMode::Always;
    });
}

fn apply_palette(theme: &mut ThemeColor, p: &Palette) {
    let border = mix(p.window, p.text, 0.16);
    let hover = mix(p.view, p.selection, 0.14);

    theme.background = color(p.window);
    theme.foreground = color(p.text);
    theme.muted = color(p.window_alt);
    theme.muted_foreground = color(p.text_inactive);
    theme.border = border;
    theme.input = mix(p.view, p.text, 0.24);
    theme.caret = color(p.text);
    theme.selection = mix(p.view, p.selection, 0.45);
    theme.accent_foreground = color(p.text);
    theme.window_border = border;

    theme.popover = color(p.window);
    theme.popover_foreground = color(p.text);
    theme.title_bar = color(p.window);
    theme.title_bar_border = border;
    theme.status_bar = color(p.window);
    theme.status_bar_border = border;
    theme.sidebar = color(p.window);
    theme.sidebar_foreground = color(p.text);
    theme.sidebar_border = border;
    theme.group_box = color(p.window_alt);
    theme.group_box_foreground = color(p.text);

    theme.tab_bar = color(p.window_alt);
    theme.tab = color(p.window_alt);
    theme.tab_foreground = color(p.text_inactive);
    theme.tab_active = color(p.view);
    theme.tab_active_foreground = color(p.text);

    theme.list = color(p.view);
    theme.list_even = color(p.view_alt);
    theme.list_head = color(p.window_alt);
    theme.list_hover = hover;
    theme.table = color(p.view);
    theme.table_even = color(p.view_alt);
    theme.table_head = color(p.window_alt);
    theme.table_head_foreground = color(p.text);
    theme.table_hover = hover;
    theme.table_row_border = mix(p.view, p.text, 0.08);

    theme.secondary = color(p.button);
    theme.secondary_foreground = color(p.button_text);
    theme.secondary_hover = mix(p.button, p.button_text, 0.06);
    theme.secondary_active = mix(p.button, p.button_text, 0.12);
    theme.button = color(p.button);
    theme.button_foreground = color(p.button_text);
    theme.button_hover = mix(p.button, p.button_text, 0.06);
    theme.button_active = mix(p.button, p.button_text, 0.12);
    theme.button_secondary = color(p.button);
    theme.button_secondary_foreground = color(p.button_text);
    theme.button_secondary_hover = mix(p.button, p.button_text, 0.06);
    theme.button_secondary_active = mix(p.button, p.button_text, 0.12);

    theme.scrollbar_thumb = mix(p.window, p.text, 0.3);
    theme.scrollbar_thumb_hover = mix(p.window, p.text, 0.45);
}

fn apply_accent(theme: &mut ThemeColor, accent: Rgb) {
    let black = Rgb(0, 0, 0);
    let white = Rgb(255, 255, 255);
    let on_accent = color(if luminance(accent) > 0.65 {
        black
    } else {
        white
    });

    theme.primary = color(accent);
    theme.primary_hover = mix(accent, white, 0.12);
    theme.primary_active = mix(accent, black, 0.15);
    theme.primary_foreground = on_accent;
    theme.button_primary = color(accent);
    theme.button_primary_hover = mix(accent, white, 0.12);
    theme.button_primary_active = mix(accent, black, 0.15);
    theme.button_primary_foreground = on_accent;
    theme.sidebar_primary = color(accent);
    theme.sidebar_primary_foreground = on_accent;

    theme.ring = color(accent);
    theme.link = color(accent);
    theme.link_hover = mix(accent, white, 0.12);
    theme.link_active = mix(accent, black, 0.15);
    theme.list_active_border = color(accent);
    theme.table_active_border = color(accent);
    theme.progress_bar = color(accent);
    theme.slider_bar = color(accent);
}

fn rgba(c: Rgb) -> Rgba {
    Rgba {
        r: f32::from(c.0) / 255.,
        g: f32::from(c.1) / 255.,
        b: f32::from(c.2) / 255.,
        a: 1.,
    }
}

fn color(c: Rgb) -> Hsla {
    rgba(c).into()
}

/// `from` moved towards `to` by `t` (0 to 1), in sRGB.
fn mix(from: Rgb, to: Rgb, t: f32) -> Hsla {
    let (a, b) = (rgba(from), rgba(to));
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.,
    }
    .into()
}

/// Perceived brightness, 0 (black) to 1 (white).
fn luminance(c: Rgb) -> f32 {
    let c = rgba(c);
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}
