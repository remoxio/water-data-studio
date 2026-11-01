//! A text file a tab edits: read as UTF-8, and written back with the byte
//! order mark and line endings it had.

use std::path::{Path, PathBuf};

use gpui_kit::{App, Window};
use serde_json::Value;

use crate::options::Options;

const BOM: &str = "\u{feff}";
/// Where Save As last saved.
const FOLDER: &str = "files.save_folder";

#[derive(Debug, Clone, PartialEq)]
pub struct TextFile {
    pub path: PathBuf,
    crlf: bool,
    bom: bool,
}

impl TextFile {
    /// A new file, with Unix line endings.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            crlf: false,
            bom: false,
        }
    }

    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// Its text with `\n` line endings, unless it is not UTF-8 text or is
    /// larger than `limit` bytes.
    pub fn read(path: &Path, limit: Option<u64>) -> Result<(Self, String), String> {
        let failed = |err: std::io::Error| format!("{} could not be opened: {err}", path.display());
        if let Some(limit) = limit {
            let size = std::fs::metadata(path).map_err(failed)?.len();
            if size > limit {
                return Err(format!(
                    "{} is {}, too large to edit here; the most is {}.",
                    path.display(),
                    crate::value_viewer::size_text(size as usize),
                    crate::value_viewer::size_text(limit as usize)
                ));
            }
        }
        let bytes = std::fs::read(path).map_err(failed)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("{} is not UTF-8 text.", path.display()))?;
        let (text, file) = decoded(path, text);
        Ok((file, text))
    }

    /// Writes `text` as the file was: with its byte order mark and line
    /// endings.
    pub fn write(&self, text: &str) -> std::io::Result<()> {
        let text = text.replace("\r\n", "\n");
        let text = if self.crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        let bom = if self.bom { BOM } else { "" };
        wds_servers::files::write_atomic(&self.path, format!("{bom}{text}").as_bytes())
    }

    /// Asks where to save, starting at `current`'s folder or where Save As
    /// last saved; `chosen` gets the file, which keeps `current`'s byte
    /// order mark and line endings.
    pub fn ask(
        name: String,
        current: Option<&TextFile>,
        window: &mut Window,
        cx: &mut App,
        chosen: impl FnOnce(TextFile, &mut Window, &mut App) + 'static,
    ) {
        let folder = current
            .and_then(|file| file.path.parent().map(Path::to_path_buf))
            .or_else(|| match cx.global::<Options>().kept(FOLDER) {
                Some(Value::String(folder)) => Some(PathBuf::from(folder)),
                _ => None,
            })
            .filter(|folder| folder.is_dir())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        let current = current.cloned();
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(path))) = picked.await else {
                    return;
                };
                let _ = cx.update(|window, cx| {
                    if let Some(folder) = path.parent() {
                        let options = cx.global_mut::<Options>();
                        options.keep(FOLDER, Value::from(folder.to_string_lossy().as_ref()));
                        let _ = options.save();
                    }
                    let file = match current {
                        Some(current) => TextFile { path, ..current },
                        None => TextFile::new(path),
                    };
                    chosen(file, window, cx);
                });
            })
            .detach();
    }
}

fn decoded(path: &Path, text: String) -> (String, TextFile) {
    let bom = text.starts_with(BOM);
    let text = match bom {
        true => text[BOM.len()..].to_owned(),
        false => text,
    };
    let crlf = text.contains("\r\n");
    let text = match crlf {
        true => text.replace("\r\n", "\n"),
        false => text,
    };
    let file = TextFile {
        path: path.to_path_buf(),
        crlf,
        bom,
    };
    (text, file)
}

#[cfg(test)]
mod tests {
    use super::TextFile;

    #[test]
    fn keeps_the_byte_order_mark_and_line_endings() {
        let dir = std::env::temp_dir().join(format!("wds-text-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("windows.sql");
        std::fs::write(&path, "\u{feff}select 1;\r\nselect 2;\r\n").unwrap();
        let (file, text) = TextFile::read(&path, None).unwrap();
        assert_eq!(text, "select 1;\nselect 2;\n");
        file.write(&format!("{text}select 3;\n")).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "\u{feff}select 1;\r\nselect 2;\r\nselect 3;\r\n"
        );
        let unix = dir.join("unix.json");
        std::fs::write(&unix, "{}\n").unwrap();
        let (file, text) = TextFile::read(&unix, None).unwrap();
        file.write(&text).unwrap();
        assert_eq!(std::fs::read(&unix).unwrap(), b"{}\n");
        assert!(
            TextFile::read(&unix, Some(2))
                .unwrap_err()
                .contains("too large")
        );
        std::fs::write(&unix, [0xFF, 0xFE, 0x41]).unwrap();
        assert!(
            TextFile::read(&unix, None)
                .unwrap_err()
                .contains("not UTF-8")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
