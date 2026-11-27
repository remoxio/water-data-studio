//! The Query Analyzers' history: each window's script, where it runs and
//! the workspace it is in, kept in a file of WDS's folder as it changes. The
//! windows open again at the next start; closing one deletes its file.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, io};

use serde::{Deserialize, Serialize};
use wds_servers::registry::config_dir;
use wds_servers::{Registration, ServerId};

use crate::query_window::Output;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// What it runs on; files from before IDs have only the name.
    #[serde(default)]
    pub server_id: Option<ServerId>,
    /// The server's name when kept: finds the server of such files.
    pub server: String,
    pub database: String,
    pub schema: Option<String>,
    /// The file it edits, and whether the text changed since saved there.
    pub file: Option<PathBuf>,
    pub edited: bool,
    pub text: String,
    /// The workspace it is in, from the left.
    #[serde(default)]
    pub area: usize,
    /// How its results show, and showed before hidden.
    #[serde(default)]
    pub output: Output,
    #[serde(default)]
    pub shown: Output,
}

impl Kept {
    /// Its server: by ID, or, kept before IDs, by the name it had.
    pub fn server_in<'a>(&self, servers: &'a [Registration]) -> Option<&'a Registration> {
        match &self.server_id {
            Some(id) => servers.iter().find(|reg| reg.id == *id),
            None => servers.iter().find(|reg| reg.name == self.server),
        }
    }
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

pub fn save(id: &str, kept: &Kept) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(kept).map_err(io::Error::other)?;
    wds_servers::files::write_atomic(&path(id), &json)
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

    /// A window kept on a server finds it renamed; one kept before IDs
    /// finds it by the name it had.
    #[test]
    fn finds_its_server_renamed_or_by_its_old_name() {
        let server = |name: &str| Registration {
            id: ServerId::new(),
            name: name.into(),
            ..Default::default()
        };
        let mut servers = vec![server("Production"), server("Test")];
        let kept = Kept {
            server_id: Some(servers[0].id.clone()),
            server: "Production".into(),
            database: "sales".into(),
            schema: None,
            file: None,
            edited: false,
            text: "select 1".into(),
            area: 1,
            output: Output::Text,
            shown: Output::Text,
        };
        servers[0].name = "Production (old)".into();
        assert_eq!(kept.server_in(&servers).unwrap().name, "Production (old)");

        let old: Kept = serde_json::from_str(
            r#"{"server": "Test", "database": "", "schema": null, "file": null, "edited": false, "text": ""}"#,
        )
        .unwrap();
        assert_eq!(old.server_id, None);
        assert_eq!(old.area, 0);
        assert_eq!(old.output, Output::Grid);
        assert_eq!(old.server_in(&servers).unwrap().id, servers[1].id);
        servers[1].name = "Renamed".into();
        assert!(old.server_in(&servers).is_none());
    }

    #[test]
    fn ids_sort_in_order_of_opening() {
        let ids: Vec<String> = (0..5).map(|_| new_id()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        assert!(ids.windows(2).all(|pair| pair[0] != pair[1]));
    }
}
