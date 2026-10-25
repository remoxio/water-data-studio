//! MySQL's and MariaDB's database tasks: mysqldump and mariadb-dump back a
//! database up, and their clients restore it.

use super::MySql;
use crate::admin::{Admin, Client, Files, Tasks};

const EXISTS: &str = "select 1 from information_schema.schemata where schema_name = ?";

impl Admin for MySql {
    fn tasks(&self) -> Tasks {
        Tasks {
            backup: true,
            restore: true,
            ..Tasks::default()
        }
    }

    fn backup_files(&self) -> Files {
        Files::Local
    }

    fn client(&self) -> Option<Client> {
        Some(match self.maria {
            true => Client::MariaDb,
            false => Client::MySql,
        })
    }

    fn exists(&self) -> &'static str {
        EXISTS
    }
}
