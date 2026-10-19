//! Toolbars, with 18 px icons on every platform.

use gpui_kit::component::separator::Separator;
use gpui_kit::component::toolbar::Toolbar;
use gpui_kit::component::{ActiveTheme, Sizable, Size};
use gpui_kit::*;

pub const ICON: f32 = 18.;

/// A button's icon is 3/4 of its size.
pub fn toolbar(id: impl Into<ElementId>) -> Toolbar {
    let button = px((ICON / 0.75).round());
    Toolbar::new(id)
        .with_size(Size::Size(button))
        .h(button + px(6.))
        .px_1()
        .py_0p5()
        .gap_0p5()
}

pub fn separator(cx: &App) -> Separator {
    Separator::vertical()
        .h(px(ICON))
        .mx_1()
        .color(cx.theme().border)
}
