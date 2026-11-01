//! Passwords kept in the connection files, encrypted with AES-256-GCM under
//! a key of the settings folder's own (`passwords.key`, made when the first
//! one is saved). Copying the folder takes the key along, so it works on
//! another machine; a `.conn` file on its own shows no password.

use std::fs;
use std::io;
use std::path::Path;

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Key, Nonce};

const KEY_FILE: &str = "passwords.key";
/// Marks the way a password was sealed, so another can follow.
const PREFIX: &str = "aes1:";

fn cipher(dir: &Path, create: bool) -> io::Result<Option<Aes256Gcm>> {
    let path = dir.join(KEY_FILE);
    let key = match fs::read(&path) {
        Ok(key) if key.len() == 32 => key,
        Ok(_) => return Err(io::Error::other(format!("{} is not a key", path.display()))),
        Err(err) if err.kind() == io::ErrorKind::NotFound && create => {
            let key = Aes256Gcm::generate_key(OsRng).to_vec();
            fs::create_dir_all(dir)?;
            match create_key(&path, &key) {
                Ok(()) => key,
                // Another program made one meanwhile: it is the key.
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    return cipher(dir, false);
                }
                Err(err) => return Err(err),
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    Ok(Some(Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key))))
}

/// Written whole, only its owner let read it, then linked in where no key
/// is: a crash leaves no half key, and two programs no two keys.
fn create_key(path: &Path, key: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let partial = path.with_extension(format!("key.{}.part", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&partial).and_then(|mut file| {
        file.write_all(key)?;
        file.sync_all()
    });
    let linked = written.and_then(|()| match fs::hard_link(&partial, path) {
        // A file system without links.
        Err(err) if err.kind() != io::ErrorKind::AlreadyExists && !path.exists() => {
            fs::rename(&partial, path)
        }
        linked => linked,
    });
    let _ = fs::remove_file(&partial);
    linked
}

/// `password` as a connection file keeps it, under the key of `dir`.
pub fn seal(dir: &Path, password: &str) -> io::Result<String> {
    let cipher = cipher(dir, true)?.expect("made when missing");
    let nonce = Aes256Gcm::generate_nonce(OsRng);
    let sealed = cipher
        .encrypt(&nonce, password.as_bytes())
        .map_err(|_| io::Error::other("the password could not be encrypted"))?;
    Ok(format!("{PREFIX}{}{}", hex(&nonce), hex(&sealed)))
}

/// The password a connection file keeps; `None` without the key it was
/// sealed with.
pub fn open(dir: &Path, sealed: &str) -> Option<String> {
    let bytes = unhex(sealed.strip_prefix(PREFIX)?)?;
    if bytes.len() < 12 {
        return None;
    }
    let (nonce, sealed) = bytes.split_at(12);
    let cipher = cipher(dir, false).ok()??;
    let plain = cipher.decrypt(Nonce::from_slice(nonce), sealed).ok()?;
    String::from_utf8(plain).ok()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seals_with_the_folders_key() {
        let dir = std::env::temp_dir().join(format!("wds-secret-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let sealed = seal(&dir, "Wds_Test_2026").unwrap();
        assert!(!sealed.contains("Wds_Test_2026"));
        assert_ne!(sealed, seal(&dir, "Wds_Test_2026").unwrap());
        assert_eq!(open(&dir, &sealed).as_deref(), Some("Wds_Test_2026"));
        assert_eq!(open(&dir, "aes1:00"), None);
        // Another folder's key opens nothing.
        let other = dir.join("other");
        seal(&other, "x").unwrap();
        assert_eq!(open(&other, &sealed), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
