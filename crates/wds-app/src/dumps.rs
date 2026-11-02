//! What the client tools are told: the server a registration reaches, and
//! the arguments of a backup or a restore.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use wds_catalog::admin::Client;

use crate::client_tools::{Found, Job};
use crate::servers::Registration;

/// What a tool connects to, as its JDBC URL and driver properties say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Endpoint {
    /// Each host, and its port where it has one.
    pub hosts: Vec<(String, Option<u16>)>,
    pub user: String,
    pub password: String,
    /// The URL's parameters, then the driver properties and the SSL tab's.
    pub params: Vec<(String, String)>,
}

impl Endpoint {
    /// Through the SSH tunnel when the registration has one.
    pub fn of(reg: &Registration) -> Self {
        let tunneled = reg.ssh.enabled.then(|| reg.through_tunnel().ok()).flatten();
        let reg = tunneled.as_ref().unwrap_or(reg);
        let url = reg.jdbc_url().unwrap_or_default();
        let (hosts, query) = split_url(&url);
        let mut params: Vec<(String, String)> = query
            .split(['&', ';'])
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        params.extend(
            reg.properties
                .iter()
                .filter(|p| !p.name.trim().is_empty())
                .map(|p| (p.name.trim().to_owned(), p.value.clone())),
        );
        params.extend(wds_servers::ssl::properties(&reg.server_type, &reg.ssl));
        let hosts = hosts
            .split(',')
            .filter(|host| !host.is_empty())
            .map(host_port)
            .collect();
        Self {
            hosts,
            user: reg.login.trim().to_owned(),
            password: reg.password.clone(),
            params,
        }
    }

    /// A parameter, by its name in any case; the last one set.
    fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .rev()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// --host, --port and --username or --user.
    fn login_args(&self, client: Client) -> Vec<String> {
        let mut args = Vec::new();
        let hosts: Vec<&str> = self.hosts.iter().map(|(host, _)| host.as_str()).collect();
        if !hosts.is_empty() {
            // libpq takes a list; MySQL's clients the first.
            let hosts = match client {
                Client::Postgres => hosts.join(","),
                _ => hosts[0].to_owned(),
            };
            args.push(format!("--host={hosts}"));
        }
        let ports: Vec<String> = self
            .hosts
            .iter()
            .map(|(_, port)| port.map_or_else(String::new, |p| p.to_string()))
            .collect();
        if ports.iter().any(|port| !port.is_empty()) {
            let ports = match client {
                Client::Postgres => ports.join(","),
                _ => ports[0].clone(),
            };
            args.push(format!("--port={ports}"));
        }
        if !self.user.is_empty() {
            let user = match client {
                Client::Postgres => "--username",
                _ => "--user",
            };
            args.push(format!("{user}={}", self.user));
        }
        args.extend(self.ssl_args(client));
        args
    }

    /// MySQL's and MariaDB's way to the server's encryption.
    fn ssl_args(&self, client: Client) -> Vec<String> {
        let mode = self.param("sslMode").map(str::to_ascii_lowercase);
        let use_ssl = self.param("useSSL").map(str::to_ascii_lowercase);
        match client {
            Client::Postgres => Vec::new(),
            Client::MySql => match (mode.as_deref(), use_ssl.as_deref()) {
                (Some(mode), _) => vec![format!("--ssl-mode={}", mode.to_ascii_uppercase())],
                (None, Some("false")) => vec!["--ssl-mode=DISABLED".into()],
                _ => Vec::new(),
            },
            Client::MariaDb => match (mode.as_deref(), use_ssl.as_deref()) {
                (Some("disable"), _) | (None, Some("false")) => vec!["--skip-ssl".into()],
                (Some("trust"), _) => {
                    vec!["--ssl".into(), "--skip-ssl-verify-server-cert".into()]
                }
                (Some(_), _) => vec!["--ssl".into(), "--ssl-verify-server-cert".into()],
                (None, Some("true")) => vec!["--ssl".into()],
                _ => Vec::new(),
            },
        }
    }

    /// The database, as libpq's tools take it: its name, or a connection
    /// string with what the URL sets beside it.
    fn pg_database(&self, database: &str) -> String {
        let mut words = Vec::new();
        let mut set = |name: &str, value: &str| words.push(format!("{name}={}", conninfo(value)));
        match (self.param("sslmode"), self.param("ssl")) {
            (Some(mode), _) => set("sslmode", mode),
            // PgJDBC checks the certificate unless told otherwise.
            (None, Some("true")) => set("sslmode", "verify-full"),
            _ => {}
        }
        for (jdbc, libpq) in [
            ("sslrootcert", "sslrootcert"),
            ("sslcert", "sslcert"),
            ("sslkey", "sslkey"),
            ("connectTimeout", "connect_timeout"),
            ("options", "options"),
        ] {
            if let Some(value) = self.param(jdbc) {
                set(libpq, value);
            }
        }
        match words.is_empty() {
            true => database.to_owned(),
            false => format!("dbname={} {}", conninfo(database), words.join(" ")),
        }
    }
}

/// `host:port,host:port` and the parameters of a JDBC URL.
fn split_url(url: &str) -> (&str, &str) {
    let Some(rest) = url.split_once("//").map(|(_, rest)| rest) else {
        return ("", "");
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let query = rest.split_once('?').map_or("", |(_, query)| query);
    (&rest[..end], query)
}

fn host_port(text: &str) -> (String, Option<u16>) {
    let (host, port) = match text.strip_prefix('[') {
        // [::1]:5432
        Some(rest) => match rest.split_once(']') {
            Some((host, rest)) => (host, rest.strip_prefix(':')),
            None => (rest, None),
        },
        None => match text.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        },
    };
    (host.to_owned(), port.and_then(|port| port.parse().ok()))
}

/// A value in a libpq connection string.
fn conninfo(value: &str) -> String {
    match !value.is_empty() && !value.contains([' ', '\'', '\\', '=']) {
        true => value.to_owned(),
        false => format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'")),
    }
}

/// What a backup keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Content {
    #[default]
    All,
    Schema,
    Data,
}

/// What Back Up asks.
#[derive(Debug, Clone, PartialEq)]
pub struct Dump {
    pub database: String,
    pub path: String,
    pub content: Content,
    /// pg_dump's custom format; else plain SQL.
    pub custom: bool,
    pub owners: bool,
    pub privileges: bool,
    /// Plain SQL drops each object before making it.
    pub drops: bool,
    /// Plain SQL makes the database and connects to it.
    pub create_database: bool,
    /// One snapshot of InnoDB tables, without locking them.
    pub consistent: bool,
    pub routines: bool,
    pub events: bool,
    pub triggers: bool,
}

impl Default for Dump {
    fn default() -> Self {
        Self {
            database: String::new(),
            path: String::new(),
            content: Content::All,
            custom: true,
            owners: true,
            privileges: true,
            drops: true,
            create_database: false,
            consistent: true,
            routines: true,
            events: true,
            triggers: true,
        }
    }
}

pub fn backup(client: Client, found: &Found, endpoint: &Endpoint, dump: &Dump) -> Job {
    let mut args = endpoint.login_args(client);
    match client {
        Client::Postgres => {
            let format = if dump.custom { "custom" } else { "plain" };
            args.push(format!("--format={format}"));
            match dump.content {
                Content::All => {}
                Content::Schema => args.push("--schema-only".into()),
                Content::Data => args.push("--data-only".into()),
            }
            if !dump.owners {
                args.push("--no-owner".into());
            }
            if !dump.privileges {
                args.push("--no-privileges".into());
            }
            if !dump.custom && dump.drops {
                args.extend(["--clean".into(), "--if-exists".into()]);
            }
            if !dump.custom && dump.create_database {
                args.push("--create".into());
            }
            args.push("--verbose".into());
            args.push(format!("--file={}", dump.path));
            args.push(format!("--dbname={}", endpoint.pg_database(&dump.database)));
        }
        Client::MySql | Client::MariaDb => {
            // Tablespaces need the PROCESS privilege, and are seldom wanted.
            args.push("--no-tablespaces".into());
            match dump.content {
                Content::All => {}
                Content::Schema => args.push("--no-data".into()),
                Content::Data => args.push("--no-create-info".into()),
            }
            if dump.consistent {
                args.push("--single-transaction".into());
            }
            if dump.routines {
                args.push("--routines".into());
            }
            if dump.events {
                args.push("--events".into());
            }
            if !dump.triggers {
                args.push("--skip-triggers".into());
            }
            if !dump.drops {
                args.push("--skip-add-drop-table".into());
            }
            args.push("--verbose".into());
            args.push(format!("--result-file={}", dump.path));
            if dump.create_database {
                args.push("--databases".into());
            }
            args.push(dump.database.clone());
        }
    }
    Job {
        client,
        program: found.dump.clone(),
        args,
        password: endpoint.password.clone(),
        input: None,
    }
}

/// How a PostgreSQL backup is written: pg_restore reads all but plain SQL,
/// which psql runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Custom,
    Tar,
    Directory,
    Sql,
}

impl Format {
    pub fn of(client: Client, path: &Path) -> Format {
        if client != Client::Postgres {
            return Format::Sql;
        }
        if path.is_dir() {
            return Format::Directory;
        }
        let mut head = Vec::new();
        let _ = File::open(path).and_then(|file| file.take(512).read_to_end(&mut head));
        if head.starts_with(b"PGDMP") {
            Format::Custom
        } else if head.get(257..262) == Some(b"ustar") {
            Format::Tar
        } else {
            Format::Sql
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Custom => "pg_dump's custom format, read by pg_restore",
            Format::Tar => "pg_dump's tar format, read by pg_restore",
            Format::Directory => "pg_dump's directory format, read by pg_restore",
            Format::Sql => "SQL script",
        }
    }
}

/// What Restore asks.
#[derive(Debug, Clone, PartialEq)]
pub struct Load {
    pub database: String,
    pub path: String,
    pub format: Format,
    /// Drops what the backup makes first.
    pub clean: bool,
    pub owners: bool,
    pub privileges: bool,
    pub single_transaction: bool,
    /// Stops at the first statement that fails.
    pub stop_on_error: bool,
}

pub fn restore(client: Client, found: &Found, endpoint: &Endpoint, load: &Load) -> Job {
    let mut args = endpoint.login_args(client);
    let mut input = None;
    let program = match (client, load.format, &found.restore) {
        (Client::Postgres, Format::Sql, _) | (Client::Postgres, _, None) => {
            args.extend(["--no-psqlrc".into(), "--quiet".into()]);
            if load.stop_on_error {
                args.extend(["--set".into(), "ON_ERROR_STOP=1".into()]);
            }
            if load.single_transaction {
                args.push("--single-transaction".into());
            }
            args.push(format!("--dbname={}", endpoint.pg_database(&load.database)));
            input = Some(PathBuf::from(&load.path));
            found.sql.clone()
        }
        (Client::Postgres, _, Some(pg_restore)) => {
            if load.clean {
                args.extend(["--clean".into(), "--if-exists".into()]);
            }
            if !load.owners {
                args.push("--no-owner".into());
            }
            if !load.privileges {
                args.push("--no-privileges".into());
            }
            if load.single_transaction {
                args.push("--single-transaction".into());
            } else if load.stop_on_error {
                args.push("--exit-on-error".into());
            }
            args.push("--verbose".into());
            args.push(format!("--dbname={}", endpoint.pg_database(&load.database)));
            args.push(load.path.clone());
            pg_restore.clone()
        }
        (Client::MySql | Client::MariaDb, _, _) => {
            if !load.stop_on_error {
                args.push("--force".into());
            }
            args.push(load.database.clone());
            input = Some(PathBuf::from(&load.path));
            found.sql.clone()
        }
    };
    Job {
        client,
        program,
        args,
        password: endpoint.password.clone(),
        input,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_tools::Version;
    use crate::servers::DriverSetting;

    fn found() -> Found {
        Found {
            folder: PathBuf::from("/usr/bin"),
            version: Version(vec![18, 6]),
            dump: PathBuf::from("/usr/bin/pg_dump"),
            sql: PathBuf::from("/usr/bin/psql"),
            restore: Some(PathBuf::from("/usr/bin/pg_restore")),
        }
    }

    fn reg(server_type: &str, url: &str) -> Registration {
        Registration {
            server_type: server_type.into(),
            host: "db.example".into(),
            port: Some(5433),
            database: "postgres".into(),
            login: "admin".into(),
            password: "secret".into(),
            url: url.into(),
            ..Default::default()
        }
    }

    #[test]
    fn endpoints_from_urls() {
        let made = Endpoint::of(&reg("PostgreSQL", ""));
        assert_eq!(made.hosts, [("db.example".into(), Some(5433))]);
        assert_eq!(made.user, "admin");
        let mut set = reg(
            "PostgreSQL",
            "jdbc:postgresql://a:5432,[::1]:5433/postgres?sslmode=require&ApplicationName=x",
        );
        set.properties = vec![DriverSetting {
            name: "sslrootcert".into(),
            value: "/certs/root ca.crt".into(),
        }];
        let endpoint = Endpoint::of(&set);
        assert_eq!(
            endpoint.hosts,
            [("a".into(), Some(5432)), ("::1".into(), Some(5433))]
        );
        assert_eq!(
            endpoint.login_args(Client::Postgres),
            ["--host=a,::1", "--port=5432,5433", "--username=admin"]
        );
        assert_eq!(
            endpoint.pg_database("sales"),
            "dbname=sales sslmode=require sslrootcert='/certs/root ca.crt'"
        );
        assert_eq!(made.pg_database("it's"), "it's");
        let ssl = Endpoint::of(&reg("PostgreSQL", "jdbc:postgresql://h/db?ssl=true"));
        assert_eq!(ssl.pg_database("db"), "dbname=db sslmode=verify-full");
    }

    #[test]
    fn mysql_and_mariadb_encryption() {
        let mysql = Endpoint::of(&reg(
            "MySQL",
            "jdbc:mysql://h:3306/wds?allowMultiQueries=true&sslMode=required",
        ));
        assert_eq!(
            mysql.login_args(Client::MySql),
            [
                "--host=h",
                "--port=3306",
                "--user=admin",
                "--ssl-mode=REQUIRED"
            ]
        );
        let plain = Endpoint::of(&reg("MySQL", "jdbc:mysql://h/wds?useSSL=false"));
        assert_eq!(plain.ssl_args(Client::MySql), ["--ssl-mode=DISABLED"]);
        let maria = Endpoint::of(&reg(
            "MariaDB 10.x",
            "jdbc:mariadb://h:3307/wds?sslMode=trust",
        ));
        assert_eq!(
            maria.ssl_args(Client::MariaDb),
            ["--ssl", "--skip-ssl-verify-server-cert"]
        );
        let default = Endpoint::of(&reg("MariaDB 10.x", "jdbc:mariadb://h:3307/wds"));
        assert!(default.ssl_args(Client::MariaDb).is_empty());
    }

    #[test]
    fn pg_dump_and_pg_restore() {
        let endpoint = Endpoint::of(&reg("PostgreSQL", ""));
        let dump = Dump {
            database: "sales".into(),
            path: "/backups/sales.dump".into(),
            owners: false,
            ..Dump::default()
        };
        let job = backup(Client::Postgres, &found(), &endpoint, &dump);
        assert_eq!(job.program, PathBuf::from("/usr/bin/pg_dump"));
        assert_eq!(
            job.args,
            [
                "--host=db.example",
                "--port=5433",
                "--username=admin",
                "--format=custom",
                "--no-owner",
                "--verbose",
                "--file=/backups/sales.dump",
                "--dbname=sales",
            ]
        );
        let plain = Dump {
            custom: false,
            content: Content::Schema,
            create_database: true,
            ..dump
        };
        let args = backup(Client::Postgres, &found(), &endpoint, &plain).args;
        assert!(args.contains(&"--format=plain".into()));
        assert!(args.contains(&"--schema-only".into()));
        assert!(args.contains(&"--clean".into()) && args.contains(&"--create".into()));
        let load = Load {
            database: "copy".into(),
            path: "/backups/sales.dump".into(),
            format: Format::Custom,
            clean: true,
            owners: true,
            privileges: true,
            single_transaction: false,
            stop_on_error: true,
        };
        let job = restore(Client::Postgres, &found(), &endpoint, &load);
        assert_eq!(job.program, PathBuf::from("/usr/bin/pg_restore"));
        assert_eq!(
            &job.args[3..6],
            ["--clean", "--if-exists", "--exit-on-error"]
        );
        assert_eq!(job.args.last().unwrap(), "/backups/sales.dump");
        assert_eq!(job.input, None);
        let sql = Load {
            format: Format::Sql,
            ..load
        };
        let job = restore(Client::Postgres, &found(), &endpoint, &sql);
        assert_eq!(job.program, PathBuf::from("/usr/bin/psql"));
        assert!(job.args.contains(&"ON_ERROR_STOP=1".into()));
        assert_eq!(job.input, Some(PathBuf::from("/backups/sales.dump")));
    }

    #[test]
    fn mysqldump_and_mysql() {
        let endpoint = Endpoint::of(&reg("MySQL", "jdbc:mysql://h:3306/wds"));
        let found = Found {
            dump: PathBuf::from("/usr/bin/mysqldump"),
            sql: PathBuf::from("/usr/bin/mysql"),
            restore: None,
            ..found()
        };
        let dump = Dump {
            database: "shop".into(),
            path: "/b/shop.sql".into(),
            events: false,
            ..Dump::default()
        };
        assert_eq!(
            backup(Client::MySql, &found, &endpoint, &dump).args,
            [
                "--host=h",
                "--port=3306",
                "--user=admin",
                "--no-tablespaces",
                "--single-transaction",
                "--routines",
                "--verbose",
                "--result-file=/b/shop.sql",
                "shop",
            ]
        );
        let load = Load {
            database: "shop2".into(),
            path: "/b/shop.sql".into(),
            format: Format::Sql,
            clean: false,
            owners: true,
            privileges: true,
            single_transaction: false,
            stop_on_error: false,
        };
        let job = restore(Client::MySql, &found, &endpoint, &load);
        assert_eq!(job.program, PathBuf::from("/usr/bin/mysql"));
        assert_eq!(job.args[3..], ["--force", "shop2"]);
        assert_eq!(job.input, Some(PathBuf::from("/b/shop.sql")));
    }

    #[test]
    fn formats_by_their_start() {
        let dir = std::env::temp_dir().join(format!("wds-format-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let custom = dir.join("a.dump");
        std::fs::write(&custom, b"PGDMP\x01\x10").unwrap();
        let sql = dir.join("a.sql");
        std::fs::write(&sql, b"-- PostgreSQL database dump\n").unwrap();
        let mut tar = vec![0u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        let tar_path = dir.join("a.tar");
        std::fs::write(&tar_path, tar).unwrap();
        assert_eq!(Format::of(Client::Postgres, &custom), Format::Custom);
        assert_eq!(Format::of(Client::Postgres, &sql), Format::Sql);
        assert_eq!(Format::of(Client::Postgres, &tar_path), Format::Tar);
        assert_eq!(Format::of(Client::Postgres, &dir), Format::Directory);
        assert_eq!(Format::of(Client::MySql, &custom), Format::Sql);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Backups made and restored for real, into scratch databases of the test
/// VM, with the tools the WDS_TOOLS_<CLIENT> folders have, else those
/// found:
///
///     cargo test -p wds-app dumps::live -- --ignored --nocapture
#[cfg(test)]
mod live {
    use std::sync::atomic::AtomicBool;

    use wds_jdbc::{ConnectOptions, Connection, JvmOptions, drivers, jvm};

    use super::*;
    use crate::client_tools;

    const COPY: &str = "wds_dump_copy";
    const PLAIN: &str = "wds_dump_plain";

    fn host() -> String {
        std::env::var("WDS_TESTENV_HOST").unwrap_or_else(|_| "192.168.122.60".into())
    }

    fn registration(server_type: &str, port: u16, login: &str) -> Registration {
        Registration {
            server_type: server_type.into(),
            host: host(),
            port: Some(port),
            login: login.into(),
            password: std::env::var("WDS_TESTENV_PASSWORD")
                .unwrap_or_else(|_| "Wds_Test_2026".into()),
            ..Default::default()
        }
    }

    fn tools(client: Client, variable: &str) -> Found {
        let folder = std::env::var(variable).unwrap_or_default();
        client_tools::find(client, &folder).unwrap_or_else(|err| panic!("{err}"))
    }

    fn connect(reg: &Registration, database: &str) -> Connection {
        jvm::start(&JvmOptions::default()).expect("JVM starts");
        let reg = reg.clone().in_database(database);
        let options = reg
            .connect_options(drivers::default_drivers_dir())
            .expect("a driver");
        wds_jdbc::connect(&ConnectOptions { ..options }).expect("connects")
    }

    fn count(conn: &Connection, table: &str) -> String {
        let table = conn
            .query(&format!("select count(*) from {table}"), &[])
            .unwrap_or_else(|err| panic!("{table}: {err}"));
        table.rows[0][0].clone().unwrap_or_default()
    }

    fn run(job: &client_tools::Job) {
        println!("{}", job.command());
        client_tools::run(job, &AtomicBool::new(false), |heard| {
            if let client_tools::Heard::Said(said) = heard {
                println!("  {said}");
            }
        })
        .unwrap_or_else(|err| panic!("{}: {err}", job.command()));
    }

    /// The test's own: the tests run side by side.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wds dumps {} {test}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn load(database: &str, path: &Path, client: Client) -> Load {
        Load {
            database: database.into(),
            path: path.display().to_string(),
            format: Format::of(client, path),
            clean: false,
            owners: true,
            privileges: true,
            single_transaction: false,
            stop_on_error: true,
        }
    }

    #[test]
    #[ignore = "needs the test VM and PostgreSQL's client tools"]
    fn postgres_backups() {
        let client = Client::Postgres;
        let found = tools(client, "WDS_TOOLS_POSTGRES");
        let reg = registration("PostgreSQL", 5432, "postgres");
        let endpoint = Endpoint::of(&reg);
        let admin = connect(&reg, "postgres");
        for db in [COPY, PLAIN] {
            admin
                .execute(&format!("drop database if exists {db} with (force)"), None)
                .unwrap();
        }
        let dir = scratch("postgres");
        let custom = dir.join("water data.dump");
        let plain = dir.join("water's data.sql");
        let dump = |path: &Path, custom: bool| Dump {
            database: "waterdata".into(),
            path: path.display().to_string(),
            custom,
            ..Dump::default()
        };
        run(&backup(client, &found, &endpoint, &dump(&custom, true)));
        run(&backup(client, &found, &endpoint, &dump(&plain, false)));
        assert_eq!(Format::of(client, &custom), Format::Custom);
        assert_eq!(Format::of(client, &plain), Format::Sql);
        let source = count(&connect(&reg, "waterdata"), "hydro.measurements");
        for (db, path) in [(COPY, &custom), (PLAIN, &plain)] {
            admin
                .execute(&format!("create database {db}"), None)
                .unwrap();
            run(&restore(client, &found, &endpoint, &load(db, path, client)));
            let copy = connect(&reg, db);
            assert_eq!(count(&copy, "hydro.measurements"), source, "{db}");
        }
        for db in [COPY, PLAIN] {
            admin
                .execute(&format!("drop database {db} with (force)"), None)
                .unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scratch database of every kind of object, backed up, restored as
    /// a copy, then a script that fails.
    fn mysql_family(client: Client, server_type: &str, port: u16, variable: &str) {
        const SOURCE: &str = "wds_dump_source";
        let found = tools(client, variable);
        let reg = registration(server_type, port, "root");
        let endpoint = Endpoint::of(&reg);
        let admin = connect(&reg, "information_schema");
        for db in [SOURCE, COPY] {
            admin
                .execute(&format!("drop database if exists {db}"), None)
                .unwrap();
        }
        admin
            .execute(&format!("create database {SOURCE}"), None)
            .unwrap();
        let source = connect(&reg, SOURCE);
        for sql in [
            "create table readings (id int primary key auto_increment, at datetime, level decimal(8, 2), note text)",
            "insert into readings (at, level, note) select now() - interval seq hour, seq / 10, repeat('x', seq % 50) from (select a.n * 100 + b.n * 10 + c.n as seq from (select 0 n union select 1 union select 2 union select 3 union select 4 union select 5 union select 6 union select 7 union select 8 union select 9) a, (select 0 n union select 1 union select 2 union select 3 union select 4 union select 5 union select 6 union select 7 union select 8 union select 9) b, (select 0 n union select 1 union select 2 union select 3 union select 4 union select 5 union select 6 union select 7 union select 8 union select 9) c) numbers",
            "create view high as select * from readings where level > 50",
            "create table audit (id int, at datetime)",
            "create trigger readings_audit after insert on readings for each row insert into audit values (new.id, new.at)",
            "create procedure highest() select max(level) from readings",
        ] {
            source
                .execute(sql, None)
                .unwrap_or_else(|err| panic!("{sql}: {err}"));
        }
        let dir = scratch(client.name());
        let path = dir.join(format!("{} water.sql", client.name()));
        let dump = Dump {
            database: SOURCE.into(),
            path: path.display().to_string(),
            custom: false,
            ..Dump::default()
        };
        run(&backup(client, &found, &endpoint, &dump));
        admin
            .execute(&format!("create database {COPY}"), None)
            .unwrap();
        run(&restore(
            client,
            &found,
            &endpoint,
            &load(COPY, &path, client),
        ));
        assert_eq!(count(&admin, &format!("{COPY}.readings")), "1000");
        assert_eq!(
            count(&admin, &format!("{COPY}.high")),
            count(&admin, &format!("{SOURCE}.high"))
        );
        let objects = format!(
            "(select count(*) from information_schema.triggers where trigger_schema = '{COPY}') + \
             (select count(*) from information_schema.routines where routine_schema = '{COPY}')"
        );
        let found_objects = admin.query(&format!("select {objects}"), &[]).unwrap();
        assert_eq!(found_objects.rows[0][0].as_deref(), Some("2"));
        // A failing script stops and says why.
        let broken = dir.join("broken.sql");
        std::fs::write(
            &broken,
            "create table t (id int);\nselect * from nowhere;\n",
        )
        .unwrap();
        let job = restore(client, &found, &endpoint, &load(COPY, &broken, client));
        let failed = client_tools::run(&job, &AtomicBool::new(false), |_| {});
        assert!(
            failed.as_ref().is_err_and(|err| err.contains("nowhere")),
            "{failed:?}"
        );
        drop(source);
        for db in [SOURCE, COPY] {
            admin.execute(&format!("drop database {db}"), None).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "needs the test VM and MySQL's client tools"]
    fn mysql_backups() {
        mysql_family(Client::MySql, "MySQL", 3306, "WDS_TOOLS_MYSQL");
    }

    #[test]
    #[ignore = "needs the test VM and MariaDB's client tools"]
    fn mariadb_backups() {
        mysql_family(Client::MariaDb, "MariaDB 10.x", 3307, "WDS_TOOLS_MARIADB");
    }
}
