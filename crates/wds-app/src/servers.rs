//! Server types offered by the Register Server dialog, and how a
//! registration turns into JDBC connection options.

use std::path::PathBuf;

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
    /// Label of the default authentication type.
    pub auth: &'static str,
    /// Driver properties a new registration starts with.
    pub properties: &'static [(&'static str, &'static str)],
}

impl ServerType {
    const fn with_properties(self, properties: &'static [(&'static str, &'static str)]) -> Self {
        Self { properties, ..self }
    }
}

const fn network(
    name: &'static str,
    title: &'static str,
    url: &'static str,
    default_port: u16,
    auth: &'static str,
) -> ServerType {
    ServerType {
        name,
        title,
        url,
        location: Location::Network { default_port },
        auth,
        properties: &[],
    }
}

/// The SQL dialect of the type's servers: their catalog, names and scripts.
/// `None` for types WDS cannot browse yet.
pub fn dialect(server_type: &str) -> Option<Dialect> {
    match server_type {
        "PostgreSQL" | "Apache Cloudberry" => Some(Dialect::Postgres),
        "MS SQL Server" => Some(Dialect::SqlServer),
        "MySQL" => Some(Dialect::MySql),
        "MariaDB 10.x" => Some(Dialect::MariaDb),
        "Oracle 9i/10g/11g/12c/18c/19c/21c" => Some(Dialect::Oracle),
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
        "Cassandra Authentication",
    ),
    network(
        "Apache Cloudberry",
        "Apache Cloudberry",
        "jdbc:postgresql://{host}:{port}/{database}",
        5432,
        "Cloudberry Authentication",
    ),
    network(
        "Apache Derby",
        "Apache Derby (Network Server)",
        "jdbc:derby://{host}:{port}/{database};create=true",
        1527,
        "Derby Authentication",
    ),
    ServerType {
        name: "Apache Derby - Embedded",
        title: "Apache Derby (Embedded)",
        url: "jdbc:derby:{database};create=true",
        location: Location::File,
        auth: "No Authentication",
        properties: &[],
    },
    network(
        "Apache Hive",
        "Apache Hive",
        "jdbc:hive2://{host}:{port}/{database}",
        10000,
        "Hive Authentication",
    ),
    network(
        "DB2 - LUW 8.x/9.x/10.x/11.x",
        "DB2 - LUW 8.x/9.x/10.x/11.x",
        "jdbc:db2://{host}:{port}/{database}",
        50000,
        "DB2 Authentication",
    ),
    network(
        "Informix",
        "Informix",
        "jdbc:informix-sqli://{host}:{port}/{database}:INFORMIXSERVER=informix",
        9088,
        "Informix Authentication",
    ),
    network(
        "MS SQL Server",
        "MS SQL Server/Azure SQL",
        "jdbc:sqlserver://{host}:{port};databaseName={database}",
        1433,
        "SQL Server Authentication",
    )
    // A server has a certificate of its own making until one is installed;
    // the Driver tab has it checked.
    .with_properties(&[("encrypt", "true"), ("trustServerCertificate", "true")]),
    network(
        "MariaDB 10.x",
        "MariaDB",
        "jdbc:mariadb://{host}:{port}/{database}?allowMultiQueries=true",
        3306,
        "MariaDB Authentication",
    ),
    network(
        "MongoDB",
        "MongoDB (Atlas SQL / Enterprise)",
        "jdbc:mongodb://{host}:{port}/{database}?authSource=admin",
        27017,
        "MongoDB Authentication",
    ),
    network(
        "MySQL",
        "MySQL/Aurora MySQL/Google MySQL/AWS RDS MySQL",
        "jdbc:mysql://{host}:{port}/{database}?allowMultiQueries=true",
        3306,
        "MySQL Authentication",
    ),
    network(
        "Oracle 9i/10g/11g/12c/18c/19c/21c",
        "Oracle 9i/10g/11g/12c/18c/19c/21c/23ai",
        "jdbc:oracle:thin:@//{host}:{port}/{database}",
        1521,
        "Oracle Authentication",
    ),
    network(
        "PostgreSQL",
        "PostgreSQL/Aurora PostgreSQL/Google PostgreSQL/AWS RDS PostgreSQL",
        "jdbc:postgresql://{host}:{port}/{database}",
        5432,
        "PostgreSQL Authentication",
    ),
    ServerType {
        name: "SQLite",
        title: "SQLite",
        url: "jdbc:sqlite:{database}",
        location: Location::File,
        auth: "No Authentication",
        properties: &[],
    },
    network(
        "Sybase ASE 11/12/15/16",
        "Sybase ASE 11/12/15/16",
        "jdbc:sybase:Tds:{host}:{port}/{database}",
        5000,
        "Sybase Authentication",
    ),
];

pub fn by_name(name: &str) -> Option<&'static ServerType> {
    SERVER_TYPES.iter().find(|t| t.name == name)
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
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Registration {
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
        let port = match (self.port, ty.location) {
            (Some(port), _) => port.to_string(),
            (None, Location::Network { default_port }) => default_port.to_string(),
            (None, Location::File) => String::new(),
        };
        Some(
            ty.url
                .replace("{host}", self.host.trim())
                .replace("{port}", &port)
                .replace("{database}", self.database.trim()),
        )
    }

    pub fn connect_options(&self, drivers_dir: PathBuf) -> Option<ConnectOptions> {
        let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        Some(ConnectOptions {
            url: self.jdbc_url()?,
            user: non_empty(self.login.trim()),
            password: non_empty(&self.password),
            properties: self
                .properties
                .iter()
                .filter(|p| !p.name.trim().is_empty())
                .map(|p| (p.name.trim().to_owned(), p.value.clone()))
                .collect(),
            drivers_dir,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
