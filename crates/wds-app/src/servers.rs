//! The server types and registrations of [`wds_servers`], and the colours
//! their tabs are marked with.

use gpui_kit::{App, Entity, Hsla, rgb};
pub use wds_servers::*;

use registry::ServerRegistry;

/// A server's name as shown; empty for none registered.
pub fn name_of(registry: &Entity<ServerRegistry>, server: &ServerId, cx: &App) -> String {
    registry
        .read(cx)
        .get(server)
        .map(|reg| reg.name.clone())
        .unwrap_or_default()
}

/// The server registered as `name`, as a list of names picks it; an empty
/// ID for none.
pub fn id_of(registry: &Entity<ServerRegistry>, name: &str, cx: &App) -> ServerId {
    registry
        .read(cx)
        .find(name)
        .map(|reg| reg.id.clone())
        .unwrap_or_default()
}

pub fn tab_color(name: &str) -> Option<Hsla> {
    TAB_COLORS
        .iter()
        .find(|(color, _)| color.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| *value)
        .map(|value| rgb(value).into())
}

/// The listed colour nearest to `#rrggbb`, which is how ADS keeps one.
pub fn nearest_tab_color(hex: &str) -> Option<&'static str> {
    const HUES: [(&str, f32); 7] = [
        ("Red", 355.),
        ("Orange", 30.),
        ("Yellow", 50.),
        ("Green", 120.),
        ("Teal", 180.),
        ("Blue", 220.),
        ("Purple", 280.),
    ];
    let value = u32::from_str_radix(hex.trim().strip_prefix('#')?, 16).ok()?;
    let color: Hsla = rgb(value).into();
    let (hue, s, l) = (color.h * 360., color.s, color.l);
    if s < 0.2 || !(0.12..=0.92).contains(&l) {
        return Some("Gray");
    }
    if (15.0..45.0).contains(&hue) && l < 0.4 {
        return Some("Brown");
    }
    let apart = |to: f32| {
        let d = (hue - to).abs() % 360.;
        d.min(360. - d)
    };
    HUES.iter()
        .min_by(|a, b| apart(a.1).total_cmp(&apart(b.1)))
        .map(|(name, _)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_suggests_a_listed_colour() {
        for ty in SERVER_TYPES {
            let color = suggested_tab_color(ty.name);
            assert!(tab_color(color).is_some(), "{}: {color}", ty.name);
        }
        assert!(tab_color("None").is_none());
    }

    #[test]
    fn ads_colours_take_the_nearest() {
        for (hex, name) in [
            ("#ff0000", "Red"),
            ("#ff6600", "Orange"),
            ("#ffcc00", "Yellow"),
            ("#008000", "Green"),
            ("#008080", "Teal"),
            ("#0000ff", "Blue"),
            ("#800080", "Purple"),
            ("#993300", "Brown"),
            ("#808080", "Gray"),
            ("#ffffff", "Gray"),
        ] {
            assert_eq!(nearest_tab_color(hex), Some(name), "{hex}");
        }
        assert_eq!(nearest_tab_color("red"), None);
    }
}
