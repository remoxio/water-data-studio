//! Registered servers, one `.conn` file each (JSON) under `connections/` in
//! the settings folder; a server group is a folder there, and may hold groups
//! of its own. With "Remember Password" the file keeps the password too,
//! encrypted with the folder's own key (see [`crate::secret`]): copying the
//! settings folder to another machine takes everything along. Each server
//! has an ID of its own, which stays when it is renamed or moved.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use crate::{Registration, ServerId, secret};

/// The fewest characters of an ID that find a server.
pub const ID_PREFIX_MIN: usize = 4;

/// Where earlier versions kept remembered passwords.
#[cfg(feature = "keychain")]
const KEYRING_SERVICE: &str = "Water Data Studio";
/// WDS's own connection files, JSON inside.
const EXTENSION: &str = "conn";
/// What they were called before.
const OLD_EXTENSION: &str = "json";

pub struct ServerRegistry {
    /// The `connections` folder.
    dir: PathBuf,
    servers: Vec<Registration>,
    /// Every group's path, "/"-separated, sorted; empty ones too.
    groups: Vec<String>,
    /// The files and folders that could not be read, and why: the others
    /// load all the same.
    problems: Vec<String>,
}

impl ServerRegistry {
    /// Loads `connections/` from the settings folder. The `servers.json` of
    /// earlier versions is moved there first and kept as `servers.json.bak`.
    pub fn load() -> io::Result<Self> {
        Self::load_from(&config_dir())
    }

    pub fn load_from(config: &Path) -> io::Result<Self> {
        let dir = config.join("connections");
        let old = config.join("servers.json");
        if !dir.exists() && old.exists() {
            let servers: Vec<Registration> =
                serde_json::from_str(&fs::read_to_string(&old)?).map_err(io::Error::other)?;
            fs::create_dir_all(&dir)?;
            for reg in &servers {
                write_server(&dir, reg)?;
            }
            fs::rename(&old, config.join("servers.json.bak"))?;
        }
        let mut registry = Self {
            dir,
            servers: Vec::new(),
            groups: Vec::new(),
            problems: Vec::new(),
        };
        if registry.dir.exists() {
            fs::read_dir(&registry.dir)?;
            registry.read_folder("");
        }
        #[cfg(feature = "keychain")]
        registry.take_keychain_passwords();
        registry.sort();
        registry.give_ids();
        Ok(registry)
    }

    /// Reads the folder again for what another program changed in it, such
    /// as `wds conn`; whether anything did. Passwords given but not
    /// remembered stay.
    pub fn reload(&mut self) -> io::Result<bool> {
        let mut fresh = Self::load_from(&settings_of(&self.dir))?;
        for reg in fresh.servers.iter_mut().filter(|s| s.password.is_empty()) {
            if let Some(known) = self.servers.iter().find(|s| s.id == reg.id) {
                reg.password = known.password.clone();
            }
        }
        if (&fresh.servers, &fresh.groups) == (&self.servers, &self.groups) {
            return Ok(false);
        }
        (self.servers, self.groups) = (fresh.servers, fresh.groups);
        self.problems = fresh.problems;
        Ok(true)
    }

    /// What could not be read at the last load, a line each.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// The `connections` folder, made when missing.
    pub fn folder(&self) -> io::Result<&Path> {
        fs::create_dir_all(&self.dir)?;
        Ok(&self.dir)
    }

    /// A registry that is never written, used when loading failed.
    pub fn empty() -> Self {
        Self {
            dir: config_dir().join("connections"),
            servers: Vec::new(),
            groups: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn read_folder(&mut self, group: &str) {
        let folder = self.dir.join(group);
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(err) => return self.problems.push(format!("{}: {err}", folder.display())),
        };
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(err) => {
                    self.problems.push(format!("{}: {err}", folder.display()));
                    continue;
                }
            };
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if path.is_dir() {
                let child = join(group, &name);
                self.groups.push(child.clone());
                self.read_folder(&child);
            } else if path
                .extension()
                .is_some_and(|e| e == EXTENSION || e == OLD_EXTENSION)
            {
                match self.read_server(&path) {
                    Ok(reg) => self.servers.push(Registration {
                        group: group.to_owned(),
                        ..reg
                    }),
                    Err(err) => self.problems.push(format!("{}: {err}", path.display())),
                }
            }
        }
    }

    fn read_server(&self, path: &Path) -> io::Result<Registration> {
        let path = if path.extension().is_some_and(|e| e == OLD_EXTENSION) {
            let renamed = path.with_extension(EXTENSION);
            fs::rename(path, &renamed)?;
            renamed
        } else {
            path.to_owned()
        };
        let text = fs::read_to_string(&path)?;
        let invalid = io::Error::other;
        let json: serde_json::Value = serde_json::from_str(&text).map_err(invalid)?;
        let settings = settings_of(&self.dir);
        let password = json
            .get("password")
            .and_then(|sealed| sealed.as_str())
            .and_then(|sealed| secret::open(&settings, sealed))
            .unwrap_or_default();
        let sealed_at = |at: &str| json.pointer(at).and_then(|v| v.as_str()).map(str::to_owned);
        let (ssh_secret, ssl_password) = (sealed_at("/ssh/secret"), sealed_at("/ssl/password"));
        // Files from before the Driver tab: the type's properties
        // were in its URL.
        let has_properties = json.get("properties").is_some();
        let mut reg: Registration = serde_json::from_value(json).map_err(invalid)?;
        if !has_properties {
            reg.properties = crate::default_properties(&reg.server_type);
        }
        // A type renamed since.
        if let Some(ty) = crate::by_name(&reg.server_type) {
            reg.server_type = ty.name.to_owned();
        }
        for property in reg.properties.iter_mut().filter(|p| p.is_secret()) {
            if let Some(value) = secret::open(&settings, &property.value) {
                property.value = value;
            }
        }
        if let Some(sealed) = ssh_secret {
            reg.ssh.secret = secret::open(&settings, &sealed).unwrap_or_default();
        }
        if let Some(sealed) = ssl_password {
            reg.ssl.password = secret::open(&settings, &sealed).unwrap_or_default();
        }
        Ok(Registration { password, ..reg })
    }

    /// Earlier versions kept remembered passwords in the system keychain:
    /// moved into the files, once.
    #[cfg(feature = "keychain")]
    fn take_keychain_passwords(&mut self) {
        for ix in 0..self.servers.len() {
            let reg = &self.servers[ix];
            if !reg.remember_password || !reg.password.is_empty() {
                continue;
            }
            let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &reg.name) else {
                continue;
            };
            let Ok(password) = entry.get_password() else {
                continue;
            };
            self.servers[ix].password = password;
            if self.write(&self.servers[ix]).is_ok() {
                let _ = entry.delete_credential();
            }
        }
    }

    /// Files from before IDs get one, and so does a copy of another's file:
    /// the older file keeps it.
    fn give_ids(&mut self) {
        let modified = |reg: &Registration| {
            fs::metadata(file_of(&self.dir, reg))
                .and_then(|m| m.modified())
                .ok()
        };
        let mut order: Vec<usize> = (0..self.servers.len()).collect();
        order.sort_by_key(|&ix| modified(&self.servers[ix]));
        let mut seen = std::collections::HashSet::new();
        for ix in order {
            if seen.insert(self.servers[ix].id.clone()) && !self.servers[ix].id.is_empty() {
                continue;
            }
            self.servers[ix].id = ServerId::new();
            seen.insert(self.servers[ix].id.clone());
            let _ = self.write(&self.servers[ix]);
        }
    }

    fn sort(&mut self) {
        self.servers.sort_by_key(|s| s.name.to_lowercase());
        self.groups.sort_by_key(|g| g.to_lowercase());
    }

    pub fn servers(&self) -> &[Registration] {
        &self.servers
    }

    pub fn groups(&self) -> &[String] {
        &self.groups
    }

    pub fn find(&self, name: &str) -> Option<&Registration> {
        self.servers.iter().find(|s| s.name == name)
    }

    pub fn get(&self, id: &ServerId) -> Option<&Registration> {
        self.servers.iter().find(|s| s.id == *id)
    }

    /// The server with the ID, or the only one whose ID starts with it.
    pub fn find_id(&self, id: &str) -> Result<&Registration, String> {
        let id = id.trim().to_lowercase();
        if let Some(reg) = self.servers.iter().find(|s| s.id.as_str() == id) {
            return Ok(reg);
        }
        if id.len() < ID_PREFIX_MIN {
            return Err(format!(
                "\"{id}\" is too short: give the ID, or at least {ID_PREFIX_MIN} characters of it."
            ));
        }
        let found: Vec<&Registration> = self
            .servers
            .iter()
            .filter(|s| s.id.as_str().starts_with(&id))
            .collect();
        match found[..] {
            [reg] => Ok(reg),
            [] => Err(format!("No connection has the ID \"{id}\".")),
            _ => Err(format!(
                "Several connections' IDs start with \"{id}\":\n{}",
                found
                    .iter()
                    .map(|s| format!("  {}  {}", s.id.as_str(), s.name))
                    .collect::<Vec<_>>()
                    .join("\n")
            )),
        }
    }

    /// Adds `reg` to its group, or replaces the registration called
    /// `previous_name`, and writes its file, with the password when
    /// `reg.remember_password` is set.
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

        let previous = previous_name.and_then(|p| self.servers.iter().position(|s| s.name == p));
        let mut reg = Registration {
            name: name.to_owned(),
            ..reg
        };
        if let Some(ix) = previous
            && reg.id.is_empty()
        {
            reg.id = self.servers[ix].id.clone();
        }
        // A clone's is another's.
        let taken = |id: &ServerId| {
            self.servers
                .iter()
                .enumerate()
                .any(|(ix, s)| s.id == *id && Some(ix) != previous)
        };
        if reg.id.is_empty() || taken(&reg.id) {
            reg.id = ServerId::new();
        }
        self.write(&reg)?;
        if let Some(ix) = previous {
            let old = &self.servers[ix];
            if file_of(&self.dir, old) != file_of(&self.dir, &reg)
                && let Err(err) = self.delete_file(old)
            {
                // Not two files of one server.
                let _ = self.delete_file(&reg);
                return Err(err);
            }
        }
        self.add_group(&reg.group);
        match previous {
            Some(ix) => self.servers[ix] = reg,
            None => self.servers.push(reg),
        }
        self.sort();
        Ok(())
    }

    /// Unregisters `name`, deleting its file and the password in it.
    pub fn remove(&mut self, name: &str) -> Result<(), String> {
        if let Some(reg) = self.find(name).cloned() {
            self.delete_file(&reg)?;
        }
        self.servers.retain(|s| s.name != name);
        Ok(())
    }

    /// Moves the server to `group` ("" for none).
    pub fn move_server(&mut self, name: &str, group: &str) -> Result<(), String> {
        let Some(ix) = self.servers.iter().position(|s| s.name == name) else {
            return Ok(());
        };
        let moved = Registration {
            group: group.to_owned(),
            ..self.servers[ix].clone()
        };
        let (from, to) = (
            file_of(&self.dir, &self.servers[ix]),
            file_of(&self.dir, &moved),
        );
        fs::rename(&from, &to).map_err(|e| format!("Could not move {}: {e}", from.display()))?;
        self.servers[ix] = moved;
        Ok(())
    }

    /// Makes the group `name` in `parent` ("" for none).
    pub fn create_group(&mut self, parent: &str, name: &str) -> Result<(), String> {
        let path = join(parent, &group_name(name)?);
        if self.groups.iter().any(|g| g.eq_ignore_ascii_case(&path)) {
            return Err(format!(
                "There is a server group named \"{name}\" there already."
            ));
        }
        let dir = self.dir.join(&path);
        fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        self.groups.push(path);
        self.sort();
        Ok(())
    }

    /// Lists `group` and the groups it is in, as writing a server made
    /// their folders.
    fn add_group(&mut self, group: &str) {
        let mut path = String::new();
        for part in group.split('/').filter(|p| !p.is_empty()) {
            path = join(&path, part);
            if !self.groups.contains(&path) {
                self.groups.push(path.clone());
            }
        }
    }

    /// Renames the group, with all it holds.
    pub fn rename_group(&mut self, group: &str, name: &str) -> Result<(), String> {
        let parent = group.rsplit_once('/').map_or("", |(parent, _)| parent);
        self.relocate_group(group, join(parent, &group_name(name)?))
    }

    /// Moves the group into `parent` ("" for none), with all it holds.
    pub fn move_group(&mut self, group: &str, parent: &str) -> Result<(), String> {
        if parent == group || parent.starts_with(&format!("{group}/")) {
            return Err(format!(
                "The server group \"{group}\" cannot go into itself or a group of its own."
            ));
        }
        let name = group.rsplit('/').next().unwrap_or(group);
        self.relocate_group(group, join(parent, name))
    }

    /// The group, its groups and their servers, from `group` to `renamed`.
    fn relocate_group(&mut self, group: &str, renamed: String) -> Result<(), String> {
        if renamed == group {
            return Ok(());
        }
        if self.groups.iter().any(|g| g.eq_ignore_ascii_case(&renamed)) {
            let name = renamed.rsplit('/').next().unwrap_or(&renamed);
            return Err(format!(
                "There is a server group named \"{name}\" there already."
            ));
        }
        let (from, to) = (self.dir.join(group), self.dir.join(&renamed));
        fs::rename(&from, &to).map_err(|e| format!("Could not move {}: {e}", from.display()))?;
        let moved = |path: &str| {
            path.strip_prefix(group)
                .filter(|rest| rest.is_empty() || rest.starts_with('/'))
                .map(|rest| format!("{renamed}{rest}"))
        };
        for g in &mut self.groups {
            if let Some(path) = moved(g) {
                *g = path;
            }
        }
        for s in &mut self.servers {
            if let Some(path) = moved(&s.group) {
                s.group = path;
            }
        }
        self.sort();
        Ok(())
    }

    /// Deletes the group; it must hold no servers, in it or its groups.
    pub fn delete_group(&mut self, group: &str) -> Result<(), String> {
        let within = |path: &str| path == group || path.starts_with(&format!("{group}/"));
        if self.servers.iter().any(|s| within(&s.group)) {
            return Err(format!(
                "The server group \"{group}\" has servers: move them out or unregister them first."
            ));
        }
        let dir = self.dir.join(group);
        fs::remove_dir_all(&dir).map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
        self.groups.retain(|g| !within(g));
        Ok(())
    }

    /// The remembered password of `reg`, if any; a blank one too.
    pub fn password(reg: &Registration) -> Option<String> {
        Some(reg.password.clone()).filter(|_| reg.remember_password)
    }

    fn write(&self, reg: &Registration) -> Result<(), String> {
        write_server(&self.dir, reg).map_err(|e| {
            let path = file_of(&self.dir, reg);
            format!("Could not save {}: {e}", path.display())
        })
    }

    fn delete_file(&self, reg: &Registration) -> Result<(), String> {
        let path = file_of(&self.dir, reg);
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(format!("Could not delete {}: {e}", path.display()))
            }
            _ => Ok(()),
        }
    }
}

fn write_server(dir: &Path, reg: &Registration) -> io::Result<()> {
    let path = file_of(dir, reg);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut json = serde_json::to_value(reg).map_err(io::Error::other)?;
    if reg.remember_password && !reg.password.is_empty() {
        let sealed = secret::seal(&settings_of(dir), &reg.password)?;
        json["password"] = serde_json::Value::String(sealed);
    }
    for (ix, property) in reg.properties.iter().enumerate() {
        if property.is_secret() && !property.value.is_empty() {
            let sealed = secret::seal(&settings_of(dir), &property.value)?;
            json["properties"][ix]["value"] = serde_json::Value::String(sealed);
        }
    }
    if reg.ssh.enabled && !reg.ssh.secret.is_empty() {
        let sealed = secret::seal(&settings_of(dir), &reg.ssh.secret)?;
        json["ssh"]["secret"] = serde_json::Value::String(sealed);
    }
    if !reg.ssl.is_empty() && !reg.ssl.password.is_empty() {
        let sealed = secret::seal(&settings_of(dir), &reg.ssl.password)?;
        json["ssl"]["password"] = serde_json::Value::String(sealed);
    }
    // An empty list is kept: it is not a file from before the Driver tab.
    if reg.properties.is_empty() {
        json["properties"] = serde_json::Value::Array(Vec::new());
    }
    let json = serde_json::to_string_pretty(&json).map_err(io::Error::other)?;
    crate::files::write_atomic(&path, json.as_bytes())
}

/// The settings folder `connections/` is in, which holds the key.
fn settings_of(connections: &Path) -> PathBuf {
    connections
        .parent()
        .map_or_else(|| connections.to_owned(), Path::to_owned)
}

/// The server's name as a file name: characters no file system takes are
/// written as %XX.
fn file_of(dir: &Path, reg: &Registration) -> PathBuf {
    let mut file = String::new();
    for c in reg.name.chars() {
        if matches!(
            c,
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '%'
        ) || c.is_control()
        {
            file.push_str(&format!("%{:02X}", c as u32));
        } else {
            file.push(c);
        }
    }
    dir.join(&reg.group).join(format!("{file}.{EXTENSION}"))
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

/// The group path `path`, "/" between nested groups, as it is kept: groups
/// that are there already in another case are those.
pub fn group_path(registry: &ServerRegistry, path: &str) -> Result<String, String> {
    let mut kept = String::new();
    for part in path.split('/').filter(|p| !p.trim().is_empty()) {
        let next = join(&kept, &group_name(part)?);
        kept = registry
            .groups
            .iter()
            .find(|g| g.eq_ignore_ascii_case(&next))
            .cloned()
            .unwrap_or(next);
    }
    Ok(kept)
}

/// A group's name, which is a folder's.
fn group_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name for the server group.".into());
    }
    if name == "."
        || name == ".."
        || name.chars().any(|c| {
            matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
        })
    {
        return Err(format!(
            "\"{name}\" cannot be a server group's name: leave out / \\ : * ? \" < > |."
        ));
    }
    Ok(name.to_owned())
}

/// The settings folder: `WDS_CONFIG_DIR`, else `.waterdatastudio` in the
/// home folder; the old one until [`move_old_settings`] has moved it.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = env::var_os("WDS_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    let dir = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".waterdatastudio");
    match old_config_dir() {
        Some(old) if !dir.exists() && old.exists() => old,
        _ => dir,
    }
}

/// Where earlier versions kept the settings: the platform's config folder.
fn old_config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("waterdatastudio"))
}

/// Moves the settings of earlier versions to `~/.waterdatastudio`, once.
pub fn move_old_settings() -> io::Result<()> {
    if env::var_os("WDS_CONFIG_DIR").is_some() {
        return Ok(());
    }
    let (Some(home), Some(old)) = (dirs::home_dir(), old_config_dir()) else {
        return Ok(());
    };
    let dir = home.join(".waterdatastudio");
    if dir.exists() || !old.exists() {
        return Ok(());
    }
    // Another file system: copied, then removed.
    if fs::rename(&old, &dir).is_err() {
        copy_folder(&old, &dir)?;
        fs::remove_dir_all(&old)?;
    }
    Ok(())
}

fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, group: &str) -> Registration {
        Registration {
            name: name.into(),
            group: group.into(),
            server_type: "PostgreSQL".into(),
            ..Default::default()
        }
    }

    fn scratch(test: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("wds-registry-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// One damaged file is told of; the others load.
    #[test]
    fn a_damaged_file_leaves_the_others_loading() {
        let config = scratch("damaged");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        registry.save(None, server("Good", "")).unwrap();
        registry.save(None, server("Grouped", "Team")).unwrap();
        let dir = config.join("connections");
        fs::write(dir.join("Half.conn"), "{\"name\": \"Half\", \"serv").unwrap();
        let loaded = ServerRegistry::load_from(&config).unwrap();
        let names: Vec<&str> = loaded.servers().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Good", "Grouped"]);
        assert_eq!(loaded.problems().len(), 1);
        assert!(
            loaded.problems()[0].contains("Half.conn"),
            "{:?}",
            loaded.problems()
        );
        fs::remove_dir_all(&config).unwrap();
    }

    /// What the files could not take, the registry does not take either.
    #[test]
    fn failed_file_changes_leave_the_registry_as_it_was() {
        let config = scratch("failed");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        registry.save(None, server("Moved", "")).unwrap();
        // A file of that name stands where the group's folder would be.
        fs::write(config.join("connections").join("Nowhere"), "").unwrap();
        assert!(registry.move_server("Moved", "Nowhere").is_err());
        assert_eq!(registry.find("Moved").unwrap().group, "");

        let renamed = Registration {
            name: "Renamed".into(),
            group: "Nowhere".into(),
            ..registry.find("Moved").unwrap().clone()
        };
        assert!(registry.save(Some("Moved"), renamed).is_err());
        assert!(registry.find("Renamed").is_none());
        let again = ServerRegistry::load_from(&config).unwrap();
        let names: Vec<&str> = again.servers().iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Moved"]);
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn a_remembered_blank_password_is_not_asked_for() {
        let config = scratch("blank");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        let blank = Registration {
            remember_password: true,
            ..server("Blank", "")
        };
        registry.save(None, blank).unwrap();
        registry.save(None, server("Asked", "")).unwrap();
        let loaded = ServerRegistry::load_from(&config).unwrap();
        let password = |name| ServerRegistry::password(loaded.find(name).unwrap());
        assert_eq!(password("Blank").as_deref(), Some(""));
        assert_eq!(password("Asked"), None);
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn moves_servers_json_into_files() {
        let config = scratch("migrate");
        let old = vec![server("VM PostgreSQL", ""), server("a/b", "")];
        fs::write(
            config.join("servers.json"),
            serde_json::to_string(&old).unwrap(),
        )
        .unwrap();
        let registry = ServerRegistry::load_from(&config).unwrap();
        assert_eq!(registry.servers().len(), 2);
        assert!(config.join("servers.json.bak").exists());
        assert!(config.join("connections/VM PostgreSQL.conn").exists());
        assert!(config.join("connections/a%2Fb.conn").exists());
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn groups_are_folders() {
        let config = scratch("groups");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        registry.create_group("", "MySQL and MariaDB").unwrap();
        registry.create_group("MySQL and MariaDB", "Old").unwrap();
        let mut reg = server("VM MySQL", "MySQL and MariaDB/Old");
        reg.remember_password = false;
        // The credential store is not needed without a remembered password.
        registry.servers.push(reg.clone());
        registry.write(&reg).unwrap();
        assert!(
            config
                .join("connections/MySQL and MariaDB/Old/VM MySQL.conn")
                .exists()
        );
        assert!(registry.delete_group("MySQL and MariaDB").is_err());
        registry.rename_group("MySQL and MariaDB", "MySQL").unwrap();
        assert_eq!(registry.find("VM MySQL").unwrap().group, "MySQL/Old");
        registry.move_server("VM MySQL", "").unwrap();
        assert!(config.join("connections/VM MySQL.conn").exists());
        registry.delete_group("MySQL").unwrap();

        let loaded = ServerRegistry::load_from(&config).unwrap();
        assert!(loaded.groups().is_empty());
        assert_eq!(loaded.find("VM MySQL").unwrap().group, "");
        assert!(group_name("a/b").is_err());
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn groups_move_into_others_with_what_they_hold() {
        let config = scratch("move-groups");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        registry.create_group("", "Postgre").unwrap();
        registry.create_group("Postgre", "Old").unwrap();
        registry.create_group("", "VM").unwrap();
        let reg = server("VM PostgreSQL 3", "Postgre/Old");
        registry.servers.push(reg.clone());
        registry.write(&reg).unwrap();
        assert!(registry.move_group("Postgre", "Postgre/Old").is_err());
        registry.move_group("Postgre", "VM").unwrap();
        assert_eq!(
            registry.find("VM PostgreSQL 3").unwrap().group,
            "VM/Postgre/Old"
        );
        assert!(
            config
                .join("connections/VM/Postgre/Old/VM PostgreSQL 3.conn")
                .exists()
        );
        registry.create_group("", "Old").unwrap();
        assert!(
            registry.move_group("VM/Postgre/Old", "").is_err(),
            "a group of that name"
        );
        registry.move_group("VM/Postgre", "").unwrap();
        let loaded = ServerRegistry::load_from(&config).unwrap();
        assert_eq!(loaded.groups(), ["Old", "Postgre", "Postgre/Old", "VM"]);
        assert_eq!(loaded.find("VM PostgreSQL 3").unwrap().group, "Postgre/Old");
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn ids_are_given_once_and_kept() {
        let config = scratch("ids");
        let dir = config.join("connections");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("Old.conn"),
            r#"{"name": "Old", "server_type": "MySQL"}"#,
        )
        .unwrap();
        let registry = ServerRegistry::load_from(&config).unwrap();
        let id = registry.find("Old").unwrap().id.clone();
        assert_eq!(id.as_str().len(), 36);
        let loaded = ServerRegistry::load_from(&config).unwrap();
        assert_eq!(loaded.find("Old").unwrap().id, id, "written back");

        // A copy of the file is another server.
        let text = fs::read_to_string(dir.join("Old.conn")).unwrap();
        fs::write(dir.join("Copy.conn"), text.replace("\"Old\"", "\"Copy\"")).unwrap();
        // File times are coarse: made later, as a copy would be.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
        let copy = fs::File::options().write(true).open(dir.join("Copy.conn"));
        copy.unwrap().set_modified(later).unwrap();
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        let copy = registry.find("Copy").unwrap().id.clone();
        assert!(copy != id && !copy.is_empty());
        assert_eq!(registry.find("Old").unwrap().id, id);

        // Edited without one, it keeps its own; a clone gets one.
        registry
            .save(
                Some("Old"),
                Registration {
                    name: "Renamed".into(),
                    ..server("", "")
                },
            )
            .unwrap();
        assert_eq!(registry.find("Renamed").unwrap().id, id);
        let clone = Registration {
            name: "Clone".into(),
            ..registry.find("Renamed").unwrap().clone()
        };
        registry.save(None, clone).unwrap();
        let clone = registry.find("Clone").unwrap().id.clone();
        assert!(clone != id && clone != copy);

        assert_eq!(
            registry.find_id(&id.as_str().to_uppercase()).unwrap().name,
            "Renamed"
        );
        assert_eq!(
            registry.find_id(&clone.as_str()[..8]).unwrap().name,
            "Clone"
        );
        assert!(registry.find_id(&id.as_str()[..3]).is_err());
        assert!(registry.find_id("zzzz").is_err());
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn group_paths_take_the_kept_case() {
        let config = scratch("group-paths");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        registry.create_group("", "VM").unwrap();
        assert_eq!(group_path(&registry, "/vm//New/").unwrap(), "VM/New");
        assert_eq!(group_path(&registry, "").unwrap(), "");
        assert!(group_path(&registry, "a/b:c").is_err());
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn ssh_secrets_stay_sealed() {
        let config = scratch("ssh");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        let mut reg = server("Behind SSH", "");
        reg.ssh = crate::ssh::SshTunnel {
            enabled: true,
            host: "bastion".into(),
            user: "wds".into(),
            auth: crate::ssh::PASSWORD.into(),
            secret: "tunnel-s3cret".into(),
            ..Default::default()
        };
        registry.servers.push(reg.clone());
        registry.write(&reg).unwrap();
        let text = fs::read_to_string(config.join("connections/Behind SSH.conn")).unwrap();
        assert!(
            text.contains("\"bastion\"") && !text.contains("tunnel-s3cret"),
            "{text}"
        );
        let loaded = ServerRegistry::load_from(&config).unwrap();
        assert_eq!(loaded.find("Behind SSH").unwrap().ssh, reg.ssh);
        fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn driver_properties_keep_secrets_sealed() {
        use crate::{DriverSetting, default_properties};
        let config = scratch("properties");
        let mut registry = ServerRegistry::load_from(&config).unwrap();
        let mut reg = server("VM SQL Server", "");
        reg.server_type = "MS SQL Server".into();
        reg.properties = vec![
            DriverSetting {
                name: "encrypt".into(),
                value: "true".into(),
            },
            DriverSetting {
                name: "keyStoreSecret".into(),
                value: "s3cret".into(),
            },
        ];
        registry.servers.push(reg.clone());
        registry.write(&reg).unwrap();
        let text = fs::read_to_string(config.join("connections/VM SQL Server.conn")).unwrap();
        assert!(
            text.contains("\"encrypt\"") && !text.contains("s3cret"),
            "{text}"
        );
        let loaded = ServerRegistry::load_from(&config).unwrap();
        assert_eq!(
            loaded.find("VM SQL Server").unwrap().properties,
            reg.properties
        );

        // Files from before the Driver tab get the type's properties.
        fs::write(
            config.join("connections/Old.conn"),
            r#"{"name": "Old", "server_type": "MS SQL Server"}"#,
        )
        .unwrap();
        let loaded = ServerRegistry::load_from(&config).unwrap();
        let old = loaded.find("Old").unwrap();
        assert_eq!(old.properties, default_properties("MS SQL Server"));
        assert!(!old.jdbc_url().unwrap().contains("trustServerCertificate"));
        fs::remove_dir_all(&config).unwrap();
    }
}
