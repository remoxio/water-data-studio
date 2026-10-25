//! SQL Server's database tasks: offline and online, shrink, backup and
//! restore, detach and attach, as Management Studio's Tasks menu has them.

use super::SqlServer;
use super::ddl::name;
use crate::Quote;
use crate::Row;
use crate::admin::{
    Admin, Attach, Backup, BackupFile, BackupKind, BackupSet, DatabaseFile, FileShrink, Restore,
    Tasks, literal, text,
};

const SESSIONS: &str = "\
select count(*) from sys.dm_exec_sessions
where database_id = db_id(?) and session_id <> @@spid";

const FILES: &str = "\
select f.name, f.type_desc, isnull(g.name, ''), cast(f.size / 128.0 as decimal(18, 2)),
cast(fileproperty(f.name, 'SpaceUsed') / 128.0 as decimal(18, 2)), f.physical_name
from sys.database_files f
left join sys.filegroups g on g.data_space_id = f.data_space_id
order by f.file_id";

const FOLDERS: &str = "\
select cast(serverproperty('InstanceDefaultBackupPath') as nvarchar(4000)),
cast(serverproperty('InstanceDefaultDataPath') as nvarchar(4000)),
cast(serverproperty('InstanceDefaultLogPath') as nvarchar(4000))";

const RECOVERY_MODEL: &str = "select recovery_model_desc from sys.databases where name = ?";

const FILE_PATHS: &str = "\
select name, type_desc, physical_name from sys.master_files
where database_id = db_id(?) order by file_id";

fn string(text: &str) -> String {
    format!("N{}", literal(text))
}

impl Admin for SqlServer {
    fn tasks(&self) -> Tasks {
        Tasks {
            offline: true,
            shrink_database: true,
            reorganize: true,
            shrink_files: true,
            backup: true,
            restore: true,
            detach: true,
        }
    }

    fn sessions(&self) -> &'static str {
        SESSIONS
    }

    fn take_offline(&self, database: &str, close: bool, quote: Quote) -> Vec<String> {
        // Without closing them, other sessions make it fail rather than wait.
        let how = if close {
            "WITH ROLLBACK IMMEDIATE"
        } else {
            "WITH NO_WAIT"
        };
        vec![format!(
            "ALTER DATABASE {} SET OFFLINE {how}",
            name(database, quote)
        )]
    }

    fn bring_online(&self, database: &str, quote: Quote) -> Vec<String> {
        vec![format!(
            "ALTER DATABASE {} SET ONLINE",
            name(database, quote)
        )]
    }

    fn files(&self) -> &'static str {
        FILES
    }

    fn shrink_database(
        &self,
        database: &str,
        free_percent: Option<u8>,
        _: &[DatabaseFile],
        _: Quote,
    ) -> Vec<String> {
        let target = match free_percent {
            Some(percent) => percent.min(99).to_string(),
            None => "TRUNCATEONLY".into(),
        };
        vec![format!(
            "DBCC SHRINKDATABASE({}, {target})",
            string(database)
        )]
    }

    fn shrink_file(&self, file: &str, how: FileShrink) -> Vec<String> {
        let target = match how {
            FileShrink::Release => "TRUNCATEONLY".into(),
            FileShrink::Reorganize(megabytes) => megabytes.to_string(),
            FileShrink::Empty => "EMPTYFILE".into(),
        };
        vec![format!("DBCC SHRINKFILE({}, {target})", string(file))]
    }

    fn folders(&self) -> &'static str {
        FOLDERS
    }

    fn folder(&self, folder: &str) -> String {
        format!("EXEC master.sys.xp_dirtree {}, 1, 1", string(folder))
    }

    fn read_folder(&self, rows: &[Row]) -> Vec<(String, bool)> {
        rows.iter()
            .map(|row| (text(row, 0), text(row, 2) == "1"))
            .collect()
    }

    fn recovery_model(&self) -> Option<&'static str> {
        Some(RECOVERY_MODEL)
    }

    fn backup(&self, backup: &Backup, quote: Quote) -> Vec<String> {
        let what = match backup.kind {
            BackupKind::Log => "LOG",
            _ => "DATABASE",
        };
        let mut with = Vec::new();
        if backup.kind == BackupKind::Differential {
            with.push("DIFFERENTIAL".to_owned());
        }
        if backup.copy_only {
            with.push("COPY_ONLY".into());
        }
        with.push(if backup.overwrite { "INIT" } else { "NOINIT" }.into());
        let set = format!("{}-{} Backup", backup.database, backup.kind.label());
        with.push(format!("NAME = {}", string(&set)));
        if backup.compress {
            with.push("COMPRESSION".into());
        }
        if backup.checksum {
            with.push("CHECKSUM".into());
        }
        with.push("STATS = 10".into());
        let mut statements = vec![format!(
            "BACKUP {what} {} TO DISK = {} WITH {}",
            name(&backup.database, quote),
            string(&backup.path),
            with.join(", ")
        )];
        if backup.verify {
            // The set just written: the database's last in msdb.
            let database = string(&backup.database);
            let checksum = if backup.checksum { ", CHECKSUM" } else { "" };
            statements.push(format!(
                "DECLARE @position int;\n\
                 SELECT @position = position FROM msdb.dbo.backupset\n\
                 WHERE database_name = {database} AND backup_set_id =\n\
                 (SELECT MAX(backup_set_id) FROM msdb.dbo.backupset WHERE database_name = {database});\n\
                 RESTORE VERIFYONLY FROM DISK = {} WITH FILE = @position{checksum}",
                string(&backup.path)
            ));
        }
        statements
    }

    fn backup_sets(&self, path: &str) -> String {
        format!("RESTORE HEADERONLY FROM DISK = {}", string(path))
    }

    fn read_backup_sets(&self, rows: &[Row]) -> Vec<BackupSet> {
        rows.iter()
            .map(|row| BackupSet {
                position: text(row, 5).parse().unwrap_or(1),
                name: text(row, 0),
                kind: match text(row, 2).as_str() {
                    "2" => BackupKind::Log,
                    "5" => BackupKind::Differential,
                    _ => BackupKind::Full,
                },
                database: text(row, 9),
                finished: text(row, 18),
                bytes: text(row, 12).parse().unwrap_or(0),
            })
            .collect()
    }

    fn backup_set_files(&self, path: &str, position: u32) -> String {
        format!(
            "RESTORE FILELISTONLY FROM DISK = {} WITH FILE = {position}",
            string(path)
        )
    }

    fn read_backup_set_files(&self, rows: &[Row]) -> Vec<BackupFile> {
        rows.iter()
            .map(|row| BackupFile {
                logical: text(row, 0),
                physical: text(row, 1),
                log: text(row, 2) == "L",
            })
            .collect()
    }

    fn restore(&self, restore: &Restore, quote: Quote) -> Vec<String> {
        let database = name(&restore.database, quote);
        let mut statements = Vec::new();
        if restore.close_connections {
            statements.push(format!(
                "IF DB_ID({}) IS NOT NULL ALTER DATABASE {database} SET SINGLE_USER WITH ROLLBACK IMMEDIATE",
                string(&restore.database)
            ));
        }
        let mut with = vec![format!("FILE = {}", restore.position)];
        with.extend(
            restore
                .files
                .iter()
                .map(|(logical, path)| format!("MOVE {} TO {}", string(logical), string(path))),
        );
        if restore.replace {
            with.push("REPLACE".into());
        }
        with.push(
            if restore.recovery {
                "RECOVERY"
            } else {
                "NORECOVERY"
            }
            .into(),
        );
        with.push("STATS = 10".into());
        statements.push(format!(
            "RESTORE DATABASE {database} FROM DISK = {} WITH {}",
            string(&restore.path),
            with.join(", ")
        ));
        // A database left restoring takes no settings.
        if restore.close_connections && restore.recovery {
            statements.push(format!("ALTER DATABASE {database} SET MULTI_USER"));
        }
        statements
    }

    fn progress(&self, message: &str) -> Option<u8> {
        let percent = message.trim().strip_suffix(" percent processed.")?;
        percent.trim().parse().ok()
    }

    fn file_paths(&self) -> &'static str {
        FILE_PATHS
    }

    fn detach(
        &self,
        database: &str,
        close: bool,
        update_statistics: bool,
        quote: Quote,
    ) -> Vec<String> {
        let mut statements = Vec::new();
        // Closed this way, it is attached again for everyone, not a single
        // user.
        if close {
            let name = name(database, quote);
            statements.push(format!(
                "ALTER DATABASE {name} SET SINGLE_USER WITH ROLLBACK IMMEDIATE"
            ));
            statements.push(format!("ALTER DATABASE {name} SET MULTI_USER"));
        }
        let skip = if update_statistics { "false" } else { "true" };
        statements.push(format!(
            "EXEC master.dbo.sp_detach_db @dbname = {}, @skipchecks = '{skip}'",
            string(database)
        ));
        statements
    }

    fn attach_name(&self, path: &str) -> String {
        format!("DBCC CHECKPRIMARYFILE ({}, 2)", string(path))
    }

    fn read_attach_name(&self, rows: &[Row]) -> String {
        rows.iter()
            .find(|row| text(row, 0) == "Database name")
            .map(|row| text(row, 1).trim().to_owned())
            .unwrap_or_default()
    }

    fn attach_files(&self, path: &str) -> String {
        format!("DBCC CHECKPRIMARYFILE ({}, 3)", string(path))
    }

    fn read_attach_files(&self, rows: &[Row]) -> Vec<BackupFile> {
        rows.iter()
            .map(|row| BackupFile {
                logical: text(row, 2).trim().to_owned(),
                physical: text(row, 3).trim().to_owned(),
                log: text(row, 0)
                    .parse::<u32>()
                    .is_ok_and(|status| status & 0x40 != 0),
            })
            .collect()
    }

    fn attach(&self, attach: &Attach, quote: Quote) -> Vec<String> {
        let files: Vec<String> = attach
            .files
            .iter()
            .map(|path| format!("(FILENAME = {})", string(path)))
            .collect();
        let how = if attach.rebuild_log {
            "ATTACH_REBUILD_LOG"
        } else {
            "ATTACH"
        };
        vec![format!(
            "CREATE DATABASE {} ON {} FOR {how}",
            name(&attach.database, quote),
            files.join(", ")
        )]
    }
}

#[cfg(test)]
mod tests {
    use crate::Quote;
    use crate::admin::{Admin, Attach, Backup, BackupKind, FileShrink, Restore};
    use crate::mssql::SqlServer;

    #[test]
    fn offline_online_and_shrink() {
        let admin = SqlServer;
        assert_eq!(
            admin.take_offline("Sales DB", true, Quote::Needed),
            ["ALTER DATABASE [Sales DB] SET OFFLINE WITH ROLLBACK IMMEDIATE"]
        );
        assert_eq!(
            admin.take_offline("sales", false, Quote::Needed),
            ["ALTER DATABASE sales SET OFFLINE WITH NO_WAIT"]
        );
        assert_eq!(
            admin.bring_online("sales", Quote::Needed),
            ["ALTER DATABASE sales SET ONLINE"]
        );
        assert_eq!(
            admin.shrink_database("O'Neil", Some(10), &[], Quote::Needed),
            ["DBCC SHRINKDATABASE(N'O''Neil', 10)"]
        );
        assert_eq!(
            admin.shrink_database("sales", None, &[], Quote::Needed),
            ["DBCC SHRINKDATABASE(N'sales', TRUNCATEONLY)"]
        );
        assert_eq!(
            admin.shrink_file("sales_log", FileShrink::Reorganize(64)),
            ["DBCC SHRINKFILE(N'sales_log', 64)"]
        );
        assert_eq!(
            admin.shrink_file("data2", FileShrink::Empty),
            ["DBCC SHRINKFILE(N'data2', EMPTYFILE)"]
        );
    }

    #[test]
    fn backup_and_restore() {
        let admin = SqlServer;
        let backup = Backup {
            database: "sales".into(),
            kind: BackupKind::Differential,
            path: "/backups/sales.bak".into(),
            copy_only: false,
            overwrite: false,
            compress: true,
            checksum: false,
            verify: true,
        };
        let statements = admin.backup(&backup, Quote::Needed);
        assert_eq!(
            statements[0],
            "BACKUP DATABASE sales TO DISK = N'/backups/sales.bak' WITH DIFFERENTIAL, NOINIT, \
             NAME = N'sales-Differential Backup', COMPRESSION, STATS = 10"
        );
        assert!(statements[1].ends_with(
            "RESTORE VERIFYONLY FROM DISK = N'/backups/sales.bak' WITH FILE = @position"
        ));
        let restore = Restore {
            database: "sales_copy".into(),
            path: "/backups/sales.bak".into(),
            position: 2,
            files: vec![
                ("sales".into(), "/data/sales_copy.mdf".into()),
                ("sales_log".into(), "/data/sales_copy_log.ldf".into()),
            ],
            replace: false,
            recovery: true,
            close_connections: true,
        };
        assert_eq!(
            admin.restore(&restore, Quote::Needed),
            [
                "IF DB_ID(N'sales_copy') IS NOT NULL ALTER DATABASE sales_copy SET SINGLE_USER WITH ROLLBACK IMMEDIATE",
                "RESTORE DATABASE sales_copy FROM DISK = N'/backups/sales.bak' WITH FILE = 2, \
                 MOVE N'sales' TO N'/data/sales_copy.mdf', MOVE N'sales_log' TO N'/data/sales_copy_log.ldf', \
                 RECOVERY, STATS = 10",
                "ALTER DATABASE sales_copy SET MULTI_USER",
            ]
        );
        assert_eq!(admin.progress("30 percent processed."), Some(30));
        assert_eq!(
            admin.progress("BACKUP DATABASE successfully processed 450 pages"),
            None
        );
    }

    #[test]
    fn detach_and_attach() {
        let admin = SqlServer;
        assert_eq!(
            admin.detach("Sales DB", true, false, Quote::Needed),
            [
                "ALTER DATABASE [Sales DB] SET SINGLE_USER WITH ROLLBACK IMMEDIATE",
                "ALTER DATABASE [Sales DB] SET MULTI_USER",
                "EXEC master.dbo.sp_detach_db @dbname = N'Sales DB', @skipchecks = 'true'",
            ]
        );
        assert_eq!(
            admin.detach("sales", false, true, Quote::Needed),
            ["EXEC master.dbo.sp_detach_db @dbname = N'sales', @skipchecks = 'false'"]
        );
        let row = |cells: &[&str]| cells.iter().map(|c| Some(c.to_string())).collect();
        assert_eq!(
            admin.read_attach_name(&[
                row(&["Database name", "sales                "]),
                row(&["Collation", "872468488"]),
            ]),
            "sales"
        );
        let files = admin.read_attach_files(&[
            row(&["2", "1", "sales   ", "/data/sales.mdf   "]),
            row(&["66", "2", "sales_log", "/data/sales_log.ldf"]),
        ]);
        assert_eq!(
            (files[0].physical.as_str(), files[0].log, files[1].log),
            ("/data/sales.mdf", false, true)
        );
        let attach = Attach {
            database: "sales copy".into(),
            files: vec!["/moved/sales.mdf".into()],
            rebuild_log: true,
        };
        assert_eq!(
            admin.attach(&attach, Quote::Needed),
            [
                "CREATE DATABASE [sales copy] ON (FILENAME = N'/moved/sales.mdf') FOR ATTACH_REBUILD_LOG"
            ]
        );
    }
}
