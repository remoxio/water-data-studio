//! Database administration: a database taken offline and brought back,
//! shrunk, backed up and restored, detached and attached. A dialect's
//! [`Admin`] gives the reads and statements; the tasks it leaves out are
//! not offered.

use crate::{Quote, Row};

/// What a dialect can do to a database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tasks {
    pub offline: bool,
    pub shrink_database: bool,
    /// Shrink Database can move pages to the front first.
    pub reorganize: bool,
    pub shrink_files: bool,
    pub backup: bool,
    pub restore: bool,
    /// Detach, leaving the files, and Attach them again.
    pub detach: bool,
}

/// Where backup files are: on the server, as its own paths, or on this
/// computer (SQLite, and what client tools write).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Files {
    Server,
    Local,
}

/// The client tools that back a dialect's databases up and restore them,
/// run on this computer: pg_dump, mysqldump and the like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Client {
    Postgres,
    MySql,
    MariaDb,
}

impl Client {
    pub fn name(self) -> &'static str {
        match self {
            Client::Postgres => "PostgreSQL",
            Client::MySql => "MySQL",
            Client::MariaDb => "MariaDB",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Full,
    Differential,
    Log,
}

impl BackupKind {
    pub fn label(self) -> &'static str {
        match self {
            BackupKind::Full => "Full",
            BackupKind::Differential => "Differential",
            BackupKind::Log => "Transaction Log",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Backup {
    pub database: String,
    pub kind: BackupKind,
    pub path: String,
    /// Does not change the backup chain.
    pub copy_only: bool,
    /// Writes over the backups the file holds, rather than adding to them.
    pub overwrite: bool,
    pub compress: bool,
    pub checksum: bool,
    /// Reads the backup back once written.
    pub verify: bool,
}

/// A backup set, as a backup file lists them.
#[derive(Debug, Clone, PartialEq)]
pub struct BackupSet {
    pub position: u32,
    pub name: String,
    pub kind: BackupKind,
    pub database: String,
    pub finished: String,
    pub bytes: u64,
}

/// A database file a backup holds, or a detached database's primary file
/// lists: data or log.
#[derive(Debug, Clone, PartialEq)]
pub struct BackupFile {
    pub logical: String,
    pub physical: String,
    pub log: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Restore {
    pub database: String,
    pub path: String,
    pub position: u32,
    /// Each file and where it goes.
    pub files: Vec<(String, String)>,
    /// Writes over a database of the name.
    pub replace: bool,
    /// Leaves the database ready to use; else ready to restore more backups.
    pub recovery: bool,
    /// Disconnects the database's other sessions first.
    pub close_connections: bool,
}

/// A detached database's files, attached again.
#[derive(Debug, Clone, PartialEq)]
pub struct Attach {
    pub database: String,
    /// Each file's path, the primary data file first.
    pub files: Vec<String>,
    /// Leaves the log files out, for the server to make a new one.
    pub rebuild_log: bool,
}

/// A schema exported to a file on the server, by a job running there.
#[derive(Debug, Clone, PartialEq)]
pub struct Export {
    /// The job's name, to stop it by.
    pub job: String,
    pub schema: String,
    /// The directory, as the database names it.
    pub directory: String,
    pub file: String,
    pub log: String,
    /// Definitions without rows.
    pub definitions_only: bool,
    /// The rows as they were when it started.
    pub consistent: bool,
}

/// A job on the server: what starts it, not to be cancelled, and what
/// waits for it to end, which is cancelled to stop it; the job goes on
/// until [`Admin::stop_job`] stops it.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub start: String,
    pub wait: String,
}

/// What an import does with a table that is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    Replace,
    Truncate,
    Append,
    Skip,
}

/// An export file imported into a schema.
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    /// The job's name, to stop it by.
    pub job: String,
    pub directory: String,
    pub file: String,
    pub log: String,
    /// The schema in the file.
    pub from: String,
    pub into: String,
    pub existing: Existing,
}

/// How Shrink File frees space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileShrink {
    /// Gives back the free space at the file's end.
    Release,
    /// Moves pages to the front, down to this many megabytes.
    Reorganize(u64),
    /// Moves the data to the filegroup's other files.
    Empty,
}

/// A database file, as Shrink shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct DatabaseFile {
    pub name: String,
    pub log: bool,
    pub filegroup: String,
    pub megabytes: f64,
    pub used_megabytes: f64,
    pub path: String,
}

pub trait Admin: Sync {
    fn tasks(&self) -> Tasks;

    fn backup_files(&self) -> Files {
        Files::Server
    }

    /// The client tools that back up and restore, where they do it rather
    /// than SQL.
    fn client(&self) -> Option<Client> {
        None
    }

    /// A schema is backed up by an export job on the server, and restored
    /// by an import job, rather than BACKUP and RESTORE.
    fn exports(&self) -> bool {
        false
    }

    /// One row where the database is there. Takes the database.
    fn exists(&self) -> &'static str {
        ""
    }

    /// One row: how many other sessions use the database. Takes the
    /// database.
    fn sessions(&self) -> &'static str {
        "select 0"
    }

    fn take_offline(&self, _database: &str, _close: bool, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    fn bring_online(&self, _database: &str, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    /// The database's files, read in it: (name, 'LOG' or another type,
    /// filegroup, megabytes, megabytes used, path).
    fn files(&self) -> &'static str {
        ""
    }

    /// Run in the database; with `free_percent`, pages move to the front
    /// first, leaving that much free. `files` are what [`Admin::files`]
    /// read.
    fn shrink_database(
        &self,
        _database: &str,
        _free_percent: Option<u8>,
        _files: &[DatabaseFile],
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }

    /// Each statement run is a step of the progress, where messages tell
    /// none.
    fn stepped(&self) -> bool {
        false
    }

    /// What failed, where a statement tells it in the rows it returns
    /// rather than failing.
    fn failed(&self, _rows: &[Row]) -> Option<String> {
        None
    }

    /// Run in the file's database.
    fn shrink_file(&self, _file: &str, _how: FileShrink) -> Vec<String> {
        Vec::new()
    }

    /// One row: the server's folders for backups, data files and log files.
    fn folders(&self) -> &'static str {
        ""
    }

    /// What reads a server folder's entries.
    fn folder(&self, _folder: &str) -> String {
        String::new()
    }

    /// Each entry's name, and whether it is a file.
    fn read_folder(&self, _rows: &[Row]) -> Vec<(String, bool)> {
        Vec::new()
    }

    /// One row per database: its recovery model, where log backups need
    /// one of its own. Takes the database.
    fn recovery_model(&self) -> Option<&'static str> {
        None
    }

    fn backup(&self, _backup: &Backup, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    /// What reads the backup sets in a backup file.
    fn backup_sets(&self, _path: &str) -> String {
        String::new()
    }

    fn read_backup_sets(&self, _rows: &[Row]) -> Vec<BackupSet> {
        Vec::new()
    }

    /// What reads the files of a backup set.
    fn backup_set_files(&self, _path: &str, _position: u32) -> String {
        String::new()
    }

    fn read_backup_set_files(&self, _rows: &[Row]) -> Vec<BackupFile> {
        Vec::new()
    }

    fn restore(&self, _restore: &Restore, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    /// The progress a message tells, in percent: "10 percent processed.".
    fn progress(&self, _message: &str) -> Option<u8> {
        None
    }

    /// One row per file of a database, offline too: name, 'LOG' or another
    /// type, path. Takes the database.
    fn file_paths(&self) -> &'static str {
        ""
    }

    fn detach(
        &self,
        _database: &str,
        _close: bool,
        _update_statistics: bool,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }

    /// What reads the name of the database a primary data file is of.
    fn attach_name(&self, _path: &str) -> String {
        String::new()
    }

    fn read_attach_name(&self, _rows: &[Row]) -> String {
        String::new()
    }

    /// What reads the files of the database a primary data file is of.
    fn attach_files(&self, _path: &str) -> String {
        String::new()
    }

    fn read_attach_files(&self, _rows: &[Row]) -> Vec<BackupFile> {
        Vec::new()
    }

    fn attach(&self, _attach: &Attach, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    /// The directories export files go to: rows of name and path.
    fn directories(&self) -> &'static str {
        ""
    }

    /// One row: a file's size in bytes, null where it is not there. Takes
    /// the directory and the file.
    fn file_size(&self) -> &'static str {
        ""
    }

    /// One row: a text file's contents. Takes the directory and the file.
    fn file_text(&self) -> &'static str {
        ""
    }

    /// One row: the schemas an export file holds, separated by commas.
    /// Takes the directory and the file.
    fn file_schemas(&self) -> &'static str {
        ""
    }

    fn export(&self, _export: &Export) -> Option<Job> {
        None
    }

    fn import(&self, _import: &Import) -> Option<Job> {
        None
    }

    /// Stops an export or import job by its name, if it is still there.
    fn stop_job(&self, _job: &str) -> String {
        String::new()
    }

    /// One row while a job is there: its state. Takes the job's name.
    fn job_state(&self) -> &'static str {
        ""
    }

    /// The problems an export or import job's log tells.
    fn log_problems(&self, _log: &str) -> Vec<String> {
        Vec::new()
    }
}

/// `name` in `folder`, with the folder's own separator.
pub fn join(folder: &str, name: &str) -> String {
    let separator = if folder.contains('\\') { '\\' } else { '/' };
    match folder.ends_with(['/', '\\']) || folder.is_empty() {
        true => format!("{folder}{name}"),
        false => format!("{folder}{separator}{name}"),
    }
}

/// The folder of a server path.
pub fn parent(path: &str) -> &str {
    match path.trim_end_matches(['/', '\\']).rfind(['/', '\\']) {
        Some(0) => &path[..1],
        Some(at) => &path[..at],
        None => "",
    }
}

/// New files for a backup's restored into `database`: data files in
/// `data`, logs in `logs`, named after the database and keeping their
/// extensions, so they do not clash with the files of the database
/// backed up.
pub fn relocated(
    files: &[BackupFile],
    database: &str,
    data: &str,
    logs: &str,
) -> Vec<(String, String)> {
    let (mut datas, mut log_files) = (0, 0);
    files
        .iter()
        .map(|file| {
            let extension = file
                .physical
                .rsplit(['/', '\\'])
                .next()
                .and_then(|name| name.rsplit_once('.'))
                .map_or(if file.log { "ldf" } else { "mdf" }, |(_, extension)| {
                    extension
                });
            let (folder, count, suffix) = match file.log {
                true => (logs, &mut log_files, "_log"),
                false => (data, &mut datas, ""),
            };
            let number = match *count {
                0 => String::new(),
                n => format!("_{n}"),
            };
            *count += 1;
            let name = format!("{database}{suffix}{number}.{extension}");
            (file.logical.clone(), join(folder, &name))
        })
        .collect()
}

/// A file name's or path's text as an SQL string.
pub(crate) fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

pub(crate) fn text(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

/// The rows of [`Admin::files`].
pub fn database_files(rows: &[Row]) -> Vec<DatabaseFile> {
    let number = |row: &Row, ix: usize| text(row, ix).parse().unwrap_or(0.);
    rows.iter()
        .map(|row| DatabaseFile {
            name: text(row, 0),
            log: text(row, 1).eq_ignore_ascii_case("LOG"),
            filegroup: text(row, 2),
            megabytes: number(row, 3),
            used_megabytes: number(row, 4),
            path: text(row, 5),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{BackupFile, join, parent, relocated};

    #[test]
    fn server_paths() {
        assert_eq!(
            join("/var/opt/mssql/data", "a.bak"),
            "/var/opt/mssql/data/a.bak"
        );
        assert_eq!(
            join("/var/opt/mssql/data/", "a.bak"),
            "/var/opt/mssql/data/a.bak"
        );
        assert_eq!(join("D:\\Backup", "a.bak"), "D:\\Backup\\a.bak");
        assert_eq!(parent("/var/opt/mssql/data/a.bak"), "/var/opt/mssql/data");
        assert_eq!(parent("/var"), "/");
        assert_eq!(parent("D:\\Backup\\a.bak"), "D:\\Backup");
    }

    #[test]
    fn restored_files_named_after_the_database() {
        let file = |logical: &str, physical: &str, log| BackupFile {
            logical: logical.into(),
            physical: physical.into(),
            log,
        };
        let files = [
            file("sales", "/data/sales.mdf", false),
            file("sales_2", "/data/sales_2.ndf", false),
            file("sales_log", "/data/sales_log.ldf", true),
        ];
        assert_eq!(
            relocated(&files, "copy", "/var/data/", "/var/logs"),
            [
                ("sales".into(), "/var/data/copy.mdf".into()),
                ("sales_2".into(), "/var/data/copy_1.ndf".into()),
                ("sales_log".into(), "/var/logs/copy_log.ldf".into()),
            ]
        );
    }
}
