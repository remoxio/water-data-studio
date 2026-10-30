//! The Query Analyzers' history: each window's script, and where it runs,
//! kept in a file of WDS's folder as it changes. The windows open again at
//! the next start; closing one deletes its file.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, io};

use serde::{Deserialize, Serialize};
use wds_servers::registry::config_dir;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub server: String,
    pub database: String,
    pub schema: Option<String>,
    /// The file it edits, and whether the text changed since saved there.
    pub file: Option<PathBuf>,
    pub edited: bool,
    pub text: String,
}

fn folder() -> PathBuf {
    config_dir().join("history")
}

fn path(id: &str) -> PathBuf {
    folder().join(format!("{id}.json"))
}

/// A new window's name in the history; names sort in the order the
/// windows opened.
pub fn new_id() -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let millis = chrono::Local::now().timestamp_millis();
    let count = COUNT.fetch_add(1, Ordering::Relaxed) % 0x10000;
    format!("{millis:013x}{count:04x}")
}

/// Written whole to another file first, so a crash midway leaves the last.
pub fn save(id: &str, kept: &Kept) -> io::Result<()> {
    fs::create_dir_all(folder())?;
    let json = serde_json::to_vec_pretty(kept).map_err(io::Error::other)?;
    let partial = folder().join(format!("{id}.json.part"));
    fs::write(&partial, json)?;
    fs::rename(partial, path(id))
}

pub fn remove(id: &str) {
    let _ = fs::remove_file(path(id));
}

/// Every window kept, in the order they opened; files that cannot be
/// read are left alone.
pub fn all() -> Vec<(String, Kept)> {
    let Ok(entries) = fs::read_dir(folder()) else {
        return Vec::new();
    };
    let mut kept: Vec<(String, Kept)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let id = path
                .file_name()?
                .to_str()?
                .strip_suffix(".json")?
                .to_owned();
            let json = fs::read(&path).ok()?;
            Some((id, serde_json::from_slice(&json).ok()?))
        })
        .collect();
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_sort_in_order_of_opening() {
        let ids: Vec<String> = (0..5).map(|_| new_id()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        assert!(ids.windows(2).all(|pair| pair[0] != pair[1]));
    }
}
