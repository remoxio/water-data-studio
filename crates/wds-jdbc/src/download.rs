//! Drivers downloaded on first use: the jars `downloads.txt` lists, each
//! checked against its pinned SHA-256 before a class loader reads it.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

const LIST: &str = include_str!("downloads.txt");
const MAVEN_CENTRAL: &str = "https://repo1.maven.org/maven2/";

pub struct Download {
    pub jar: &'static str,
    pub url: String,
    pub sha256: &'static str,
}

/// The jars Water Data Studio downloads.
pub fn list() -> impl Iterator<Item = Download> {
    LIST.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let mut parts = line.split('|');
            let (jar, url, sha256) = (parts.next()?, parts.next()?, parts.next()?);
            let url = match url.starts_with("https://") {
                true => url.to_owned(),
                false => format!("{MAVEN_CENTRAL}{url}"),
            };
            Some(Download { jar, url, sha256 })
        })
}

/// The jars checked in this run, so each is read once.
static CHECKED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Makes `dir/jar` the pinned jar, downloading it when it is missing or
/// another one; a jar not on the list is left as it is.
pub fn ensure(dir: &Path, jar: &str) -> Result<()> {
    let Some(download) = list().find(|download| download.jar == jar) else {
        return Ok(());
    };
    let path = dir.join(jar);
    // shortcut: one download at a time, so a second connection waits for
    // the first's; per-jar locks if drivers download slowly side by side.
    let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    if checked.contains(&path) {
        return Ok(());
    }
    let pinned = File::open(&path)
        .and_then(|file| sha256(file, io::sink()))
        .is_ok_and(|sum| sum == download.sha256);
    if !pinned {
        fetch(&download, &path).map_err(|reason| Error::DriverDownload {
            jar: jar.to_owned(),
            url: download.url.clone(),
            reason,
        })?;
    }
    checked.push(path);
    Ok(())
}

fn fetch(download: &Download, path: &Path) -> std::result::Result<(), String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        .build()
        .into();
    let body = agent
        .get(&download.url)
        .call()
        .map_err(|err| err.to_string())?
        .into_body()
        .into_reader();
    // Its own name, as another Water Data Studio may download it too.
    let part = dir.join(format!("{}.{}.part", download.jar, std::process::id()));
    let sum = File::create(&part).and_then(|mut file| {
        let sum = sha256(body, &mut file)?;
        file.sync_all()?;
        Ok(sum)
    });
    let renamed = match sum {
        Ok(sum) if sum == download.sha256 => fs::rename(&part, path).map_err(|err| err.to_string()),
        Ok(sum) => Err(format!("its SHA-256 is {sum}, not {}", download.sha256)),
        Err(err) => Err(err.to_string()),
    };
    if renamed.is_err() {
        let _ = fs::remove_file(&part);
    }
    renamed
}

/// Copies `from` to `to` and returns its SHA-256 in hex.
fn sha256(mut from: impl Read, mut to: impl Write) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 64 * 1024];
    loop {
        let read = from.read(&mut buf)?;
        if read == 0 {
            return Ok(format!("{:x}", hasher.finalize()));
        }
        hasher.update(&buf[..read]);
        to.write_all(&buf[..read])?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivers::BUILTIN;

    #[test]
    fn list_is_well_formed() {
        let lines = LIST
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .count();
        let downloads: Vec<Download> = list().collect();
        assert_eq!(downloads.len(), lines);
        for download in &downloads {
            assert!(download.jar.ends_with(".jar"), "{}", download.jar);
            assert!(download.url.starts_with("https://"), "{}", download.url);
            assert_eq!(download.sha256.len(), 64, "{}", download.jar);
            assert!(
                download
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
    }

    /// SAP publishes jConnect only inside its products.
    #[test]
    fn every_builtin_jar_downloads() {
        for jar in BUILTIN.iter().flat_map(|spec| spec.jars) {
            assert!(
                *jar == "jconn4.jar" || list().any(|download| download.jar == *jar),
                "{jar} is not in downloads.txt"
            );
        }
    }

    #[test]
    fn hashes_what_it_copies() {
        let mut copy = Vec::new();
        let sum = sha256(&b"abc"[..], &mut copy).unwrap();
        assert_eq!(
            sum,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(copy, b"abc");
    }
}
