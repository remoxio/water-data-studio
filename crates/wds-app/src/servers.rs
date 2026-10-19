//! Server types offered by the Register Server dialog, and how a
//! registration turns into JDBC connection options.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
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
    }
}

/// Sorted by name (case-sensitive), like the list in Aqua Data Studio.
pub const SERVER_TYPES: &[ServerType] = &[
    network(
        "Amazon Redshift",
        "Amazon Redshift",
        "jdbc:redshift://{host}:{port}/{database}",
        5439,
        "Redshift Authentication",
    ),
    network(
        "Apache Cassandra",
        "Apache Cassandra",
        "jdbc:cassandra://{host}:{port}/{database}?localdatacenter=datacenter1",
        9042,
        "Cassandra Authentication",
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
        "DB2 - iSeries",
        "DB2 - iSeries (AS/400)",
        "jdbc:as400://{host}/{database}",
        8471,
        "iSeries Authentication",
    ),
    network(
        "Greenplum",
        "Greenplum",
        "jdbc:postgresql://{host}:{port}/{database}",
        5432,
        "Greenplum Authentication",
    ),
    network(
        "Informix",
        "Informix",
        "jdbc:informix-sqli://{host}:{port}/{database}:INFORMIXSERVER=informix",
        9088,
        "Informix Authentication",
    ),
    network(
        "InterBase",
        "InterBase",
        "jdbc:interbase://{host}/{database}",
        3050,
        "InterBase Authentication",
    ),
    network(
        "MS SQL Server",
        "MS SQL Server/Azure SQL",
        "jdbc:sqlserver://{host}:{port};databaseName={database};encrypt=true;trustServerCertificate=true",
        1433,
        "SQL Server Authentication",
    ),
    network(
        "MariaDB 10.x",
        "MariaDB",
        "jdbc:mariadb://{host}:{port}/{database}",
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
        "jdbc:mysql://{host}:{port}/{database}",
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
        "ParAccel Analytic Platform",
        "ParAccel Analytic Platform",
        "jdbc:paraccel://{host}:{port}/{database}",
        5439,
        "ParAccel Authentication",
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
    },
    network(
        "Snowflake",
        "Snowflake",
        "jdbc:snowflake://{host}/?db={database}",
        443,
        "Snowflake Authentication",
    ),
    network(
        "Sybase ASE 11/12/15/16",
        "Sybase ASE 11/12/15/16",
        "jdbc:sybase:Tds:{host}:{port}/{database}",
        5000,
        "Sybase Authentication",
    ),
    network(
        "VoltDB",
        "VoltDB",
        "jdbc:voltdb://{host}:{port}",
        21212,
        "VoltDB Authentication",
    ),
];

pub fn by_name(name: &str) -> Option<&'static ServerType> {
    SERVER_TYPES.iter().find(|t| t.name == name)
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
}

impl Registration {
    /// The title of a query window on this server, by its Tab Title Format:
    /// `{0}` is the login name, `{1}` the server name.
    pub fn tab_title(&self, login: &str) -> String {
        self.tab_title_format
            .replace("{0}", login)
            .replace("{1}", &self.name)
    }

    pub fn jdbc_url(&self) -> Option<String> {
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
        // Case-sensitive, as in Aqua Data Studio ("DB2 - LUW" before "DB2 - iSeries").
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
