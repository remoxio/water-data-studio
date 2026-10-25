//! SQLite's database tasks: VACUUM gives free pages back, and VACUUM INTO
//! backs a database up into a file of this computer, which the driver's
//! RESTORE reads back.

use super::Sqlite;
use super::ddl::name;
use crate::Quote;
use crate::admin::{Admin, Backup, DatabaseFile, Files, Restore, Tasks, literal};

impl Admin for Sqlite {
    fn tasks(&self) -> Tasks {
        Tasks {
            shrink_database: true,
            backup: true,
            restore: true,
            ..Tasks::default()
        }
    }

    fn backup_files(&self) -> Files {
        Files::Local
    }

    fn shrink_database(
        &self,
        database: &str,
        _: Option<u8>,
        _: &[DatabaseFile],
        quote: Quote,
    ) -> Vec<String> {
        vec![format!("VACUUM {}", name(database, quote))]
    }

    fn backup(&self, backup: &Backup, quote: Quote) -> Vec<String> {
        vec![format!(
            "VACUUM {} INTO {}",
            name(&backup.database, quote),
            literal(&backup.path)
        )]
    }

    /// The driver's own command, which the update path takes.
    fn restore(&self, restore: &Restore, quote: Quote) -> Vec<String> {
        vec![format!(
            "restore {} from {}",
            name(&restore.database, quote),
            command_path(&restore.path)
        )]
    }
}

/// The driver's commands take a path in quotes that do not double: single
/// ones, or double ones where the path has a single one.
fn command_path(path: &str) -> String {
    match path.contains('\'') {
        true => format!("\"{path}\""),
        false => format!("'{path}'"),
    }
}

#[cfg(test)]
mod tests {
    use crate::Quote;
    use crate::admin::{Admin, Backup, BackupKind};
    use crate::sqlite::Sqlite;

    #[test]
    fn vacuum_into_a_file() {
        let backup = Backup {
            database: "main".into(),
            kind: BackupKind::Full,
            path: "/home/me/it's.db".into(),
            copy_only: false,
            overwrite: true,
            compress: false,
            checksum: false,
            verify: false,
        };
        assert_eq!(
            Sqlite.backup(&backup, Quote::Needed),
            ["VACUUM main INTO '/home/me/it''s.db'"]
        );
        assert_eq!(
            Sqlite.shrink_database("main", None, &[], Quote::Needed),
            ["VACUUM main"]
        );
        assert_eq!(super::command_path("/a b/c.db"), "'/a b/c.db'");
        assert_eq!(super::command_path("/it's.db"), "\"/it's.db\"");
    }
}
