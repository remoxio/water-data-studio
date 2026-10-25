//! MySQL's and MariaDB's database tasks: OPTIMIZE TABLE rebuilds each
//! table, giving its free space back; mysqldump and mariadb-dump back a
//! database up, and their clients restore it.

use super::MySql;
use super::ddl::qualified;
use crate::Quote;
use crate::Row;
use crate::admin::{Admin, Client, DatabaseFile, Files, Tasks, text};

const EXISTS: &str = "select 1 from information_schema.schemata where schema_name = ?";

/// The database's tables, as its files; their free space is an estimate.
const TABLES: &str = "\
select table_name, 'DATA', coalesce(engine, ''),
round((coalesce(data_length, 0) + coalesce(index_length, 0) + coalesce(data_free, 0)) / 1048576, 2),
round((coalesce(data_length, 0) + coalesce(index_length, 0)) / 1048576, 2), ''
from information_schema.tables
where table_schema = database() and table_type in ('BASE TABLE', 'SYSTEM VERSIONED')
order by table_name";

/// MySQL caches the sizes for a day unless told otherwise.
const MYSQL_TABLES: &str = "\
select /*+ SET_VAR(information_schema_stats_expiry = 0) */ table_name, 'DATA', coalesce(engine, ''),
round((coalesce(data_length, 0) + coalesce(index_length, 0) + coalesce(data_free, 0)) / 1048576, 2),
round((coalesce(data_length, 0) + coalesce(index_length, 0)) / 1048576, 2), ''
from information_schema.tables
where table_schema = database() and table_type in ('BASE TABLE', 'SYSTEM VERSIONED')
order by table_name";

impl Admin for MySql {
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

    fn client(&self) -> Option<Client> {
        Some(match self.maria {
            true => Client::MariaDb,
            false => Client::MySql,
        })
    }

    fn exists(&self) -> &'static str {
        EXISTS
    }

    fn files(&self) -> &'static str {
        match self.maria {
            true => TABLES,
            false => MYSQL_TABLES,
        }
    }

    fn shrink_database(
        &self,
        database: &str,
        _: Option<u8>,
        files: &[DatabaseFile],
        quote: Quote,
    ) -> Vec<String> {
        files
            .iter()
            .map(|table| format!("OPTIMIZE TABLE {}", qualified(database, &table.name, quote)))
            .collect()
    }

    fn stepped(&self) -> bool {
        true
    }

    /// OPTIMIZE TABLE's rows: table, operation, message type, message.
    fn failed(&self, rows: &[Row]) -> Option<String> {
        let failed: Vec<String> = rows
            .iter()
            .filter(|row| text(row, 2).eq_ignore_ascii_case("error"))
            .map(|row| format!("{}: {}", text(row, 0), text(row, 3)))
            .collect();
        (!failed.is_empty()).then(|| failed.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use crate::Quote;
    use crate::admin::{Admin, DatabaseFile};
    use crate::mysql::MYSQL;

    #[test]
    fn optimize_each_table() {
        let table = |name: &str| DatabaseFile {
            name: name.into(),
            log: false,
            filegroup: "InnoDB".into(),
            megabytes: 1.,
            used_megabytes: 1.,
            path: String::new(),
        };
        assert_eq!(
            MYSQL.shrink_database(
                "shop",
                None,
                &[table("orders"), table("order")],
                Quote::Needed
            ),
            ["OPTIMIZE TABLE shop.orders", "OPTIMIZE TABLE shop.`order`"]
        );
        let row = |cells: &[&str]| cells.iter().map(|c| Some(c.to_string())).collect();
        assert_eq!(
            MYSQL.failed(&[
                row(&[
                    "shop.orders",
                    "optimize",
                    "note",
                    "doing recreate + analyze instead"
                ]),
                row(&["shop.orders", "optimize", "status", "OK"]),
            ]),
            None
        );
        assert_eq!(
            MYSQL.failed(&[
                row(&[
                    "shop.gone",
                    "optimize",
                    "Error",
                    "Table 'shop.gone' doesn't exist"
                ]),
                row(&["shop.gone", "optimize", "status", "Operation failed"]),
            ]),
            Some("shop.gone: Table 'shop.gone' doesn't exist".into())
        );
    }
}
