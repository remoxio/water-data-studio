//! The client tools PostgreSQL, MySQL and MariaDB databases are backed up
//! and restored with, found on this computer or in the folder Settings ›
//! General › Client Tools names, and their runs.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use wds_catalog::admin::Client;

/// The setting naming a client's folder; empty to find it.
pub fn key(client: Client) -> &'static str {
    match client {
        Client::Postgres => "clients.postgres",
        Client::MySql => "clients.mysql",
        Client::MariaDb => "clients.mariadb",
    }
}

/// Backs up: pg_dump, mysqldump, mariadb-dump.
pub fn dump_program(client: Client) -> &'static str {
    match client {
        Client::Postgres => "pg_dump",
        Client::MySql => "mysqldump",
        Client::MariaDb => "mariadb-dump",
    }
}

/// Runs SQL scripts: psql, mysql, mariadb.
fn sql_program(client: Client) -> &'static str {
    match client {
        Client::Postgres => "psql",
        Client::MySql => "mysql",
        Client::MariaDb => "mariadb",
    }
}

/// How to get them, on this system.
pub fn install_hint(client: Client) -> &'static str {
    match (client, std::env::consts::OS) {
        (Client::Postgres, "windows") => {
            "Install PostgreSQL from postgresql.org; its Command Line Tools are enough."
        }
        (Client::Postgres, "macos") => "Install them with brew install libpq, or Postgres.app.",
        (Client::Postgres, _) => {
            "Install your system's PostgreSQL client package: postgresql on Fedora, postgresql-client on Debian and Ubuntu."
        }
        (Client::MySql, "windows") => "Install MySQL Server from dev.mysql.com; it has the tools.",
        (Client::MySql, "macos") => "Install them with brew install mysql-client.",
        (Client::MySql, _) => {
            "Install your system's MySQL client package: mysql on Fedora, mysql-client on Debian and Ubuntu."
        }
        (Client::MariaDb, "windows") => "Install MariaDB from mariadb.org; it has the tools.",
        (Client::MariaDb, "macos") => "Install them with brew install mariadb.",
        (Client::MariaDb, _) => {
            "Install your system's MariaDB client package: mariadb on Fedora, mariadb-client on Debian and Ubuntu."
        }
    }
}

/// A version as its numbers: 18.6, 8.4.10.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub Vec<u32>);

impl Version {
    /// The numbers `text` starts with.
    pub fn parse(text: &str) -> Option<Self> {
        let end = text
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(text.len());
        let numbers: Vec<u32> = text[..end]
            .split('.')
            .map_while(|n| n.parse().ok())
            .collect();
        (!numbers.is_empty()).then_some(Self(numbers))
    }

    /// PostgreSQL's major version: 9.6, then 10, 11...
    fn major(&self) -> (u32, u32) {
        match self.0.as_slice() {
            [first, second, ..] if *first < 10 => (*first, *second),
            [first, ..] => (*first, 0),
            [] => (0, 0),
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let numbers: Vec<String> = self.0.iter().map(u32::to_string).collect();
        f.write_str(&numbers.join("."))
    }
}

/// A client's tools found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub folder: PathBuf,
    pub version: Version,
    pub dump: PathBuf,
    pub sql: PathBuf,
    /// pg_restore, which reads what pg_dump writes but plain SQL.
    pub restore: Option<PathBuf>,
}

/// The tools in the folder Settings names, else the newest found.
pub fn find(client: Client, folder: &str) -> Result<Found, String> {
    match folder.trim() {
        "" => detect(client),
        folder => check(client, Path::new(folder)),
    }
}

/// The newest tools in the PATH or where installers put them; else why
/// there are none, as another client's tools of the name.
fn detect(client: Client) -> Result<Found, String> {
    let mut seen = Vec::new();
    let mut unfit = None;
    let mut newest: Option<Found> = None;
    for folder in candidates(client) {
        let key = fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone());
        let has = dump_names(client)
            .iter()
            .any(|name| folder.join(exe(name)).is_file());
        if seen.contains(&key) || !has {
            continue;
        }
        seen.push(key);
        match check(client, &folder) {
            Ok(found) if newest.as_ref().is_none_or(|n| found.version > n.version) => {
                newest = Some(found)
            }
            Ok(_) => {}
            Err(reason) => unfit = unfit.or(Some(reason)),
        }
    }
    newest.ok_or_else(|| {
        unfit.unwrap_or_else(|| format!("{} was not found on this computer.", dump_program(client)))
    })
}

/// The names a client's backup tool has had.
fn dump_names(client: Client) -> &'static [&'static str] {
    match client {
        // Before 10.5 MariaDB's were named as MySQL's.
        Client::MariaDb => &["mariadb-dump", "mysqldump"],
        Client::Postgres => &["pg_dump"],
        Client::MySql => &["mysqldump"],
    }
}

/// The client's tools in `folder`.
fn check(client: Client, folder: &Path) -> Result<Found, String> {
    let Some(dump) = dump_names(client)
        .iter()
        .map(|name| folder.join(exe(name)))
        .find(|path| path.is_file())
    else {
        return Err(format!(
            "{} has no {}.",
            folder.display(),
            dump_program(client)
        ));
    };
    let said = version_text(&dump).ok_or_else(|| format!("{} does not run.", dump.display()))?;
    let version = version_of(client, &said).ok_or_else(|| {
        let theirs = match client {
            Client::MySql => "MariaDB's",
            _ => "another client's",
        };
        format!("{} is {theirs}, not {}'s.", dump.display(), client.name())
    })?;
    let sql_names: &[&str] = match (client, dump.ends_with(exe("mysqldump"))) {
        (Client::MariaDb, true) => &["mysql"],
        _ => &[sql_program(client)],
    };
    let sql = folder.join(exe(sql_names[0]));
    if !sql.is_file() {
        return Err(format!("{} has no {}.", folder.display(), sql_names[0]));
    }
    let restore = match client {
        Client::Postgres => {
            let path = folder.join(exe("pg_restore"));
            if !path.is_file() {
                return Err(format!("{} has no pg_restore.", folder.display()));
            }
            Some(path)
        }
        _ => None,
    };
    Ok(Found {
        folder: folder.to_path_buf(),
        version,
        dump,
        sql,
        restore,
    })
}

/// The version a tool's `--version` tells, where it is the client's.
fn version_of(client: Client, said: &str) -> Option<Version> {
    let maria = said.contains("MariaDB");
    match client {
        Client::Postgres => {
            let at = said.find("(PostgreSQL) ")? + "(PostgreSQL) ".len();
            Version::parse(&said[at..])
        }
        Client::MySql if maria => None,
        // "Ver 8.4.10 for Linux", or before 8.0 "Ver 10.13 Distrib 5.7.44".
        Client::MySql => {
            let at = said
                .find("Distrib ")
                .map(|at| at + "Distrib ".len())
                .or_else(|| said.find("Ver ").map(|at| at + "Ver ".len()))?;
            Version::parse(&said[at..])
        }
        // "from 11.8.8-MariaDB, client 10.19", or "Distrib 10.5.22-MariaDB".
        Client::MariaDb if maria => said
            .split_whitespace()
            .find(|word| word.contains("-MariaDB"))
            .and_then(Version::parse),
        Client::MariaDb => None,
    }
}

fn version_text(program: &Path) -> Option<String> {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    no_window(&mut command);
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The PATH's folders, then where installers put the client's tools.
fn candidates(client: Client) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let program_files =
        std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    let patterns: Vec<String> = match (client, std::env::consts::OS) {
        (Client::Postgres, "windows") => vec![format!("{program_files}\\PostgreSQL\\*\\bin")],
        (Client::Postgres, "macos") => [
            "/Applications/Postgres.app/Contents/Versions/*/bin",
            "/opt/homebrew/opt/libpq/bin",
            "/usr/local/opt/libpq/bin",
            "/opt/homebrew/opt/postgresql@*/bin",
            "/usr/local/opt/postgresql@*/bin",
            "/Library/PostgreSQL/*/bin",
        ]
        .map(String::from)
        .to_vec(),
        (Client::Postgres, _) => [
            "/usr/lib/postgresql/*/bin",
            "/usr/pgsql-*/bin",
            "/usr/local/pgsql/bin",
        ]
        .map(String::from)
        .to_vec(),
        (Client::MySql, "windows") => vec![format!("{program_files}\\MySQL\\MySQL Server *\\bin")],
        (Client::MySql, "macos") => [
            "/opt/homebrew/opt/mysql-client/bin",
            "/usr/local/opt/mysql-client/bin",
            "/opt/homebrew/opt/mysql/bin",
            "/usr/local/opt/mysql/bin",
            "/opt/homebrew/opt/mysql@*/bin",
            "/usr/local/mysql/bin",
        ]
        .map(String::from)
        .to_vec(),
        (Client::MySql, _) => vec!["/usr/local/mysql/bin".into()],
        (Client::MariaDb, "windows") => vec![format!("{program_files}\\MariaDB *\\bin")],
        (Client::MariaDb, "macos") => [
            "/opt/homebrew/opt/mariadb/bin",
            "/usr/local/opt/mariadb/bin",
            "/opt/homebrew/opt/mariadb@*/bin",
        ]
        .map(String::from)
        .to_vec(),
        (Client::MariaDb, _) => vec!["/usr/local/mariadb/bin".into()],
    };
    folders.extend(patterns.iter().flat_map(|pattern| expand(pattern)));
    folders
}

/// The folders a path with `*` in some of its parts names.
fn expand(pattern: &str) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::new()];
    for part in Path::new(pattern).components() {
        let part = part.as_os_str().to_string_lossy();
        paths = match part.split_once('*') {
            None => paths.into_iter().map(|path| path.join(&*part)).collect(),
            Some((before, after)) => paths
                .iter()
                .filter_map(|path| fs::read_dir(path).ok())
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    name.len() >= before.len() + after.len()
                        && name.starts_with(before)
                        && name.ends_with(after)
                })
                .collect(),
        };
    }
    paths.retain(|path| path.is_dir());
    paths.sort();
    paths
}

/// Whether `tool` can back up a server of version `server`: pg_dump
/// refuses a server newer than itself.
pub fn too_old(client: Client, tool: &Version, server: &Version) -> bool {
    client == Client::Postgres && tool.major() < server.major()
}

/// The version of the server a `version()` row describes.
pub fn server_version(client: Client, described: &str) -> Option<Version> {
    match client {
        Client::Postgres => {
            let at = described.find("PostgreSQL ")? + "PostgreSQL ".len();
            Version::parse(&described[at..])
        }
        _ => Version::parse(described.trim()),
    }
}

/// What a running task hears: what the tool says, and how far it is.
pub enum Heard {
    Said(String),
    Percent(u8),
}

/// A tool's run.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub client: Client,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Kept out of the arguments, so no other process sees it.
    pub password: String,
    /// The file the tool reads as its input.
    pub input: Option<PathBuf>,
}

impl Job {
    /// The command, as typed in a shell; it asks for the password.
    pub fn command(&self) -> String {
        let mut words = vec![quote(&self.program.display().to_string())];
        words.extend(self.args.iter().map(|arg| quote(arg)));
        if self.client != Client::Postgres && !self.password.is_empty() {
            words.insert(1, "--password".into());
        }
        if let Some(input) = &self.input {
            words.push(format!("< {}", quote(&input.display().to_string())));
        }
        words.join(" ")
    }

    /// A line the tool tells its progress with, as it reads.
    fn progress<'a>(&self, line: &'a str) -> Option<&'a str> {
        match self.client {
            Client::Postgres => {
                let (_, said) = line.split_once(": ")?;
                let tool = line.starts_with("pg_dump: ") || line.starts_with("pg_restore: ");
                let problem = ["error:", "warning:", "detail:", "hint:", "FATAL:", "ERROR:"]
                    .iter()
                    .any(|word| said.starts_with(word));
                (tool && !problem).then_some(said)
            }
            _ => line.strip_prefix("-- "),
        }
    }
}

/// A shell word: as it is, else in quotes.
fn quote(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_=./:,@%+\\".contains(c));
    match (plain, cfg!(windows)) {
        (true, _) => word.to_owned(),
        (false, true) => format!("\"{}\"", word.replace('"', "\\\"")),
        (false, false) => format!("'{}'", word.replace('\'', "'\\''")),
    }
}

/// A file with the password, only the user can read, gone once dropped.
struct Secret(PathBuf);

impl Secret {
    fn write(text: &str) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = std::env::temp_dir().join(format!("wds-{}-{nanos}", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options
            .open(&path)
            .and_then(|mut file| file.write_all(text.as_bytes()));
        match written {
            Ok(()) => Ok(Self(path)),
            Err(err) => {
                let _ = fs::remove_file(&path);
                Err(format!("The password could not be handed over: {err}"))
            }
        }
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The password as a password file has it: libpq's, or an option file's.
fn secret_text(client: Client, password: &str) -> String {
    match client {
        Client::Postgres => format!(
            "*:*:*:*:{}\n",
            password.replace('\\', "\\\\").replace(':', "\\:")
        ),
        _ => format!(
            "[client]\npassword=\"{}\"\n",
            password.replace('\\', "\\\\").replace('"', "\\\"")
        ),
    }
}

/// The lines kept for what went wrong.
const KEPT: usize = 20;

/// Runs `job` until it ends or `stop` is set, telling `heard` its progress.
pub fn run(job: &Job, stop: &AtomicBool, heard: impl Fn(Heard) + Sync) -> Result<(), String> {
    let secret = match job.password.is_empty() {
        true => None,
        false => Some(Secret::write(&secret_text(job.client, &job.password))?),
    };
    let mut command = Command::new(&job.program);
    match (&secret, job.client) {
        (Some(secret), Client::Postgres) => {
            command.env("PGPASSFILE", &secret.0);
        }
        // It has to come first.
        (Some(secret), _) => {
            command.arg(format!("--defaults-extra-file={}", secret.0.display()));
        }
        (None, _) => {}
    }
    if job.client == Client::Postgres {
        // libpq would ask for a password on the terminal WDS started from.
        command.arg("--no-password");
    }
    command
        .args(&job.args)
        .stdin(match job.input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    no_window(&mut command);
    let input = match &job.input {
        Some(path) => Some(File::open(path).map_err(|err| format!("{}: {err}", path.display()))?),
        None => None,
    };
    let name = job
        .program
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut child = command
        .spawn()
        .map_err(|err| format!("{name} could not start: {err}"))?;
    let stdin = child.stdin.take();
    let stderr = child.stderr.take();
    let heard = &heard;
    thread::scope(|scope| {
        if let (Some(mut stdin), Some(mut file)) = (stdin, input) {
            scope.spawn(move || {
                let total = file.metadata().map_or(0, |m| m.len()).max(1);
                let (mut sent, mut told) = (0u64, None);
                let mut buffer = vec![0; 256 * 1024];
                while let Ok(read) = file.read(&mut buffer) {
                    // A tool that stopped reading has ended.
                    if read == 0 || stdin.write_all(&buffer[..read]).is_err() {
                        break;
                    }
                    sent += read as u64;
                    let percent = (sent * 100 / total).min(100) as u8;
                    if told != Some(percent) {
                        told = Some(percent);
                        heard(Heard::Percent(percent));
                    }
                }
            });
        }
        let listening = scope.spawn(move || {
            let mut kept: Vec<String> = Vec::new();
            let Some(stderr) = stderr else {
                return kept;
            };
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim_end().to_owned();
                if line.is_empty() {
                    continue;
                }
                match job.progress(&line) {
                    Some(said) => heard(Heard::Said(said.to_owned())),
                    None => {
                        heard(Heard::Said(line.clone()));
                        if kept.len() == KEPT {
                            kept.remove(0);
                        }
                        kept.push(line);
                    }
                }
            }
            kept
        });
        let status = loop {
            if stop.load(Ordering::Acquire) {
                self::stop(&mut child);
                let _ = child.wait();
                break Err("Stopped.".to_owned());
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => thread::sleep(Duration::from_millis(100)),
                Err(err) => break Err(err.to_string()),
            }
        };
        let kept = listening.join().unwrap_or_default();
        let status = status?;
        // What failed, without the statements a client echoes around it.
        let failed: Vec<String> = kept
            .iter()
            .filter(|line| line.contains("ERROR") || line.contains("error:"))
            .map(|line| shortened(line))
            .collect();
        match (status.success(), failed.is_empty()) {
            (true, true) => Ok(()),
            (true, false) => Err(format!(
                "{name} finished, but not everything went through:\n{}",
                failed.join("\n")
            )),
            (false, false) => Err(failed.join("\n")),
            (false, true) if kept.is_empty() => Err(format!("{name} failed ({status}).")),
            (false, true) => Err(kept
                .iter()
                .map(|line| shortened(line))
                .collect::<Vec<_>>()
                .join("\n")),
        }
    })
}

/// A line of at most 300 characters.
fn shortened(line: &str) -> String {
    match line.char_indices().nth(300) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

/// A console program run from a window opens no console of its own; on
/// Unix it leads a process group of its own, which [`stop`] ends whole.
fn no_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
}

/// Ends the tool and, on Unix, the processes it started, such as pg_dump's
/// workers, which would keep its output open.
fn stop(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // SAFETY: a plain signal to the group the child leads.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let _ = child.kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_the_tools_tell() {
        let v = |numbers: &[u32]| Some(Version(numbers.to_vec()));
        assert_eq!(
            version_of(Client::Postgres, "pg_dump (PostgreSQL) 18.6"),
            v(&[18, 6])
        );
        assert_eq!(
            version_of(
                Client::Postgres,
                "pg_dump (PostgreSQL) 16.4 (Ubuntu 16.4-1)"
            ),
            v(&[16, 4])
        );
        assert_eq!(
            version_of(
                Client::MySql,
                "mysqldump  Ver 8.4.10 for Linux on x86_64 (Source distribution)"
            ),
            v(&[8, 4, 10])
        );
        assert_eq!(
            version_of(
                Client::MySql,
                "mysqldump  Ver 10.13 Distrib 5.7.44, for Linux (x86_64)"
            ),
            v(&[5, 7, 44])
        );
        let maria = "mysqldump from 11.8.8-MariaDB, client 10.19 for Linux (x86_64)";
        assert_eq!(version_of(Client::MySql, maria), None);
        assert_eq!(version_of(Client::MariaDb, maria), v(&[11, 8, 8]));
        assert_eq!(
            version_of(
                Client::MariaDb,
                "mysqldump  Ver 10.19 Distrib 10.5.22-MariaDB, for Linux"
            ),
            v(&[10, 5, 22])
        );
        assert_eq!(
            version_of(Client::MariaDb, "mysqldump  Ver 8.4.10 for Linux"),
            None
        );
    }

    #[test]
    fn pg_dump_newer_than_the_server() {
        let server = |text: &str| server_version(Client::Postgres, text).unwrap();
        let tool = Version(vec![16, 4]);
        assert!(too_old(
            Client::Postgres,
            &tool,
            &server("PostgreSQL 18.1 (Debian 18.1-1.pgdg13+2) on x86_64-pc-linux-gnu")
        ));
        assert!(!too_old(
            Client::Postgres,
            &tool,
            &server("PostgreSQL 16.9 on x86_64")
        ));
        assert!(!too_old(
            Client::Postgres,
            &tool,
            &server("PostgreSQL 9.6.24 on x86_64")
        ));
        assert!(too_old(
            Client::Postgres,
            &Version(vec![9, 5, 3]),
            &server("PostgreSQL 9.6.24 on x86_64")
        ));
        assert_eq!(
            server_version(Client::MariaDb, "11.8.2-MariaDB-ubu2404"),
            Some(Version(vec![11, 8, 2]))
        );
        assert!(!too_old(
            Client::MySql,
            &Version(vec![8, 0]),
            &Version(vec![8, 4])
        ));
    }

    #[test]
    fn passwords_in_their_files() {
        assert_eq!(
            secret_text(Client::Postgres, r"a:b\c"),
            "*:*:*:*:a\\:b\\\\c\n"
        );
        assert_eq!(
            secret_text(Client::MySql, r#"x"y\z#"#),
            "[client]\npassword=\"x\\\"y\\\\z#\"\n"
        );
    }

    #[test]
    fn commands_as_typed() {
        let job = Job {
            client: Client::MySql,
            program: PathBuf::from("/usr/bin/mysql"),
            args: vec!["--host=db".into(), "water data".into()],
            password: "secret".into(),
            input: Some(PathBuf::from("/tmp/it's.sql")),
        };
        if !cfg!(windows) {
            assert_eq!(
                job.command(),
                "/usr/bin/mysql --password --host=db 'water data' < '/tmp/it'\\''s.sql'"
            );
        }
        let pg = Job {
            client: Client::Postgres,
            program: PathBuf::from("pg_dump"),
            args: vec!["--verbose".into()],
            password: "secret".into(),
            input: None,
        };
        assert_eq!(pg.command(), "pg_dump --verbose");
        assert_eq!(
            pg.progress("pg_dump: dumping contents of table \"public.t\""),
            Some("dumping contents of table \"public.t\"")
        );
        assert_eq!(pg.progress("pg_dump: error: connection failed"), None);
        assert_eq!(pg.progress("psql:<stdin>:3: ERROR:  syntax error"), None);
        assert_eq!(
            job.progress("-- Retrieving rows..."),
            Some("Retrieving rows...")
        );
    }

    #[test]
    fn folders_by_pattern() {
        let root = std::env::temp_dir().join(format!("wds-expand-{}", std::process::id()));
        for folder in ["pgsql-16/bin", "pgsql-18/bin", "pgsql-17", "other/bin"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let pattern = format!("{}/pgsql-*/bin", root.display());
        assert_eq!(
            expand(&pattern),
            [root.join("pgsql-16/bin"), root.join("pgsql-18/bin")]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_running_tool_stops() {
        if cfg!(windows) {
            return;
        }
        let job = Job {
            client: Client::MySql,
            program: PathBuf::from("/bin/sh"),
            // A shell that starts the sleep as a process of its own.
            args: vec!["-c".into(), "echo '-- going' >&2; sleep 30; exit 0".into()],
            password: String::new(),
            input: None,
        };
        let stop = AtomicBool::new(false);
        let heard = std::sync::Mutex::new(Vec::new());
        let started = std::time::Instant::now();
        let ran = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(400));
                stop.store(true, Ordering::Release);
            });
            run(&job, &stop, |news| {
                if let Heard::Said(said) = news {
                    heard.lock().unwrap().push(said);
                }
            })
        });
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(ran, Err("Stopped.".into()));
        assert_eq!(*heard.lock().unwrap(), ["going"]);
    }
}
