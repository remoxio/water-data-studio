//! Server types offered by the Register Server dialog, and how a
//! registration turns into JDBC connection options.

use crate::data_masking::Masking;
use std::path::PathBuf;

use gpui_kit::{Hsla, rgb};
use serde::{Deserialize, Serialize};
use wds_catalog::Dialect;
use wds_jdbc::ConnectOptions;

/// Where a server type's database lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    /// Host, port and database name.
    Network { default_port: u16 },
    /// A database file on this machine.
    File,
}

#[derive(Debug, Clone, Copy)]
pub struct ServerType {
    /// Name shown in the Register Server list.
    pub name: &'static str,
    /// Longer title for the dialog's window title.
    pub title: &'static str,
    /// JDBC URL with `{host}`, `{port}`, `{database}` placeholders.
    pub url: &'static str,
    pub location: Location,
    /// The ways to log in, the default first.
    pub auths: &'static [Auth],
    /// Driver properties a new registration starts with.
    pub properties: &'static [(&'static str, &'static str)],
    /// Oracle's ways of naming the database and connecting as an
    /// administrator.
    pub naming: Option<Naming>,
    /// Names the type had before, which registrations may still have.
    pub formerly: &'static [&'static str],
}

impl ServerType {
    const fn with_properties(self, properties: &'static [(&'static str, &'static str)]) -> Self {
        Self { properties, ..self }
    }

    /// The way to log in called `label`, else the default.
    pub fn auth(&self, label: &str) -> &'static Auth {
        self.auths
            .iter()
            .find(|auth| auth.label == label)
            .unwrap_or(&self.auths[0])
    }
}

/// A way to log in, and what it tells the driver.
#[derive(Debug, Clone, Copy)]
pub struct Auth {
    pub label: &'static str,
    pub properties: &'static [(&'static str, &'static str)],
    /// The login belongs to a Windows domain, which is asked for.
    pub domain: bool,
    /// It takes a login and password; a database file needs none.
    pub login: bool,
}

macro_rules! auth {
    ($label:literal) => {
        &[Auth {
            label: $label,
            properties: &[],
            domain: false,
            login: true,
        }]
    };
}

/// A database file's: no login.
const NO_LOGIN: &[Auth] = &[Auth {
    label: "No Authentication",
    properties: &[],
    domain: false,
    login: false,
}];

/// Naming a database by SID, a TNS alias or descriptor beside its service,
/// and connecting as an administrator: Oracle's.
#[derive(Debug, Clone, Copy)]
pub struct Naming {
    /// The URL with a SID for `{database}`.
    pub sid_url: &'static str,
    /// The URL with a TNS alias or connect descriptor for `{database}`.
    pub tns_url: &'static str,
    /// The property naming the folder of tnsnames.ora and wallets.
    pub tns_folder: &'static str,
    /// What one connects as but a normal session, and the property for it.
    pub roles: &'static [&'static str],
    pub role_property: &'static str,
}

/// How a registration's Oracle database is named.
pub const SERVICE: &str = "Service Name";
pub const SID: &str = "SID";
pub const TNS: &str = "TNS";
pub const NORMAL: &str = "Normal";

const fn network(
    name: &'static str,
    title: &'static str,
    url: &'static str,
    default_port: u16,
    auths: &'static [Auth],
) -> ServerType {
    ServerType {
        name,
        title,
        url,
        location: Location::Network { default_port },
        auths,
        properties: &[],
        naming: None,
        formerly: &[],
    }
}

/// The SQL dialect of the type's servers: their catalog, names and scripts.
/// `None` for types WDS cannot browse yet.
pub fn dialect(server_type: &str) -> Option<Dialect> {
    match by_name(server_type)?.name {
        "PostgreSQL" | "Apache Cloudberry" => Some(Dialect::Postgres),
        "MS SQL Server" => Some(Dialect::SqlServer),
        "MySQL" => Some(Dialect::MySql),
        "MariaDB 10.x" => Some(Dialect::MariaDb),
        "Oracle" => Some(Dialect::Oracle),
        "SQLite" => Some(Dialect::Sqlite),
        _ => None,
    }
}

pub fn is_postgres(server_type: &str) -> bool {
    dialect(server_type) == Some(Dialect::Postgres)
}

/// Sorted by name (case-sensitive), like the list in Aqua Data Studio.
pub const SERVER_TYPES: &[ServerType] = &[
    network(
        "Apache Cassandra",
        "Apache Cassandra",
        "jdbc:cassandra://{host}:{port}/{database}?localdatacenter=datacenter1",
        9042,
        auth!("Cassandra Authentication"),
    ),
    network(
        "Apache Cloudberry",
        "Apache Cloudberry",
        "jdbc:postgresql://{host}:{port}/{database}",
        5432,
        auth!("Cloudberry Authentication"),
    ),
    network(
        "Apache Derby",
        "Apache Derby (Network Server)",
        "jdbc:derby://{host}:{port}/{database};create=true",
        1527,
        auth!("Derby Authentication"),
    ),
    ServerType {
        name: "Apache Derby - Embedded",
        title: "Apache Derby (Embedded)",
        url: "jdbc:derby:{database};create=true",
        location: Location::File,
        auths: NO_LOGIN,
        properties: &[],
        naming: None,
        formerly: &[],
    },
    network(
        "Apache Hive",
        "Apache Hive",
        "jdbc:hive2://{host}:{port}/{database}",
        10000,
        auth!("Hive Authentication"),
    ),
    network(
        "DB2 - LUW 8.x/9.x/10.x/11.x",
        "DB2 - LUW 8.x/9.x/10.x/11.x",
        "jdbc:db2://{host}:{port}/{database}",
        50000,
        auth!("DB2 Authentication"),
    ),
    network(
        "Informix",
        "Informix",
        "jdbc:informix-sqli://{host}:{port}/{database}:INFORMIXSERVER=informix",
        9088,
        auth!("Informix Authentication"),
    ),
    network(
        "MS SQL Server",
        "MS SQL Server/Azure SQL",
        "jdbc:sqlserver://{host}:{port};databaseName={database}",
        1433,
        &[
            Auth {
                label: "SQL Server Authentication",
                properties: &[],
                domain: false,
                login: true,
            },
            Auth {
                label: "Windows Authentication (NTLM)",
                properties: &[
                    ("integratedSecurity", "true"),
                    ("authenticationScheme", "NTLM"),
                ],
                domain: true,
                login: true,
            },
        ],
    )
    // A server has a certificate of its own making until one is installed;
    // the Driver tab has it checked.
    .with_properties(&[("encrypt", "true"), ("trustServerCertificate", "true")]),
    network(
        "MariaDB 10.x",
        "MariaDB",
        "jdbc:mariadb://{host}:{port}/{database}?allowMultiQueries=true",
        3306,
        auth!("MariaDB Authentication"),
    ),
    network(
        "MongoDB",
        "MongoDB (Atlas SQL / Enterprise)",
        "jdbc:mongodb://{host}:{port}/{database}?authSource=admin",
        27017,
        auth!("MongoDB Authentication"),
    ),
    network(
        "MySQL",
        "MySQL/Aurora MySQL/Google MySQL/AWS RDS MySQL",
        "jdbc:mysql://{host}:{port}/{database}?allowMultiQueries=true",
        3306,
        auth!("MySQL Authentication"),
    ),
    ServerType {
        naming: Some(Naming {
            sid_url: "jdbc:oracle:thin:@{host}:{port}:{database}",
            tns_url: "jdbc:oracle:thin:@{database}",
            tns_folder: "oracle.net.tns_admin",
            roles: &[
                "SYSDBA",
                "SYSOPER",
                "SYSASM",
                "SYSBACKUP",
                "SYSDG",
                "SYSKM",
                "SYSRAC",
            ],
            role_property: "internal_logon",
        }),
        formerly: &["Oracle 9i/10g/11g/12c/18c/19c/21c"],
        ..network(
            "Oracle",
            "Oracle Database",
            "jdbc:oracle:thin:@//{host}:{port}/{database}",
            1521,
            auth!("Oracle Authentication"),
        )
    },
    network(
        "PostgreSQL",
        "PostgreSQL/Aurora PostgreSQL/Google PostgreSQL/AWS RDS PostgreSQL",
        "jdbc:postgresql://{host}:{port}/{database}",
        5432,
        auth!("PostgreSQL Authentication"),
    ),
    ServerType {
        name: "SQLite",
        title: "SQLite",
        url: "jdbc:sqlite:{database}",
        location: Location::File,
        auths: NO_LOGIN,
        properties: &[],
        naming: None,
        formerly: &[],
    },
    network(
        "Sybase ASE 11/12/15/16",
        "Sybase ASE 11/12/15/16",
        "jdbc:sybase:Tds:{host}:{port}/{database}",
        5000,
        auth!("Sybase Authentication"),
    ),
];

pub fn by_name(name: &str) -> Option<&'static ServerType> {
    SERVER_TYPES
        .iter()
        .find(|t| t.name == name || t.formerly.contains(&name))
}

/// The aliases a tnsnames.ora defines: the names before "=" on lines that
/// start outside parentheses. IFILE includes another file.
pub fn tns_aliases(text: &str) -> Vec<String> {
    let mut aliases = Vec::new();
    let mut depth = 0usize;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default();
        let trimmed = line.trim_start();
        if depth == 0
            && !trimmed.starts_with(['(', ')'])
            && let Some((names, _)) = trimmed.split_once('=')
        {
            aliases.extend(
                names
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("IFILE"))
                    .map(str::to_owned),
            );
        }
        for c in line.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    aliases
}

/// The colours a server's tabs can be marked with.
pub const TAB_COLORS: [(&str, Option<u32>); 10] = [
    ("None", None),
    ("Red", Some(0xdc2626)),
    ("Orange", Some(0xff8c00)),
    ("Yellow", Some(0xfacc15)),
    ("Green", Some(0x43a047)),
    ("Teal", Some(0x00acc1)),
    ("Blue", Some(0x2563eb)),
    ("Purple", Some(0x9333ea)),
    ("Brown", Some(0x8d6e63)),
    ("Gray", Some(0x8b8d98)),
];

pub fn tab_color(name: &str) -> Option<Hsla> {
    TAB_COLORS
        .iter()
        .find(|(color, _)| color.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| *value)
        .map(|value| rgb(value).into())
}

/// The listed colour nearest to `#rrggbb`, which is how ADS keeps one.
pub fn nearest_tab_color(hex: &str) -> Option<&'static str> {
    const HUES: [(&str, f32); 7] = [
        ("Red", 355.),
        ("Orange", 30.),
        ("Yellow", 50.),
        ("Green", 120.),
        ("Teal", 180.),
        ("Blue", 220.),
        ("Purple", 280.),
    ];
    let value = u32::from_str_radix(hex.trim().strip_prefix('#')?, 16).ok()?;
    let color: Hsla = rgb(value).into();
    let (hue, s, l) = (color.h * 360., color.s, color.l);
    if s < 0.2 || !(0.12..=0.92).contains(&l) {
        return Some("Gray");
    }
    if (15.0..45.0).contains(&hue) && l < 0.4 {
        return Some("Brown");
    }
    let apart = |to: f32| {
        let d = (hue - to).abs() % 360.;
        d.min(360. - d)
    };
    HUES.iter()
        .min_by(|a, b| apart(a.1).total_cmp(&apart(b.1)))
        .map(|(name, _)| *name)
}

/// The tab colour a new registration starts with: the product's own colour,
/// as near as the list has it.
pub fn suggested_tab_color(server_type: &str) -> &'static str {
    match server_type {
        "Oracle" | "MS SQL Server" => "Red",
        "MySQL" | "Apache Cloudberry" => "Orange",
        "Apache Hive" => "Yellow",
        "MongoDB" => "Green",
        "SQLite" | "Apache Cassandra" => "Teal",
        "PostgreSQL" | "Informix" | "Sybase ASE 11/12/15/16" => "Blue",
        "Apache Derby" | "Apache Derby - Embedded" => "Purple",
        "MariaDB 10.x" => "Brown",
        _ if server_type.starts_with("DB2") => "Blue",
        _ => "None",
    }
}

/// The driver properties a new registration of the type starts with.
pub fn default_properties(server_type: &str) -> Vec<DriverSetting> {
    by_name(server_type)
        .map(|ty| ty.properties)
        .unwrap_or_default()
        .iter()
        .map(|(name, value)| DriverSetting {
            name: (*name).to_owned(),
            value: (*value).to_owned(),
        })
        .collect()
}

/// A driver property of a registration, as the driver takes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverSetting {
    pub name: String,
    pub value: String,
}

impl DriverSetting {
    /// Kept sealed in the file, like the password.
    pub fn is_secret(&self) -> bool {
        let name = self.name.to_lowercase();
        ["password", "secret", "token"]
            .iter()
            .any(|word| name.contains(word))
    }
}

/// One registered server, as edited on the Register Server dialog's General tab.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Registration {
    pub name: String,
    pub server_type: String,
    /// "Production", "Development", ...
    pub environment: String,
    pub tab_color: String,
    pub tab_title_format: String,
    pub login: String,
    /// Never serialized; see [`crate::registry`].
    #[serde(skip)]
    pub password: String,
    pub remember_password: bool,
    /// The way to log in, by its label; empty for the type's default.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth: String,
    /// The Windows domain of a login that needs one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub domain: String,
    /// What an Oracle session connects as; empty for a normal one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// How an Oracle database is named: [`SERVICE`] (empty), [`SID`] or
    /// [`TNS`], when `database` is a TNS alias or connect descriptor.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub naming: String,
    /// The folder of tnsnames.ora and wallets.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tns_folder: String,
    pub host: String,
    pub port: Option<u16>,
    pub database: String,
    pub scripts_folder: String,
    /// Set on the Driver tab, in order; secret values are sealed in the file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub properties: Vec<DriverSetting>,
    /// The JDBC URL to connect with instead of the one made from the host,
    /// port and database.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The server group's path, "/"-separated; its folder, so not in the
    /// file.
    #[serde(skip)]
    pub group: String,
    /// The Aqua Data Studio connection it was imported from, by its path
    /// there, and when that file had last changed (seconds).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub imported_from: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub imported_modified: u64,
    /// What Tools › Data Masking hides in query results.
    #[serde(skip_serializing_if = "Masking::is_empty")]
    pub masking: Masking,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Registration {
    /// The registration connecting to `database`. A file's server keeps its
    /// file: its databases are names within the one connection.
    pub fn in_database(self, database: &str) -> Self {
        match by_name(&self.server_type).map(|ty| ty.location) {
            Some(Location::File) => self,
            _ => Self {
                database: database.to_owned(),
                ..self
            },
        }
    }

    /// The title of a query window on this server, by its Tab Title Format:
    /// `{0}` is the login name, `{1}` the server name.
    pub fn tab_title(&self, login: &str) -> String {
        self.tab_title_format
            .replace("{0}", login)
            .replace("{1}", &self.name)
    }

    /// The URL set on the Driver tab, else the one of host, port and
    /// database.
    pub fn jdbc_url(&self) -> Option<String> {
        match self.url.trim() {
            "" => self.made_url(),
            url => Some(url.to_owned()),
        }
    }

    /// The URL of the type's form with the host, port and database.
    pub fn made_url(&self) -> Option<String> {
        let ty = by_name(&self.server_type)?;
        let url = match (ty.naming, self.naming.as_str()) {
            (Some(naming), TNS) => {
                return Some(naming.tns_url.replace("{database}", self.database.trim()));
            }
            (Some(naming), SID) => naming.sid_url,
            _ => ty.url,
        };
        let port = match (self.port, ty.location) {
            (Some(port), _) => port.to_string(),
            (None, Location::Network { default_port }) => default_port.to_string(),
            (None, Location::File) => String::new(),
        };
        Some(
            url.replace("{host}", self.host.trim())
                .replace("{port}", &port)
                .replace("{database}", self.database.trim()),
        )
    }

    /// What the way to log in, the role and the TNS folder tell the driver,
    /// then the Driver tab's properties, which can override them.
    fn login_properties(&self) -> Vec<(String, String)> {
        let mut properties = Vec::new();
        let set = |properties: &mut Vec<(String, String)>, name: &str, value: &str| {
            properties.push((name.to_owned(), value.to_owned()))
        };
        if let Some(ty) = by_name(&self.server_type) {
            let auth = ty.auth(&self.auth);
            for (name, value) in auth.properties {
                set(&mut properties, name, value);
            }
            if auth.domain && !self.domain.trim().is_empty() {
                set(&mut properties, "domain", self.domain.trim());
            }
            if let Some(naming) = ty.naming {
                if !self.role.is_empty() && self.role != NORMAL {
                    set(
                        &mut properties,
                        naming.role_property,
                        &self.role.to_lowercase(),
                    );
                }
                if self.naming == TNS && !self.tns_folder.trim().is_empty() {
                    set(&mut properties, naming.tns_folder, self.tns_folder.trim());
                }
            }
        }
        properties.extend(
            self.properties
                .iter()
                .filter(|p| !p.name.trim().is_empty())
                .map(|p| (p.name.trim().to_owned(), p.value.clone())),
        );
        properties
    }

    pub fn connect_options(&self, drivers_dir: PathBuf) -> Option<ConnectOptions> {
        let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        Some(ConnectOptions {
            url: self.jdbc_url()?,
            user: non_empty(self.login.trim()),
            password: non_empty(&self.password),
            properties: self.login_properties(),
            drivers_dir,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_suggests_a_listed_colour() {
        for ty in SERVER_TYPES {
            let color = suggested_tab_color(ty.name);
            assert!(tab_color(color).is_some(), "{}: {color}", ty.name);
        }
        assert!(tab_color("None").is_none());
    }

    #[test]
    fn ads_colours_take_the_nearest() {
        for (hex, name) in [
            ("#ff0000", "Red"),
            ("#ff6600", "Orange"),
            ("#ffcc00", "Yellow"),
            ("#008000", "Green"),
            ("#008080", "Teal"),
            ("#0000ff", "Blue"),
            ("#800080", "Purple"),
            ("#993300", "Brown"),
            ("#808080", "Gray"),
            ("#ffffff", "Gray"),
        ] {
            assert_eq!(nearest_tab_color(hex), Some(name), "{hex}");
        }
        assert_eq!(nearest_tab_color("red"), None);
    }

    #[test]
    fn types_are_sorted_and_have_drivers() {
        // Case-sensitive, as in Aqua Data Studio ("MS SQL Server" before "MariaDB").
        let names: Vec<_> = SERVER_TYPES.iter().map(|t| t.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        for ty in SERVER_TYPES {
            let url = ty
                .url
                .replace("{host}", "h")
                .replace("{port}", "1")
                .replace("{database}", "d");
            assert!(
                wds_jdbc::drivers::for_url(&url).is_some(),
                "no driver for {}",
                ty.name
            );
        }
    }

    #[test]
    fn reads_tns_aliases() {
        let text = "# test\nFREEPDB1 =\n  (DESCRIPTION =\n    (ADDRESS = (PROTOCOL = TCP)(HOST = h)(PORT = 1521))\n    \
                    (CONNECT_DATA = (SERVICE_NAME = FREEPDB1)))\n\nIFILE = /etc/more.ora\n\
                    A, B = (DESCRIPTION = (ADDRESS = (PROTOCOL = TCP)(HOST = h)(PORT = 1)))\n";
        assert_eq!(tns_aliases(text), ["FREEPDB1", "A", "B"]);
    }

    #[test]
    fn oracle_names_its_database_three_ways() {
        let reg = |naming: &str, database: &str| Registration {
            server_type: "Oracle 9i/10g/11g/12c/18c/19c/21c".into(),
            host: "h".into(),
            database: database.into(),
            naming: naming.into(),
            role: "SYSDBA".into(),
            tns_folder: "/w".into(),
            ..Default::default()
        };
        assert_eq!(
            reg("", "FREEPDB1").jdbc_url().unwrap(),
            "jdbc:oracle:thin:@//h:1521/FREEPDB1"
        );
        assert_eq!(
            reg(SID, "XE").jdbc_url().unwrap(),
            "jdbc:oracle:thin:@h:1521:XE"
        );
        assert_eq!(
            reg(TNS, "db_high").jdbc_url().unwrap(),
            "jdbc:oracle:thin:@db_high"
        );
        let properties = reg(TNS, "db_high").login_properties();
        assert!(properties.contains(&("internal_logon".into(), "sysdba".into())));
        assert!(properties.contains(&("oracle.net.tns_admin".into(), "/w".into())));
        assert!(
            !reg("", "x")
                .login_properties()
                .iter()
                .any(|(name, _)| name == "oracle.net.tns_admin")
        );
        assert_eq!(
            dialect("Oracle 9i/10g/11g/12c/18c/19c/21c"),
            Some(Dialect::Oracle)
        );
    }

    #[test]
    fn a_file_keeps_its_database() {
        let reg = |server_type: &str, database: &str| Registration {
            server_type: server_type.into(),
            database: database.into(),
            ..Default::default()
        };
        assert_eq!(
            reg("SQLite", "/data/w.db").in_database("main").database,
            "/data/w.db"
        );
        assert_eq!(
            reg("PostgreSQL", "postgres")
                .in_database("waterdata")
                .database,
            "waterdata"
        );
        assert_eq!(dialect("SQLite"), Some(Dialect::Sqlite));
    }

    #[test]
    fn postgres_url_uses_default_port() {
        let reg = Registration {
            server_type: "PostgreSQL".into(),
            host: "db.local".into(),
            database: "sales".into(),
            ..Default::default()
        };
        assert_eq!(
            reg.jdbc_url().unwrap(),
            "jdbc:postgresql://db.local:5432/sales"
        );
    }
}
