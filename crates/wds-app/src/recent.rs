//! File › Open Recent's files, newest first, kept in options.json.

use std::path::Path;

use gpui_kit::App;
use serde_json::Value;

use crate::options::Options;

const KEY: &str = "recent.files";
const MOST: usize = 10;

pub fn files(cx: &App) -> Vec<String> {
    match cx.global::<Options>().kept(KEY) {
        Some(Value::Array(files)) => files
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// Puts `path` first.
pub fn add(path: &Path, cx: &mut App) {
    let path = path.to_string_lossy().into_owned();
    let mut files = files(cx);
    files.retain(|file| *file != path);
    files.insert(0, path);
    files.truncate(MOST);
    keep(files, cx);
}

/// Takes out a file that is gone.
pub fn remove(path: &Path, cx: &mut App) {
    let path = path.to_string_lossy();
    let mut files = files(cx);
    files.retain(|file| *file != path);
    keep(files, cx);
}

pub fn clear(cx: &mut App) {
    keep(Vec::new(), cx);
}

fn keep(files: Vec<String>, cx: &mut App) {
    if files == self::files(cx) {
        return;
    }
    let options = cx.global_mut::<Options>();
    options.keep(KEY, Value::from(files));
    let _ = options.save();
    crate::menus::refresh(cx);
}
