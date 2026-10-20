//! Reads the desktop's look so the application can match it: the UI and
//! fixed-width fonts, the accent colour and a colour palette.
//!
//! Each platform publishes different things, so everything is optional:
//! - KDE: fonts and the whole colour scheme from `kdeglobals`;
//! - GNOME: fonts through the desktop portal; Adwaita-like palettes;
//! - any Linux desktop: the accent colour through the desktop portal;
//! - Windows: the message font and accent colour; Windows 11-like palettes;
//! - macOS: the system font and accent colour; macOS-like palettes.
//!
//! Whether the desktop is light or dark comes from the UI toolkit; pick the
//! matching palette with [`DesktopStyle::palette`].

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// An sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// From components between 0 and 1; `None` when any is out of range.
    pub fn from_unit(r: f64, g: f64, b: f64) -> Option<Self> {
        let unit = |c: f64| (0.0..=1.0).contains(&c).then(|| (c * 255.0).round() as u8);
        Some(Self(unit(r)?, unit(g)?, unit(b)?))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub family: String,
    pub points: f32,
}

/// A desktop's colours, in the roles desktops commonly define.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Window backgrounds, toolbars, panels.
    pub window: Rgb,
    pub window_alt: Rgb,
    /// Content areas: lists, trees, text fields.
    pub view: Rgb,
    pub view_alt: Rgb,
    pub text: Rgb,
    pub text_inactive: Rgb,
    pub button: Rgb,
    pub button_text: Rgb,
    pub selection: Rgb,
    pub selection_text: Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Palettes {
    #[default]
    None,
    /// The desktop's own palette, whichever mode it is in (KDE).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Current(Palette),
    /// A typical palette per mode.
    Typical { light: Palette, dark: Palette },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DesktopStyle {
    pub font: Option<Font>,
    pub mono_font: Option<Font>,
    pub accent: Option<Rgb>,
    /// Logical pixels per typographic point: 96/72 on Linux and Windows,
    /// 1 on macOS.
    pub pixels_per_point: f32,
    palettes: Palettes,
}

impl DesktopStyle {
    /// Whether the palette is the desktop's own, in the mode the desktop is
    /// in; it does not fit the other mode.
    pub fn own_palette(&self) -> bool {
        matches!(self.palettes, Palettes::Current(_))
    }

    /// The palette for the given mode, when the desktop has one.
    pub fn palette(&self, dark: bool) -> Option<Palette> {
        match self.palettes {
            Palettes::None => None,
            Palettes::Current(palette) => Some(palette),
            Palettes::Typical {
                light,
                dark: dark_palette,
            } => Some(if dark { dark_palette } else { light }),
        }
    }
}

/// Reads the current desktop's look. Cheap enough to call again whenever
/// the desktop switches between light and dark.
pub fn detect() -> DesktopStyle {
    #[cfg(target_os = "linux")]
    return linux::detect();
    #[cfg(windows)]
    return windows::detect();
    #[cfg(target_os = "macos")]
    return macos::detect();
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    DesktopStyle {
        pixels_per_point: 96.0 / 72.0,
        ..Default::default()
    }
}

/// Palettes modelled on each platform's usual look. These are approximations
/// for desktops that do not publish their own colours.
#[allow(dead_code)] // each platform uses only its own
mod typical {
    use super::{Palette, Rgb};

    pub const BREEZE_LIGHT: Palette = Palette {
        window: Rgb(239, 240, 241),
        window_alt: Rgb(227, 229, 231),
        view: Rgb(255, 255, 255),
        view_alt: Rgb(247, 247, 247),
        text: Rgb(35, 38, 41),
        text_inactive: Rgb(112, 125, 138),
        button: Rgb(252, 252, 252),
        button_text: Rgb(35, 38, 41),
        selection: Rgb(61, 174, 233),
        selection_text: Rgb(255, 255, 255),
    };

    pub const BREEZE_DARK: Palette = Palette {
        window: Rgb(32, 35, 38),
        window_alt: Rgb(41, 44, 48),
        view: Rgb(20, 22, 24),
        view_alt: Rgb(29, 31, 34),
        text: Rgb(252, 252, 252),
        text_inactive: Rgb(161, 169, 177),
        button: Rgb(41, 44, 48),
        button_text: Rgb(252, 252, 252),
        selection: Rgb(61, 174, 233),
        selection_text: Rgb(252, 252, 252),
    };

    pub const ADWAITA_LIGHT: Palette = Palette {
        window: Rgb(250, 250, 251),
        window_alt: Rgb(235, 235, 237),
        view: Rgb(255, 255, 255),
        view_alt: Rgb(246, 246, 247),
        text: Rgb(51, 51, 56),
        text_inactive: Rgb(125, 125, 130),
        button: Rgb(235, 235, 237),
        button_text: Rgb(51, 51, 56),
        selection: Rgb(53, 132, 228),
        selection_text: Rgb(255, 255, 255),
    };

    pub const ADWAITA_DARK: Palette = Palette {
        window: Rgb(34, 34, 38),
        window_alt: Rgb(46, 46, 50),
        view: Rgb(29, 29, 32),
        view_alt: Rgb(40, 40, 44),
        text: Rgb(255, 255, 255),
        text_inactive: Rgb(170, 170, 175),
        button: Rgb(54, 54, 58),
        button_text: Rgb(255, 255, 255),
        selection: Rgb(53, 132, 228),
        selection_text: Rgb(255, 255, 255),
    };

    pub const WINDOWS_LIGHT: Palette = Palette {
        window: Rgb(243, 243, 243),
        window_alt: Rgb(238, 238, 238),
        view: Rgb(255, 255, 255),
        view_alt: Rgb(249, 249, 249),
        text: Rgb(27, 27, 27),
        text_inactive: Rgb(96, 96, 96),
        button: Rgb(251, 251, 251),
        button_text: Rgb(27, 27, 27),
        selection: Rgb(0, 120, 212),
        selection_text: Rgb(255, 255, 255),
    };

    pub const WINDOWS_DARK: Palette = Palette {
        window: Rgb(32, 32, 32),
        window_alt: Rgb(39, 39, 39),
        view: Rgb(43, 43, 43),
        view_alt: Rgb(50, 50, 50),
        text: Rgb(255, 255, 255),
        text_inactive: Rgb(200, 200, 200),
        button: Rgb(45, 45, 45),
        button_text: Rgb(255, 255, 255),
        selection: Rgb(0, 120, 212),
        selection_text: Rgb(255, 255, 255),
    };

    pub const MACOS_LIGHT: Palette = Palette {
        window: Rgb(236, 236, 236),
        window_alt: Rgb(228, 228, 228),
        view: Rgb(255, 255, 255),
        view_alt: Rgb(244, 245, 245),
        text: Rgb(38, 38, 38),
        text_inactive: Rgb(128, 128, 128),
        button: Rgb(255, 255, 255),
        button_text: Rgb(38, 38, 38),
        selection: Rgb(0, 122, 255),
        selection_text: Rgb(255, 255, 255),
    };

    pub const MACOS_DARK: Palette = Palette {
        window: Rgb(40, 40, 40),
        window_alt: Rgb(50, 50, 50),
        view: Rgb(30, 30, 30),
        view_alt: Rgb(38, 38, 38),
        text: Rgb(223, 223, 223),
        text_inactive: Rgb(152, 152, 157),
        button: Rgb(70, 70, 70),
        button_text: Rgb(223, 223, 223),
        selection: Rgb(10, 132, 255),
        selection_text: Rgb(255, 255, 255),
    };
}
