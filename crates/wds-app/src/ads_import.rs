//! Aqua Data Studio's registered servers, read for import: one `.conn` file
//! (Java properties) per server under `~/.datastudio/connections`, a server
//! group being a folder there. WDS reads only these settings files, and the
//! key ADS saved the passwords with on this machine.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use std::{fs, io};

use des::Des;
use des::cipher::generic_array::GenericArray;
use des::cipher::{BlockDecrypt, KeyInit};

use crate::servers::{self, DriverSetting, Registration};
use wds_servers::registry::ServerRegistry;

/// One server registered in ADS.
#[derive(Debug, Clone, PartialEq)]
pub struct AdsConnection {
    /// The file's path in the connections folder: what an import remembers.
    pub path: String,
    pub name: String,
    pub group: String,
    /// ADS's name for the server's type.
    pub rdbms: String,
    /// The WDS server type; `None` when WDS does not take this type yet.
    pub server_type: Option<&'static str>,
    pub host: String,
    pub port: Option<u16>,
    pub database: String,
    pub login: String,
    pub environment: String,
    pub tab_color: String,
    pub tab_title_format: String,
    pub scripts_folder: String,
    /// When the file last changed, in seconds.
    pub modified: u64,
    /// The password ADS saved, when it saved one and it could be read.
    pub password: Option<String>,
    /// The driver properties set on ADS's Driver tab.
    pub properties: Vec<DriverSetting>,
    /// Oracle's: what it connects as, empty for a normal session, and how
    /// the database is named; see [`Registration::naming`].
    pub role: String,
    pub naming: String,
}

/// What importing a connection would do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Status {
    New,
    Imported,
    /// Imported, and changed in ADS since.
    Changed,
    /// A WDS server not imported from it has its name.
    NameTaken,
    Unsupported,
}

impl Status {
    pub fn importable(self) -> bool {
        matches!(self, Status::New | Status::Changed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::New => "New",
            Status::Imported => "Imported",
            Status::Changed => "Changed in ADS",
            Status::NameTaken => "Name in use",
            Status::Unsupported => "Not supported",
        }
    }
}

/// `~/.datastudio/connections`, where ADS keeps them.
pub fn default_folder() -> Option<PathBuf> {
    Some(dirs::home_dir()?.join(".datastudio").join("connections"))
}

/// Every `.conn` file in `folder` and its folders, by group and name.
pub fn read_folder(folder: &Path) -> io::Result<Vec<AdsConnection>> {
    let mut connections = Vec::new();
    read_into(folder, "", &mut connections)?;
    // The key is in ADS's folder, beside the connections.
    if let Some(key) = folder
        .parent()
        .and_then(|ads| fs::read(ads.join("pfile.properties")).ok())
    {
        for connection in &mut connections {
            connection.password = connection
                .password
                .take()
                .and_then(|saved| password(&saved, &key));
        }
    }
    connections.sort_by_key(|c| (c.group.to_lowercase(), c.name.to_lowercase()));
    Ok(connections)
}

fn read_into(folder: &Path, group: &str, out: &mut Vec<AdsConnection>) -> io::Result<()> {
    for entry in fs::read_dir(folder.join(group))? {
        let path = entry?.path();
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_dir() {
            let child = if group.is_empty() {
                file.to_string()
            } else {
                format!("{group}/{file}")
            };
            read_into(folder, &child, out)?;
        } else if let Some(name) = file.strip_suffix(".conn") {
            let modified = fs::metadata(&path)?
                .modified()?
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let properties = parse_properties(&fs::read_to_string(&path)?);
            out.push(connection(group, name, &properties, modified));
        }
    }
    Ok(())
}

fn connection(
    group: &str,
    name: &str,
    properties: &HashMap<String, String>,
    modified: u64,
) -> AdsConnection {
    let get = |key: &str| {
        properties
            .get(key)
            .map(|v| v.trim())
            .filter(|v| *v != "null")
            .unwrap_or_default()
            .to_owned()
    };
    let rdbms = get("connection.rdbms");
    // Oracle's is "SERVICE:name" or "SID:name"; the database is the name.
    let sid = get("connection.sid");
    let naming = if sid.starts_with("SID:") {
        crate::servers::SID.to_owned()
    } else {
        String::new()
    };
    let database = match get("connection.database") {
        database if database.is_empty() => match sid.split_once(':') {
            Some((_, name)) => name.to_owned(),
            None => sid,
        },
        database => database,
    };
    let environment = get("connection.servertype");
    let tab_color = get("property.tab.color");
    let server_type = server_type(&rdbms);
    // Still as saved: read with the key afterwards.
    let saved = get("connection.password");
    let password = (get("connection.savepassword") == "true" && !saved.is_empty()).then_some(saved);
    AdsConnection {
        path: if group.is_empty() {
            format!("{name}.conn")
        } else {
            format!("{group}/{name}.conn")
        },
        name: name.to_owned(),
        group: group.to_owned(),
        server_type,
        rdbms,
        host: get("connection.host"),
        port: get("connection.port").parse().ok(),
        database,
        login: get("connection.username"),
        environment: if environment.is_empty() {
            "Production".into()
        } else {
            environment
        },
        // ADS's own, else the product's.
        tab_color: servers::nearest_tab_color(&tab_color)
            .unwrap_or_else(|| servers::suggested_tab_color(server_type.unwrap_or_default()))
            .into(),
        tab_title_format: match get("property.tab.format") {
            format if format.is_empty() => "{0}@{1}".into(),
            format => format,
        },
        scripts_folder: get("connection.scriptmount"),
        modified,
        password,
        properties: driver_properties(&get("connection.driverproperties")),
        role: match get("connection.role") {
            role if role == crate::servers::NORMAL => String::new(),
            role => role,
        },
        naming,
    }
}

/// ADS's driver parameters: what was typed on its Driver tab after a "?",
/// `name=value` pairs split by ";" or "&".
fn driver_properties(text: &str) -> Vec<DriverSetting> {
    text.trim_start_matches('?')
        .split([';', '&'])
        .filter_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            Some(DriverSetting {
                name: name.trim().to_owned(),
                value: value.trim().to_owned(),
            })
        })
        .filter(|p| !p.name.is_empty())
        .collect()
}

/// The type's properties, with ADS's in place of those of the same name and
/// after them.
fn merged_properties(server_type: &str, ads: &[DriverSetting]) -> Vec<DriverSetting> {
    let mut properties: Vec<DriverSetting> = crate::servers::default_properties(server_type)
        .into_iter()
        .filter(|p| !ads.iter().any(|a| a.name.eq_ignore_ascii_case(&p.name)))
        .collect();
    properties.extend(ads.iter().cloned());
    properties
}

/// A password as ADS saves it: zero-padded to whole 8-byte blocks, each
/// encrypted with DES under the key's three parts in turn, as hex. `None`
/// when it does not read as one.
fn password(saved: &str, key: &[u8]) -> Option<String> {
    let [k1, k2, k3] = [0, 8, 16].map(|at| {
        key.get(at..at + 8)
            .and_then(|k| Des::new_from_slice(k).ok())
    });
    let (k1, k2, k3) = (k1?, k2?, k3?);
    let mut bytes = hex(saved)?;
    if bytes.is_empty() || !bytes.len().is_multiple_of(8) {
        return None;
    }
    for block in bytes.as_chunks_mut::<8>().0 {
        let block = GenericArray::from_mut_slice(block);
        k3.decrypt_block(block);
        k2.decrypt_block(block);
        k1.decrypt_block(block);
    }
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    String::from_utf8(bytes).ok()
}

fn hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// ADS's type names, as its files have them, of the types WDS takes.
fn server_type(rdbms: &str) -> Option<&'static str> {
    match rdbms {
        "POSTGRESQL" => Some("PostgreSQL"),
        "MSSQLSERVER2000" => Some("MS SQL Server"),
        "MYSQL" => Some("MySQL"),
        "MARIADB" => Some("MariaDB 10.x"),
        oracle if oracle.starts_with("ORACLE") => Some("Oracle"),
        _ => None,
    }
}

/// Java properties: `key=value`, `key: value` or `key value` lines, `#` and
/// `!` comments, backslash escapes and continued lines.
pub fn parse_properties(text: &str) -> HashMap<String, String> {
    let mut properties = HashMap::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let mut line = line.trim_start().to_owned();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        // An odd number of backslashes at the end continues the line.
        while line.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1 {
            line.pop();
            match lines.next() {
                Some(next) => line.push_str(next.trim_start()),
                None => break,
            }
        }
        let mut key = String::new();
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' => key.push(unescape(&mut chars)),
                '=' | ':' => break,
                c if c.is_whitespace() => {
                    while chars.peek().is_some_and(|c| c.is_whitespace()) {
                        chars.next();
                    }
                    if matches!(chars.peek(), Some('=' | ':')) {
                        chars.next();
                    }
                    break;
                }
                c => key.push(c),
            }
        }
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut value = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => value.push(unescape(&mut chars)),
                c => value.push(c),
            }
        }
        properties.insert(key, value);
    }
    properties
}

fn unescape(chars: &mut std::iter::Peekable<std::str::Chars>) -> char {
    match chars.next() {
        Some('t') => '\t',
        Some('n') => '\n',
        Some('r') => '\r',
        Some('f') => '\u{c}',
        Some('u') => {
            let hex: String = chars.by_ref().take(4).collect();
            u32::from_str_radix(&hex, 16)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{fffd}')
        }
        Some(c) => c,
        None => '\\',
    }
}

/// What importing `connection` would do, by what WDS has.
pub fn status(connection: &AdsConnection, registry: &ServerRegistry) -> Status {
    if connection.server_type.is_none() {
        return Status::Unsupported;
    }
    if let Some(reg) = registry
        .servers()
        .iter()
        .find(|reg| reg.imported_from == connection.path)
    {
        return if reg.imported_modified == connection.modified {
            Status::Imported
        } else {
            Status::Changed
        };
    }
    if registry.find(&connection.name).is_some() {
        Status::NameTaken
    } else {
        Status::New
    }
}

/// The registration `connection` makes: a changed one updates the WDS
/// server it was imported as, which keeps its name and group.
pub fn registration(
    connection: &AdsConnection,
    password: &str,
    remember: bool,
    registry: &ServerRegistry,
) -> (Option<String>, Registration) {
    let previous = registry
        .servers()
        .iter()
        .find(|reg| reg.imported_from == connection.path);
    let reg = Registration {
        id: previous.map(|p| p.id.clone()).unwrap_or_default(),
        name: previous.map_or_else(|| connection.name.clone(), |p| p.name.clone()),
        group: previous.map_or_else(|| connection.group.clone(), |p| p.group.clone()),
        server_type: connection.server_type.unwrap_or_default().to_owned(),
        environment: connection.environment.clone(),
        tab_color: connection.tab_color.clone(),
        tab_title_format: connection.tab_title_format.clone(),
        login: connection.login.clone(),
        password: password.to_owned(),
        // Without a password there is nothing to remember: it is asked for.
        remember_password: remember && !password.is_empty(),
        host: connection.host.clone(),
        port: connection.port,
        database: connection.database.clone(),
        scripts_folder: connection.scripts_folder.clone(),
        properties: merged_properties(
            connection.server_type.unwrap_or_default(),
            &connection.properties,
        ),
        auth: String::new(),
        domain: String::new(),
        role: connection.role.clone(),
        naming: connection.naming.clone(),
        tns_folder: String::new(),
        url: String::new(),
        imported_from: connection.path.clone(),
        imported_modified: connection.modified,
        // Set here, not there: imported again, they stay.
        masking: previous.map(|p| p.masking.clone()).unwrap_or_default(),
        filter: previous.map(|p| p.filter.clone()).unwrap_or_default(),
        ssh: previous.map(|p| p.ssh.clone()).unwrap_or_default(),
        ssl: previous.map(|p| p.ssl.clone()).unwrap_or_default(),
        driver_class: String::new(),
        driver_jars: Vec::new(),
    };
    (previous.map(|p| p.name.clone()), reg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_driver_properties() {
        let ads = driver_properties("?oracle.jdbc.timezoneAsRegion=false;defaultRowPrefetch = 50;");
        let pairs: Vec<(&str, &str)> = ads
            .iter()
            .map(|p| (p.name.as_str(), p.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("oracle.jdbc.timezoneAsRegion", "false"),
                ("defaultRowPrefetch", "50")
            ]
        );
        assert!(driver_properties("").is_empty());
        let ssl = driver_properties("ssl=true&sslmode=require");
        assert_eq!(ssl.len(), 2);
        let merged = merged_properties(
            "MS SQL Server",
            &driver_properties("trustServerCertificate=false"),
        );
        let pairs: Vec<(&str, &str)> = merged
            .iter()
            .map(|p| (p.name.as_str(), p.value.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [("encrypt", "true"), ("trustServerCertificate", "false")]
        );
    }

    #[test]
    fn reads_java_properties() {
        let text = "#\n# Sun Oct 18\nconnection.host=192.168.122.60\nconnection.database:postgres\n\
                    property.tab.format={0}@{1}\nkey\\ with\\:colon = a\\u00e9 \\\n  continued\n\
                    property.tab.color=null\n";
        let p = parse_properties(text);
        assert_eq!(p["connection.host"], "192.168.122.60");
        assert_eq!(p["connection.database"], "postgres");
        assert_eq!(p["property.tab.format"], "{0}@{1}");
        assert_eq!(p["key with:colon"], "a\u{e9} continued");
        assert_eq!(p["property.tab.color"], "null");
    }

    /// What ADS does, for the test: pad, then encrypt with each part.
    fn save(password: &str, key: &[u8; 24]) -> String {
        use des::cipher::BlockEncrypt;
        let mut bytes = password.as_bytes().to_vec();
        if !bytes.is_empty() {
            bytes.resize(bytes.len() + 8 - bytes.len() % 8, 0);
        }
        for block in bytes.as_chunks_mut::<8>().0 {
            let block = GenericArray::from_mut_slice(block);
            for part in key.chunks(8) {
                Des::new_from_slice(part).unwrap().encrypt_block(block);
            }
        }
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn reads_saved_passwords() {
        let key: [u8; 24] = std::array::from_fn(|i| (i as u8).wrapping_mul(37).wrapping_add(11));
        for plain in ["Wds_Test_2026", "exactly8", "árvíztűrő tükörfúrógép"] {
            let saved = save(plain, &key);
            assert_eq!(saved.len() % 16, 0);
            assert_eq!(password(&saved, &key).as_deref(), Some(plain));
            assert_eq!(
                password(&saved.to_uppercase(), &key).as_deref(),
                Some(plain)
            );
        }
        // Eight bytes get a whole block of padding.
        assert_eq!(save("exactly8", &key).len(), 32);
        assert_eq!(password("", &key), None);
        assert_eq!(password("abc", &key), None);
        assert_eq!(password("00", &key[..8]), None);
    }

    #[test]
    fn maps_a_connection() {
        let p = parse_properties(
            "connection.rdbms=MSSQLSERVER2000\nconnection.host=h\nconnection.port=1433\n\
             connection.database=\nconnection.sid=\nconnection.username=sa\n\
             connection.servertype=Production\nproperty.tab.color=null\n",
        );
        let c = connection("Group/Sub", "VM SQL Server", &p, 7);
        assert_eq!(c.path, "Group/Sub/VM SQL Server.conn");
        assert_eq!(c.server_type, Some("MS SQL Server"));
        assert_eq!(c.port, Some(1433));
        assert_eq!(c.tab_color, "Red");
        let teal = parse_properties("connection.rdbms=MYSQL\nproperty.tab.color=\\#008080\n");
        assert_eq!(connection("", "x", &teal, 0).tab_color, "Teal");
        assert_eq!(c.tab_title_format, "{0}@{1}");
        let other = connection(
            "",
            "x",
            &parse_properties("connection.rdbms=SOMETHING\n"),
            0,
        );
        assert_eq!(other.server_type, None);
    }
}
