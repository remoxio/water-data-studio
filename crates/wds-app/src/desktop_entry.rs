//! The app's icon. Linux desktops show a window's icon from the launcher
//! entry named after its app id, which the packages install; run from
//! anywhere else, the app writes its own. X11 also takes it from the window.

use std::sync::Arc;

pub const APP_ID: &str = "waterdatastudio";
const ICON: &[u8] = include_bytes!("../../../packaging/icons/waterdatastudio.png");

/// The window's icon, for X11.
pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    let icon = image::load_from_memory_with_format(ICON, image::ImageFormat::Png).ok()?;
    Some(Arc::new(icon.into_rgba8()))
}

/// Writes the user's launcher entry and icon, unless a package installed
/// them or an entry starts another program that is still there: copies run
/// from different places do not take it from each other. An entry of this
/// program gets its icon brought up to date.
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
    let icon_path = data
        .join("icons/hicolor/512x512/apps")
        .join(format!("{APP_ID}.png"));
    let starts = fs::read_to_string(&entry_path)
        .ok()
        .and_then(|entry| exec_program(&entry));
    match starts {
        Some(program) if program == exe => {
            if fs::read(&icon_path).ok().as_deref() != Some(ICON) {
                write(&icon_path, ICON);
            }
            return;
        }
        Some(program) if !program.is_absolute() || program.exists() => return,
        _ => {}
    }
    let entry = ENTRY.replace("Exec=waterdatastudio", &format!("Exec={}", exec_arg(&exe)));
    write(&entry_path, entry.as_bytes());
    write(&icon_path, ICON);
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn the_icon_decodes() {
        let icon = window_icon().expect("decodes");
        assert_eq!((icon.width(), icon.height()), (512, 512));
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
