//! The main window's size and place, kept in window.json as they change,
//! for the next start.

use std::path::PathBuf;
use std::{fs, io};

use gpui_kit::{App, Bounds, DisplayId, Pixels, WindowBounds};
use serde::{Deserialize, Serialize};
use wds_servers::registry::config_dir;

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Kept {
    Windowed(Bounds<Pixels>),
    /// The bounds it has when no longer maximized.
    Maximized(Bounds<Pixels>),
    Fullscreen(Bounds<Pixels>),
}

fn path() -> PathBuf {
    config_dir().join("window.json")
}

pub fn save(bounds: WindowBounds) -> io::Result<()> {
    let kept = match bounds {
        WindowBounds::Windowed(bounds) => Kept::Windowed(bounds),
        WindowBounds::Maximized(bounds) => Kept::Maximized(bounds),
        WindowBounds::Fullscreen(bounds) => Kept::Fullscreen(bounds),
    };
    let json = serde_json::to_vec_pretty(&kept).map_err(io::Error::other)?;
    wds_servers::files::write_atomic(&path(), &json)
}

/// As kept, and the display it is on, where X11 then opens it exactly;
/// off every display, as on one since removed, the same size centered on
/// the main display.
pub fn load(cx: &App) -> Option<(WindowBounds, Option<DisplayId>)> {
    let kept: Kept = serde_json::from_slice(&fs::read(path()).ok()?).ok()?;
    let (Kept::Windowed(bounds) | Kept::Maximized(bounds) | Kept::Fullscreen(bounds)) = kept;
    let display = cx
        .displays()
        .into_iter()
        .find(|display| display.bounds().intersects(&bounds))
        .map(|display| display.id());
    let bounds = match display {
        Some(_) => bounds,
        None => Bounds::centered(None, bounds.size, cx),
    };
    let bounds = match kept {
        Kept::Windowed(_) => WindowBounds::Windowed(bounds),
        Kept::Maximized(_) => WindowBounds::Maximized(bounds),
        Kept::Fullscreen(_) => WindowBounds::Fullscreen(bounds),
    };
    Some((bounds, display))
}
