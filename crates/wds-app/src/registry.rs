//! Registered servers, saved as JSON in the user's config directory.
//! Passwords never go into that file: with "Remember Password" they are kept
//! in the operating system's credential store (Secret Service, Keychain,
//! Windows Credential Manager).

use std::path::PathBuf;
use std::{env, fs, io};

use crate::servers::Registration;

const KEYRING_SERVICE: &str = "Water Data Studio";

pub struct ServerRegistry {
    path: PathBuf,
    servers: Vec<Registration>,
}

impl ServerRegistry {
    /// Loads `servers.json` from `WDS_CONFIG_DIR`, or else from the
    /// platform's config directory. A missing file means no servers yet.
    pub fn load() -> io::Result<Self> {
        let path = config_dir().join("servers.json");
        let servers = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(io::Error::other)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(err) => return Err(err),
        };
        Ok(Self { path, servers })
    }

    /// A registry that is never written, used when loading failed.
    pub fn empty() -> Self {
        Self {
            path: config_dir().join("servers.json"),
            servers: Vec::new(),
        }
    }

    pub fn servers(&self) -> &[Registration] {
        &self.servers
    }

    pub fn find(&self, name: &str) -> Option<&Registration> {
        self.servers.iter().find(|s| s.name == name)
    }

    /// Adds `reg`, or replaces the registration called `previous_name`, and
    /// writes the file. The password goes to the credential store only when
    /// `reg.remember_password` is set; otherwise any stored one is removed.
    pub fn save(&mut self, previous_name: Option<&str>, reg: Registration) -> Result<(), String> {
        let name = reg.name.trim();
        if name.is_empty() {
            return Err("Enter a name for the server.".into());
        }
        if self
            .servers
            .iter()
            .any(|s| s.name == name && Some(s.name.as_str()) != previous_name)
        {
            return Err(format!("A server named \"{name}\" is already registered."));
        }

        // Only remembering a password needs the credential store, so saving
        // without one still works where no store is available.
        if reg.remember_password {
            keyring::Entry::new(KEYRING_SERVICE, name)
                .and_then(|entry| entry.set_password(&reg.password))
                .map_err(|e| format!("Could not store the password in the system keychain: {e}"))?;
        } else {
            forget_password(name);
        }
        if let Some(previous) = previous_name.filter(|p| *p != name) {
            forget_password(previous);
        }

        let reg = Registration {
            name: name.to_owned(),
            ..reg
        };
        match previous_name.and_then(|p| self.servers.iter().position(|s| s.name == p)) {
            Some(ix) => self.servers[ix] = reg,
            None => self.servers.push(reg),
        }
        self.servers.sort_by_key(|s| s.name.to_lowercase());
        self.write()
            .map_err(|e| format!("Could not save {}: {e}", self.path.display()))
    }

    /// Unregisters `name`, forgetting its password, and writes the file.
    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        self.servers.retain(|s| s.name != name);
        forget_password(name);
        self.write()
            .map_err(|e| format!("Could not save {}: {e}", self.path.display()))
    }

    /// The remembered password of `reg`, if any.
    pub fn password(reg: &Registration) -> Option<String> {
        if !reg.remember_password {
            return None;
        }
        keyring::Entry::new(KEYRING_SERVICE, &reg.name)
            .and_then(|entry| entry.get_password())
            .ok()
    }

    fn write(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(&self.servers).map_err(io::Error::other)?;
        fs::write(&self.path, json)
    }
}

fn forget_password(name: &str) {
    // A missing entry or an unavailable store leaves nothing to forget.
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, name) {
        let _ = entry.delete_credential();
    }
}

pub(crate) fn config_dir() -> PathBuf {
    env::var_os("WDS_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::config_dir().map(|dir| dir.join("waterdatastudio")))
        .unwrap_or_else(|| PathBuf::from("."))
}
