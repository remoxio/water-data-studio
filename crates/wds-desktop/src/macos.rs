//! macOS: the system font (GPUI's `.SystemUIFont`, 13 pt for controls) and
//! the accent colour chosen in System Settings.

use objc2_app_kit::{NSColor, NSColorSpace};

use crate::{DesktopStyle, Font, Palettes, Rgb, typical};

pub(crate) fn detect() -> DesktopStyle {
    DesktopStyle {
        font: Some(Font {
            family: ".SystemUIFont".into(),
            points: 13.0,
        }),
        mono_font: None,
        accent: accent_color(),
        pixels_per_point: 1.0,
        palettes: Palettes::Typical {
            light: typical::MACOS_LIGHT,
            dark: typical::MACOS_DARK,
        },
    }
}

fn accent_color() -> Option<Rgb> {
    let accent = NSColor::controlAccentColor();
    let srgb = accent.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    Rgb::from_unit(
        srgb.redComponent(),
        srgb.greenComponent(),
        srgb.blueComponent(),
    )
}
