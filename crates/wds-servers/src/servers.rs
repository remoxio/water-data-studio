//! Server types offered by the Register Server dialog, and how a
//! registration turns into JDBC connection options.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use wds_catalog::{Dialect, Node};
use wds_jdbc::ConnectOptions;

use crate::masking::Masking;
use crate::ssh::SshTunnel;
use crate::ssl::{self, Ssl};

/// Where a server type's database lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    /// Host, port and database name.
    Network { default_port: u16 },
    /// A database file on this machine.
    File,
    /// A JDBC URL alone, with the driver's class and jars.
    Url,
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
    /// The built-in driver it connects with, by id, where its URL's would be
    /// another.
    pub driver: Option<&'static str>,
}

impl ServerType {
    const fn with_properties(self, properties: &'static [(&'static str, &'static str)]) -> Self {
        Self { properties, ..self }
    }

    const fn with_driver(self, driver: &'static str) -> Self {
        Self {
            driver: Some(driver),
            ..self
        }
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

/// The type of any JDBC driver, by its class and jars.
pub const GENERIC: &str = "Generic JDBC";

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
        driver: None,
    }
}

/// The SQL dialect of the type's servers: their catalog, names and scripts.
/// `None` for types WDS cannot browse yet.
pub fn dialect(server_type: &str) -> Option<Dialect> {
    match by_name(server_type)?.name {
        "PostgreSQL" | "Apache Cloudberry" => Some(Dialect::Postgres),
        "MS SQL Server" => Some(Dialect::SqlServer),
        "MySQL" => Some(Dialect::MySql),
        "MySQL 4.x" => Some(Dialect::MySql4),
        "MariaDB 10.x" => Some(Dialect::MariaDb),
        "Oracle" => Some(Dialect::Oracle),
        "SQLite" => Some(Dialect::Sqlite),
        "DB2 - LUW 8.x/9.x/10.x/11.x" => Some(Dialect::Db2),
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
        driver: None,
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
    ServerType {
        name: GENERIC,
        title: "Any JDBC Driver",
        url: "",
        location: Location::Url,
        auths: auth!("Driver Authentication"),
        properties: &[],
        naming: None,
        formerly: &[],
        driver: None,
    },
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
    network(
        "MySQL 4.x",
        "MySQL 4.0/4.1",
        "jdbc:mysql://{host}:{port}/{database}",
        3306,
        auth!("MySQL Authentication"),
    )
    .with_driver("mysql-5.1")
    // Values as the server sends them: else a zero date fails the result
    // and DATETIMEs gain Java's ".0".
    .with_properties(&[("noDatetimeStringSync", "true")]),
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
        driver: None,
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
        driver: None,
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

/// The type `text` names, as typed: its name in any case, else the start or
/// a part of only one type's name.
pub fn find_type(text: &str) -> Result<&'static ServerType, String> {
    let typed = text.trim();
    let text = typed.to_lowercase();
    if text.is_empty() {
        return Err(format!(
            "The server types are:\n{}",
            type_list(SERVER_TYPES.iter())
        ));
    }
    if let Some(ty) =
        by_name(typed).or_else(|| SERVER_TYPES.iter().find(|t| t.name.to_lowercase() == text))
    {
        return Ok(ty);
    }
    let names = || SERVER_TYPES.iter().map(|t| (t, t.name.to_lowercase()));
    let starting: Vec<_> = names().filter(|(_, n)| n.starts_with(&text)).collect();
    let containing: Vec<_> = names().filter(|(_, n)| n.contains(&text)).collect();
    let found = if starting.is_empty() {
        containing
    } else {
        starting
    };
    match found[..] {
        [(ty, _)] => Ok(ty),
        [] => Err(format!(
            "\"{typed}\" is not a server type; they are:\n{}",
            type_list(SERVER_TYPES.iter())
        )),
        _ => Err(format!(
            "\"{typed}\" could be any of:\n{}",
            type_list(found.iter().map(|(ty, _)| *ty))
        )),
    }
}

fn type_list<'a>(types: impl Iterator<Item = &'a ServerType>) -> String {
    types
        .map(|ty| format!("  {}", ty.name))
        .collect::<Vec<_>>()
        .join("\n")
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

/// What the Register Server dialog's Type list offers.
pub const ENVIRONMENTS: [&str; 4] = ["Production", "Development", "Test", "Staging"];
/// `{0}` is the login name, `{1}` the server name.
pub const DEFAULT_TITLE_FORMAT: &str = "{0}@{1}";

/// The tab colour a new registration starts with: the product's own colour,
/// as near as the list has it.
pub fn suggested_tab_color(server_type: &str) -> &'static str {
    match server_type {
        "Oracle" | "MS SQL Server" => "Red",
        "MySQL" | "MySQL 4.x" | "Apache Cloudberry" => "Orange",
        "Apache Hive" => "Yellow",
        "MongoDB" => "Green",
        "SQLite" | "Apache Cassandra" => "Teal",
        "PostgreSQL" | "Informix" | "Sybase ASE 11/12/15/16" => "Blue",
        "Apache Derby" | "Apache Derby - Embedded" => "Purple",
        "MariaDB 10.x" => "Brown",
        GENERIC => "Gray",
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

/// A registered server as it stays when renamed or moved: what the app
/// and the command line know it by. Not shown; its name is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ServerId(String);

impl ServerId {
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One registered server, as edited on the Register Server dialog's General tab.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Registration {
    /// Made when it is first saved and kept for good, unlike the name.
    pub id: ServerId,
    pub name: String,
    pub server_type: String,
    /// "Production", "Development", ...
    pub environment: String,
    pub tab_color: String,
    pub tab_title_format: String,
    pub login: String,
    /// Never serialized as it is; see [`crate::registry`].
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
    /// Which databases and schemas the Servers panel lists.
    #[serde(skip_serializing_if = "TreeFilter::is_empty")]
    pub filter: TreeFilter,
    /// A Generic JDBC server's driver class, and its jars: paths, or names
    /// in the drivers folder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub driver_class: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub driver_jars: Vec<String>,
    /// The SSH server the connection goes through.
    #[serde(skip_serializing_if = "SshTunnel::is_off")]
    pub ssh: SshTunnel,
    /// The connection's TLS, beyond the driver's own way.
    #[serde(skip_serializing_if = "Ssl::is_empty")]
    pub ssl: Ssl,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The Register Server dialog's Filter tab.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TreeFilter {
    pub databases: NameFilter,
    pub schemas: NameFilter,
}

impl TreeFilter {
    pub fn is_empty(&self) -> bool {
        self.databases.is_empty() && self.schemas.is_empty()
    }

    /// Whether the Servers panel lists `node`.
    pub fn shows(&self, node: &Node) -> bool {
        match node {
            Node::Database { db } => self.databases.shows(db),
            Node::Schema { schema, .. } => self.schemas.shows(schema),
            _ => true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NameFilter {
    pub show: Show,
    /// `*` stands for any characters, `?` for any one; letters match in
    /// any case.
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Show {
    #[default]
    All,
    Only,
    AllBut,
}

impl NameFilter {
    pub fn is_empty(&self) -> bool {
        self.show == Show::All && self.names.is_empty()
    }

    pub fn shows(&self, name: &str) -> bool {
        let named = || self.names.iter().any(|pattern| matches(pattern, name));
        match self.show {
            _ if self.names.is_empty() => true,
            Show::All => true,
            Show::Only => named(),
            Show::AllBut => !named(),
        }
    }
}

/// Whether `name` is one `pattern` stands for.
fn matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.trim().to_lowercase().chars().collect();
    let name: Vec<char> = name.to_lowercase().chars().collect();
    // Where the last `*` was, and the name's position it now takes up to.
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, taken)) => {
                    p = at + 1;
                    n = taken + 1;
                    star = Some((at, taken + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

impl Registration {
    /// A new registration of the type, as the Register Server dialog starts
    /// one.
    pub fn of_type(server_type: &str) -> Self {
        Self {
            properties: default_properties(server_type),
            server_type: server_type.into(),
            tab_color: suggested_tab_color(server_type).into(),
            environment: ENVIRONMENTS[0].into(),
            tab_title_format: DEFAULT_TITLE_FORMAT.into(),
            ..Default::default()
        }
    }

    /// Changes the type, as the Register Server dialog does: the port,
    /// driver properties and tab colour that were the old type's follow the
    /// new one, and the login starts at its default.
    pub fn set_type(&mut self, ty: &ServerType) {
        let old = &self.server_type;
        if self.properties == default_properties(old) {
            self.properties = default_properties(ty.name);
        }
        if self.tab_color == suggested_tab_color(old) {
            self.tab_color = suggested_tab_color(ty.name).into();
        }
        let old_port = match by_name(old).map(|t| t.location) {
            Some(Location::Network { default_port }) => Some(default_port),
            _ => None,
        };
        if self.port == old_port || !matches!(ty.location, Location::Network { .. }) {
            self.port = None;
        }
        if ty.naming.is_none() {
            (self.role, self.naming, self.tns_folder) = Default::default();
        }
        self.auth.clear();
        self.server_type = ty.name.into();
    }

    /// The port it connects to: its own, else the type's.
    pub fn port_or_default(&self) -> Option<u16> {
        match by_name(&self.server_type).map(|t| t.location) {
            Some(Location::Network { default_port }) => Some(self.port.unwrap_or(default_port)),
            _ => self.port,
        }
    }

    /// The registration connecting to `database`. A file's server keeps its
    /// file: its databases are names within the one connection.
    pub fn in_database(self, database: &str) -> Self {
        match by_name(&self.server_type).map(|ty| ty.location) {
            Some(Location::File | Location::Url) => self,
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
            _ if ssl::tcps(&self.server_type, &self.ssl) => {
                "jdbc:oracle:thin:@tcps://{host}:{port}/{database}"
            }
            _ => ty.url,
        };
        let port = match (self.port, ty.location) {
            (_, Location::Url) => return None,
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
        properties.extend(ssl::properties(&self.server_type, &self.ssl));
        properties
    }

    /// How to connect, through the SSH tunnel when there is one, a port of
    /// this computer standing in for the server's; an error says why not.
    pub fn open_options(&self, drivers_dir: PathBuf) -> Result<ConnectOptions, String> {
        if ssl::tcps(&self.server_type, &self.ssl) && self.naming == SID {
            return Err(
                "Oracle's TCPS needs the database named by its service, not its SID.".into(),
            );
        }
        let tunneled;
        let reg = match self.ssh.enabled {
            true => {
                tunneled = self.through_tunnel()?;
                &tunneled
            }
            false => self,
        };
        reg.connect_options(drivers_dir)
            .ok_or_else(|| format!("{} has no driver to connect with.", self.server_type))
    }

    /// The registration as reached through its SSH tunnel: the tunnel's
    /// port on this computer stands in for the server's host and port.
    pub fn through_tunnel(&self) -> Result<Registration, String> {
        let ty = by_name(&self.server_type)
            .ok_or_else(|| format!("{} has no SSH tunnel.", self.server_type))?;
        let Location::Network { default_port } = ty.location else {
            return Err("A database file is not reached through SSH.".into());
        };
        if !self.url.trim().is_empty() || self.naming == TNS {
            return Err(
                "The SSH tunnel leads to the host and port of the General tab: \
                        it takes no URL or TNS name."
                    .into(),
            );
        }
        let host = match self.host.trim() {
            "" => "localhost",
            host => host,
        };
        let port = self.port.unwrap_or(default_port);
        let local = crate::ssh::forward(&self.ssh, host, port)?;
        Ok(Registration {
            host: "127.0.0.1".into(),
            port: Some(local),
            ..self.clone()
        })
    }

    pub fn connect_options(&self, drivers_dir: PathBuf) -> Option<ConnectOptions> {
        let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let mut jars: Vec<PathBuf> = self
            .driver_jars
            .iter()
            .map(|jar| jar.trim())
            .filter(|jar| !jar.is_empty())
            .map(PathBuf::from)
            .collect();
        let mut driver_class = non_empty(self.driver_class.trim());
        let spec = by_name(&self.server_type)
            .and_then(|ty| ty.driver)
            .and_then(wds_jdbc::drivers::by_id);
        if let Some(spec) = spec.filter(|_| driver_class.is_none() && jars.is_empty()) {
            driver_class = Some(spec.class.to_owned());
            jars = spec.jars.iter().map(PathBuf::from).collect();
        }
        Some(ConnectOptions {
            url: self.jdbc_url()?,
            user: non_empty(self.login.trim()),
            password: non_empty(&self.password),
            properties: self.login_properties(),
            driver_class,
            jars,
            drivers_dir,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_names_by_pattern() {
        assert!(matches("hydro*", "HYDRO_ARCHIVE"));
        assert!(matches("wds_?", "wds_1"));
        assert!(!matches("wds_?", "wds_12"));
        assert!(matches("*_test", "a_b_test"));
        assert!(!matches("*_test", "a_test_b"));
        let only = NameFilter {
            show: Show::Only,
            names: vec!["water*".into(), "hydro".into()],
        };
        assert!(only.shows("waterdata2") && only.shows("Hydro") && !only.shows("postgres"));
        let all_but = NameFilter {
            show: Show::AllBut,
            names: vec!["sys*".into()],
        };
        assert!(!all_but.shows("SYSTEM") && all_but.shows("hydro"));
        // Nothing listed shows everything, whichever way.
        let empty = NameFilter {
            show: Show::Only,
            names: vec![],
        };
        assert!(empty.shows("anything"));
    }

    #[test]
    fn types_are_sorted_and_have_drivers() {
        // Case-sensitive, as in Aqua Data Studio ("MS SQL Server" before "MariaDB").
        let names: Vec<_> = SERVER_TYPES.iter().map(|t| t.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        // The generic type brings its own driver.
        for ty in SERVER_TYPES
            .iter()
            .filter(|ty| ty.location != Location::Url)
        {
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
    fn types_are_found_as_typed() {
        assert_eq!(find_type("postgresql").unwrap().name, "PostgreSQL");
        assert_eq!(find_type("ms sql").unwrap().name, "MS SQL Server");
        assert_eq!(
            find_type("db2").unwrap().name,
            "DB2 - LUW 8.x/9.x/10.x/11.x"
        );
        assert_eq!(find_type("apache derby").unwrap().name, "Apache Derby");
        assert_eq!(
            find_type("Embedded").unwrap().name,
            "Apache Derby - Embedded"
        );
        let err = find_type("derby").unwrap_err();
        assert!(
            err.contains("Apache Derby - Embedded") && !err.contains("SQLite"),
            "{err}"
        );
        assert!(find_type("").is_err());
        assert!(find_type("nosuch").unwrap_err().contains("SQLite"));
    }

    #[test]
    fn a_new_type_takes_what_was_the_old_ones() {
        let mut reg = Registration::of_type("PostgreSQL");
        reg.port = Some(5432);
        reg.set_type(find_type("mysql").unwrap());
        assert_eq!(reg.port, None);
        assert_eq!(reg.port_or_default(), Some(3306));
        assert_eq!(reg.tab_color, suggested_tab_color("MySQL"));
        assert_eq!(reg.properties, default_properties("MySQL"));
        reg.port = Some(3307);
        reg.set_type(find_type("mariadb").unwrap());
        assert_eq!(reg.port, Some(3307));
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
