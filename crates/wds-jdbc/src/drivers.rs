//! Built-in catalog of JDBC drivers, matched by JDBC URL prefix.

use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy)]
pub struct DriverSpec {
    pub id: &'static str,
    /// JDBC URLs starting with this prefix are handled by the driver.
    pub url_prefix: &'static str,
    pub class: &'static str,
    /// Jar files, relative to the drivers directory.
    pub jars: &'static [&'static str],
    pub example_url: &'static str,
}

pub const BUILTIN: &[DriverSpec] = &[
    DriverSpec {
        id: "postgresql",
        url_prefix: "jdbc:postgresql:",
        class: "org.postgresql.Driver",
        jars: &["postgresql.jar"],
        example_url: "jdbc:postgresql://localhost:5432/postgres",
    },
    DriverSpec {
        id: "mssql",
        url_prefix: "jdbc:sqlserver:",
        class: "com.microsoft.sqlserver.jdbc.SQLServerDriver",
        jars: &["mssql-jdbc.jar"],
        example_url: "jdbc:sqlserver://localhost:1433;databaseName=master;encrypt=true;trustServerCertificate=true",
    },
    DriverSpec {
        id: "mysql",
        url_prefix: "jdbc:mysql:",
        class: "com.mysql.cj.jdbc.Driver",
        jars: &["mysql-connector-j.jar"],
        example_url: "jdbc:mysql://localhost:3306/mysql",
    },
    // MySQL 4.x's, picked by its server type: the URL is the one above's.
    DriverSpec {
        id: "mysql-5.1",
        url_prefix: "jdbc:mysql:",
        class: "com.mysql.jdbc.Driver",
        jars: &["mysql-connector-java-5.1.jar"],
        example_url: "jdbc:mysql://localhost:3306/mysql",
    },
    DriverSpec {
        id: "mariadb",
        url_prefix: "jdbc:mariadb:",
        class: "org.mariadb.jdbc.Driver",
        jars: &["mariadb-java-client.jar"],
        example_url: "jdbc:mariadb://localhost:3306/mysql",
    },
    DriverSpec {
        id: "oracle",
        url_prefix: "jdbc:oracle:",
        class: "oracle.jdbc.OracleDriver",
        // xdb and xmlparserv2 read XMLType, object and collection columns.
        jars: &["ojdbc17.jar", "orai18n.jar", "xdb.jar", "xmlparserv2.jar"],
        example_url: "jdbc:oracle:thin:@//localhost:1521/FREEPDB1",
    },
    DriverSpec {
        id: "sqlite",
        url_prefix: "jdbc:sqlite:",
        class: "org.sqlite.JDBC",
        jars: &["sqlite-jdbc.jar"],
        example_url: "jdbc:sqlite:/path/to/file.db",
    },
    DriverSpec {
        id: "db2",
        url_prefix: "jdbc:db2:",
        class: "com.ibm.db2.jcc.DB2Driver",
        jars: &["db2-jcc.jar"],
        example_url: "jdbc:db2://localhost:50000/SAMPLE",
    },
    DriverSpec {
        id: "informix",
        url_prefix: "jdbc:informix-sqli:",
        class: "com.informix.jdbc.IfxDriver",
        jars: &["informix-jdbc.jar"],
        example_url: "jdbc:informix-sqli://localhost:9088/sysmaster:INFORMIXSERVER=informix",
    },
    DriverSpec {
        id: "sybase",
        url_prefix: "jdbc:sybase:Tds:",
        // SAP jConnect, copied from an SAP ASE or SDK install.
        class: "com.sybase.jdbc4.jdbc.SybDriver",
        jars: &["jconn4.jar"],
        example_url: "jdbc:sybase:Tds:localhost:5000/master",
    },
    DriverSpec {
        id: "jtds",
        url_prefix: "jdbc:jtds:",
        class: "net.sourceforge.jtds.jdbc.Driver",
        jars: &["jtds.jar"],
        example_url: "jdbc:jtds:sybase://localhost:5000/master",
    },
    // Must precede the embedded Derby entry, whose prefix is shorter.
    DriverSpec {
        id: "derby-client",
        url_prefix: "jdbc:derby://",
        class: "org.apache.derby.jdbc.ClientDriver",
        jars: &["derbyclient.jar", "derbyshared.jar", "derbytools.jar"],
        example_url: "jdbc:derby://localhost:1527/wds;create=true",
    },
    DriverSpec {
        id: "derby",
        url_prefix: "jdbc:derby:",
        class: "org.apache.derby.jdbc.EmbeddedDriver",
        jars: &["derby.jar", "derbyshared.jar", "derbytools.jar"],
        example_url: "jdbc:derby:/path/to/db;create=true",
    },
    DriverSpec {
        id: "hive",
        url_prefix: "jdbc:hive2:",
        class: "org.apache.hive.jdbc.HiveDriver",
        jars: &["hive-jdbc-standalone.jar"],
        example_url: "jdbc:hive2://localhost:10000/default",
    },
    // Apache Cassandra publishes no JDBC driver; ING's wrapper runs on the
    // official Apache Cassandra Java driver.
    DriverSpec {
        id: "cassandra",
        url_prefix: "jdbc:cassandra:",
        class: "com.ing.data.cassandra.jdbc.CassandraDriver",
        jars: &["cassandra-jdbc.jar"],
        example_url: "jdbc:cassandra://localhost:9042/system?localdatacenter=datacenter1",
    },
    // MongoDB's official driver (SQL via the Atlas SQL interface). It refuses
    // Community servers: only Atlas and Enterprise Advanced are supported.
    DriverSpec {
        id: "mongodb",
        url_prefix: "jdbc:mongodb",
        class: "com.mongodb.jdbc.MongoDriver",
        jars: &["mongodb-jdbc.jar"],
        example_url: "jdbc:mongodb://localhost:27017/test?authSource=admin",
    },
];

pub fn for_url(url: &str) -> Option<&'static DriverSpec> {
    BUILTIN.iter().find(|d| url.starts_with(d.url_prefix))
}

pub fn by_id(id: &str) -> Option<&'static DriverSpec> {
    BUILTIN.iter().find(|d| d.id == id)
}

/// The drivers directory, where drivers download on first use:
/// `WDS_DRIVERS_DIR` if set, otherwise `drivers` in the settings folder
/// (`WDS_CONFIG_DIR`, else `~/.waterdatastudio`, as wds-servers has it).
pub fn default_drivers_dir() -> PathBuf {
    if let Some(dir) = env::var_os("WDS_DRIVERS_DIR") {
        return dir.into();
    }
    env::var_os("WDS_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".waterdatastudio")
        })
        .join("drivers")
}
