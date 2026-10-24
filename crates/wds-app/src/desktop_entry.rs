//! The app's icon. Linux desktops show a window's icon from the launcher
//! entry named after its app id, which the packages install; run from
//! anywhere else, the app writes its own. X11 also takes it from the window.
//! macOS takes it from the app bundle; run outside one, the app sets the
//! Dock's.

use std::sync::Arc;

pub const APP_ID: &str = "waterdatastudio";

macro_rules! icons {
    ($($size:literal),*) => {
        &[$((
            $size,
            include_bytes!(concat!(
                "../../../packaging/icons/hicolor/", $size, "x", $size, "/apps/waterdatastudio.png"
            )) as &[u8],
        )),*]
    };
}

/// The icon in each size the desktop may want, as the packages install it.
const ICONS: &[(u32, &[u8])] = icons!(16, 22, 24, 32, 36, 48, 64, 72, 96, 128, 192, 256, 512);

/// The app's icon for the About box.
pub fn logo() -> &'static [u8] {
    ICONS
        .iter()
        .find(|(size, _)| *size == 128)
        .map(|(_, png)| *png)
        .expect("the 128 px icon")
}

/// The window's icon, for X11.
pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    let (_, png) = ICONS.iter().find(|(size, _)| *size == 256)?;
    let icon = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    Some(Arc::new(icon.into_rgba8()))
}

/// Writes the user's launcher entry and icons, unless a package installed
/// them or an entry starts another program that is still there: copies run
/// from different places do not take it from each other. An entry of this
/// program gets its icons brought up to date.
#[cfg(target_os = "linux")]
pub fn install() {
    use std::path::Path;
    use std::{env, fs};

    const ENTRY: &str = include_str!("../../../packaging/linux/waterdatastudio.desktop");

    let file = format!("{APP_ID}.desktop");
    if Path::new("/usr/share/applications").join(&file).exists() {
        return;
    }
    let (Some(data), Ok(exe)) = (dirs::data_dir(), env::current_exe()) else {
        return;
    };
    let write = |path: &Path, contents: &[u8]| {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(path, contents);
    };
    let entry_path = data.join("applications").join(file);
    let icons = || {
        for (size, png) in ICONS {
            let path = data.join(format!("icons/hicolor/{size}x{size}/apps/{APP_ID}.png"));
            if fs::read(&path).ok().as_deref() != Some(*png) {
                write(&path, png);
            }
        }
    };
    let starts = fs::read_to_string(&entry_path)
        .ok()
        .and_then(|entry| exec_program(&entry));
    match starts {
        Some(program) if program == exe => return icons(),
        Some(program) if !program.is_absolute() || program.exists() => return,
        _ => {}
    }
    let entry = ENTRY.replace("Exec=waterdatastudio", &format!("Exec={}", exec_arg(&exe)));
    write(&entry_path, entry.as_bytes());
    icons();
}

/// The program of the entry's Exec line.
#[cfg(target_os = "linux")]
fn exec_program(entry: &str) -> Option<std::path::PathBuf> {
    let exec = entry.lines().find_map(|line| line.strip_prefix("Exec="))?;
    let exec = exec.replace("\\\\", "\\");
    let program = match exec.strip_prefix('"') {
        Some(quoted) => {
            let mut program = String::new();
            let mut chars = quoted.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => program.extend(chars.next()),
                    c => program.push(c),
                }
            }
            program
        }
        None => exec.split_whitespace().next()?.to_owned(),
    };
    Some(program.into())
}

/// `path` quoted as the Desktop Entry spec quotes Exec arguments, then
/// escaped as its strings are.
#[cfg(target_os = "linux")]
fn exec_arg(path: &std::path::Path) -> String {
    let mut arg = String::from("\"");
    for c in path.to_string_lossy().chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            arg.push('\\');
        }
        arg.push(c);
    }
    arg.push('"');
    arg.replace('\\', "\\\\")
}

/// Gives the Dock the app's icon when it runs outside its bundle, where
/// macOS shows a bare executable's.
#[cfg(target_os = "macos")]
pub fn set_dock_icon() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    const ICNS: &[u8] = include_bytes!("../../../packaging/icons/waterdatastudio.icns");
    let bundled = std::env::current_exe().is_ok_and(|exe| {
        exe.ancestors()
            .any(|dir| dir.extension() == Some("app".as_ref()))
    });
    let Some(main_thread) = MainThreadMarker::new().filter(|_| !bundled) else {
        return;
    };
    if let Some(icon) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(ICNS)) {
        let app = NSApplication::sharedApplication(main_thread);
        // SAFETY: on the main thread, with an image.
        unsafe { app.setApplicationIconImage(Some(&icon)) };
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn the_icon_decodes() {
        let icon = window_icon().expect("decodes");
        assert_eq!((icon.width(), icon.height()), (256, 256));
    }

    #[test]
    fn exec_lines_name_the_program_they_start() {
        for path in [
            "/opt/wds/waterdatastudio",
            "/home/a b/\"w\"$x/waterdatastudio",
        ] {
            let line = format!("Exec={}", exec_arg(Path::new(path)));
            assert_eq!(
                exec_program(&line).as_deref(),
                Some(Path::new(path)),
                "{line}"
            );
        }
        assert_eq!(
            exec_program("[Desktop Entry]\nExec=waterdatastudio %F\n").as_deref(),
            Some(Path::new("waterdatastudio"))
        );
    }
}
