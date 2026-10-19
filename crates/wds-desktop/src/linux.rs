//! Linux: KDE's `kdeglobals`, and the freedesktop desktop portal for the
//! accent colour and GNOME's fonts.

use std::collections::HashMap;
use std::path::PathBuf;
use std::{env, fs};

use zbus::blocking::Connection;
use zbus::zvariant::OwnedValue;

use crate::{DesktopStyle, Font, Palette, Palettes, Rgb, typical};

pub(crate) fn detect() -> DesktopStyle {
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let is = |name: &str| desktops.split(':').any(|d| d.eq_ignore_ascii_case(name));
    let portal = Connection::session().ok();
    let accent = portal.as_ref().and_then(accent_color);

    let mut style = DesktopStyle {
        accent,
        pixels_per_point: 96.0 / 72.0,
        ..Default::default()
    };
    if is("KDE") {
        let kde = read_kdeglobals();
        style.font = kde.font("font");
        style.mono_font = kde.font("fixed");
        style.palettes = match kde.palette() {
            Some(palette) => Palettes::Current(palette),
            None => Palettes::Typical {
                light: typical::BREEZE_LIGHT,
                dark: typical::BREEZE_DARK,
            },
        };
    } else if is("GNOME") {
        if let Some(portal) = &portal {
            style.font = gnome_font(portal, "font-name");
            style.mono_font = gnome_font(portal, "monospace-font-name");
        }
        style.palettes = Palettes::Typical {
            light: typical::ADWAITA_LIGHT,
            dark: typical::ADWAITA_DARK,
        };
    }
    style
}

/// Reads one setting through the desktop portal (`Settings.ReadOne`).
fn portal_setting(portal: &Connection, namespace: &str, key: &str) -> Option<OwnedValue> {
    let reply = portal
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &(namespace, key),
        )
        .ok()?;
    reply.body().deserialize().ok()
}

/// The accent colour: three sRGB components between 0 and 1. Desktops
/// without an accent report values out of that range.
fn accent_color(portal: &Connection) -> Option<Rgb> {
    let value = portal_setting(portal, "org.freedesktop.appearance", "accent-color")?;
    let (r, g, b): (f64, f64, f64) = value.try_into().ok()?;
    Rgb::from_unit(r, g, b)
}

/// GNOME's font settings, such as "Cantarell 11".
fn gnome_font(portal: &Connection, key: &str) -> Option<Font> {
    let value = portal_setting(portal, "org.gnome.desktop.interface", key)?;
    let name: String = value.try_into().ok()?;
    parse_gnome_font(&name)
}

fn parse_gnome_font(name: &str) -> Option<Font> {
    let (family, size) = name.trim().rsplit_once(' ')?;
    Some(Font {
        family: family.trim().to_owned(),
        points: size.parse().ok()?,
    })
}

/// `kdeglobals` as sections of keys.
struct KdeGlobals(HashMap<String, HashMap<String, String>>);

fn read_kdeglobals() -> KdeGlobals {
    let path = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .map(|dir| dir.join("kdeglobals"));
    let text = path
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    KdeGlobals::parse(&text)
}

impl KdeGlobals {
    fn parse(text: &str) -> Self {
        let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut current = String::new();
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                current = name.to_owned();
            } else if let Some((key, value)) = line.split_once('=') {
                sections
                    .entry(current.clone())
                    .or_default()
                    .insert(key.trim().to_owned(), value.trim().to_owned());
            }
        }
        Self(sections)
    }

    fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.0.get(section)?.get(key).map(String::as_str)
    }

    /// A Qt font description: "Family,points,pixels,...".
    fn font(&self, key: &str) -> Option<Font> {
        let mut fields = self.get("General", key)?.split(',');
        let family = fields.next()?.trim().to_owned();
        let points: f32 = fields.next()?.parse().ok()?;
        let pixels: f32 = fields.next().and_then(|p| p.parse().ok()).unwrap_or(-1.0);
        let points = if points > 0.0 {
            points
        } else if pixels > 0.0 {
            pixels * 72.0 / 96.0
        } else {
            return None;
        };
        (!family.is_empty()).then_some(Font { family, points })
    }

    fn color(&self, section: &str, key: &str) -> Option<Rgb> {
        let mut parts = self
            .get(section, key)?
            .split(',')
            .map(|c| c.trim().parse::<u8>());
        Some(Rgb(
            parts.next()?.ok()?,
            parts.next()?.ok()?,
            parts.next()?.ok()?,
        ))
    }

    /// The active colour scheme, when `kdeglobals` carries it.
    fn palette(&self) -> Option<Palette> {
        let window = "Colors:Window";
        let view = "Colors:View";
        let button = "Colors:Button";
        let selection = "Colors:Selection";
        Some(Palette {
            window: self.color(window, "BackgroundNormal")?,
            window_alt: self.color(window, "BackgroundAlternate")?,
            view: self.color(view, "BackgroundNormal")?,
            view_alt: self.color(view, "BackgroundAlternate")?,
            text: self.color(window, "ForegroundNormal")?,
            text_inactive: self
                .color(window, "ForegroundInactive")
                .or(self.color(view, "ForegroundInactive"))?,
            button: self.color(button, "BackgroundNormal")?,
            button_text: self.color(button, "ForegroundNormal")?,
            selection: self.color(selection, "BackgroundNormal")?,
            selection_text: self.color(selection, "ForegroundNormal")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BREEZE_DARK: &str = "\
[Colors:Button]
BackgroundNormal=41,44,48
ForegroundNormal=252,252,252

[Colors:Selection]
BackgroundNormal=61,174,233
ForegroundNormal=252,252,252

[Colors:View]
BackgroundAlternate=29,31,34
BackgroundNormal=20,22,24
ForegroundInactive=161,169,177

[Colors:Window]
BackgroundAlternate=41,44,48
BackgroundNormal=32,35,38
ForegroundInactive=161,169,177
ForegroundNormal=252,252,252

[General]
fixed=Consolas,9,-1,5,50,0,0,0,0,0
font=Segoe UI,10,-1,5,50,0,0,0,0,0
";

    #[test]
    fn reads_kde_fonts() {
        let kde = KdeGlobals::parse(BREEZE_DARK);
        assert_eq!(
            kde.font("font"),
            Some(Font {
                family: "Segoe UI".into(),
                points: 10.0
            })
        );
        assert_eq!(kde.font("fixed").map(|f| f.family), Some("Consolas".into()));
    }

    #[test]
    fn reads_the_kde_colour_scheme() {
        let palette = KdeGlobals::parse(BREEZE_DARK)
            .palette()
            .expect("complete scheme");
        assert_eq!(palette.window, Rgb(32, 35, 38));
        assert_eq!(palette.view, Rgb(20, 22, 24));
        assert_eq!(palette.selection, Rgb(61, 174, 233));
    }

    #[test]
    fn an_incomplete_scheme_gives_no_palette() {
        assert_eq!(
            KdeGlobals::parse("[Colors:Window]\nBackgroundNormal=1,2,3\n").palette(),
            None
        );
    }

    #[test]
    fn parses_gnome_fonts() {
        let font = parse_gnome_font("Adwaita Sans 11").unwrap();
        assert_eq!((font.family.as_str(), font.points), ("Adwaita Sans", 11.0));
    }
}
