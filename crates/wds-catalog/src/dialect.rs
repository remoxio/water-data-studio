//! What differs between the database families WDS browses.

use crate::forms::Forms;
use crate::scripts::Scripts;
use crate::tree::{self, Catalog};
use crate::{Expand, Node, Quote, db2, mssql, mysql, oracle, postgres, sqlite};

/// What statements print to a buffer of the session, read after each.
#[derive(Debug, Clone, Copy)]
pub struct ServerOutput {
    /// Turns the buffer on, and off.
    pub enable: &'static str,
    pub disable: &'static str,
    /// One row: what was printed since, its lines; NULL for nothing.
    pub read: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Postgres,
    SqlServer,
    MySql,
    MariaDb,
    /// MySQL 4.x, which has no information_schema.
    MySql4,
    Oracle,
    Sqlite,
    Db2,
}

impl Dialect {
    pub fn catalog(self) -> &'static dyn Catalog {
        match self {
            Dialect::Postgres => &postgres::Postgres,
            Dialect::SqlServer => &mssql::SqlServer,
            Dialect::MySql => &mysql::MYSQL,
            Dialect::MariaDb => &mysql::MARIADB,
            Dialect::MySql4 => &mysql::MYSQL4,
            Dialect::Oracle => &oracle::Oracle,
            Dialect::Sqlite => &sqlite::Sqlite,
            Dialect::Db2 => &db2::Db2,
        }
    }

    pub fn forms(self) -> &'static dyn Forms {
        match self {
            Dialect::Postgres => &postgres::Postgres,
            Dialect::SqlServer => &mssql::SqlServer,
            Dialect::MySql => &mysql::MYSQL,
            Dialect::MariaDb => &mysql::MARIADB,
            Dialect::MySql4 => &mysql::MYSQL4,
            Dialect::Oracle => &oracle::Oracle,
            Dialect::Sqlite => &sqlite::Sqlite,
            Dialect::Db2 => &db2::Db2,
        }
    }

    pub fn scripts(self) -> &'static dyn Scripts {
        match self {
            Dialect::Postgres => &postgres::Postgres,
            Dialect::SqlServer => &mssql::SqlServer,
            Dialect::MySql => &mysql::MYSQL,
            Dialect::MariaDb => &mysql::MARIADB,
            Dialect::MySql4 => &mysql::MYSQL4,
            Dialect::Oracle => &oracle::Oracle,
            Dialect::Sqlite => &sqlite::Sqlite,
            Dialect::Db2 => &db2::Db2,
        }
    }

    /// Debugging procedures, where WDS can.
    pub fn debugger(self) -> Option<&'static dyn crate::debugger::Debugger> {
        match self {
            Dialect::Postgres => Some(&postgres::Postgres),
            Dialect::SqlServer => Some(&mssql::SqlServer),
            Dialect::MySql => Some(&mysql::MYSQL),
            Dialect::MariaDb => Some(&mysql::MARIADB),
            Dialect::Oracle => Some(&oracle::Oracle),
            Dialect::Sqlite | Dialect::Db2 | Dialect::MySql4 => None,
        }
    }

    /// How the server tells execution plans, where WDS reads them: the
    /// estimated plan, or (`run`) what running the statement did.
    pub fn explain(self, run: bool) -> Option<&'static crate::plan::Explain> {
        match (self, run) {
            (Dialect::Postgres, false) => Some(&postgres::plan::EXPLAIN),
            (Dialect::Postgres, true) => Some(&postgres::plan::ANALYZE),
            (Dialect::SqlServer, false) => Some(&mssql::plan::EXPLAIN),
            (Dialect::SqlServer, true) => Some(&mssql::plan::ANALYZE),
            (Dialect::MySql | Dialect::MariaDb, false) => Some(&mysql::plan::EXPLAIN),
            (Dialect::MySql, true) => Some(&mysql::plan::MYSQL_ANALYZE),
            (Dialect::MariaDb, true) => Some(&mysql::plan::MARIADB_ANALYZE),
            (Dialect::Oracle, false) => Some(&oracle::plan::EXPLAIN),
            (Dialect::Oracle, true) => Some(&oracle::plan::ANALYZE),
            (Dialect::Sqlite, false) => Some(&sqlite::plan::EXPLAIN),
            (Dialect::Db2, false) => Some(&db2::plan::EXPLAIN),
            (Dialect::Sqlite | Dialect::Db2, true) | (Dialect::MySql4, _) => None,
        }
    }

    /// Users and roles, where the Security forms edit them.
    pub fn accounts(self) -> Option<&'static dyn crate::accounts::Accounts> {
        match self {
            Dialect::MySql => Some(&mysql::MYSQL),
            Dialect::MariaDb => Some(&mysql::MARIADB),
            Dialect::Oracle => Some(&oracle::Oracle),
            Dialect::Postgres => Some(&postgres::Postgres),
            Dialect::SqlServer => Some(&mssql::SqlServer),
            Dialect::Db2 => Some(&db2::Db2),
            Dialect::Sqlite | Dialect::MySql4 => None,
        }
    }

    /// Database tasks: offline, shrink, backup and restore.
    pub fn admin(self) -> Option<&'static dyn crate::admin::Admin> {
        match self {
            Dialect::SqlServer => Some(&mssql::SqlServer),
            Dialect::Postgres => Some(&postgres::Postgres),
            Dialect::MySql => Some(&mysql::MYSQL),
            Dialect::MariaDb => Some(&mysql::MARIADB),
            Dialect::Oracle => Some(&oracle::Oracle),
            Dialect::Sqlite => Some(&sqlite::Sqlite),
            _ => None,
        }
    }

    /// The users and roles of a database, where they are its own.
    pub fn database_accounts(self) -> Option<&'static dyn crate::accounts::Accounts> {
        match self {
            Dialect::SqlServer => Some(&mssql::DATABASE_ACCOUNTS),
            _ => None,
        }
    }

    pub fn completion(self) -> crate::completion::Queries {
        match self {
            Dialect::Postgres => postgres::completion::QUERIES,
            Dialect::SqlServer => mssql::completion::queries(),
            Dialect::MySql | Dialect::MariaDb => mysql::completion::queries(),
            Dialect::MySql4 => mysql::completion::legacy_queries(),
            Dialect::Oracle => oracle::completion::QUERIES,
            Dialect::Sqlite => sqlite::completion::queries(),
            Dialect::Db2 => db2::completion::queries(),
        }
    }

    pub fn expand(self, node: &Node) -> Expand {
        tree::expand(self, node)
    }

    /// The node's name as SQL writes it; `None` for nodes without one.
    pub fn sql_name(self, node: &Node, quote: Quote) -> Option<String> {
        tree::sql_name(self, node, quote)
    }

    /// An identifier as SQL writes it.
    pub fn name(self, name: &str, quote: Quote) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::name(name, quote),
            Dialect::SqlServer => mssql::ddl::name(name, quote),
            Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => mysql::ddl::name(name, quote),
            Dialect::Oracle => oracle::ddl::name(name, quote),
            Dialect::Sqlite => sqlite::ddl::name(name, quote),
            Dialect::Db2 => db2::ddl::name(name, quote),
        }
    }

    /// A login or role as SQL writes it.
    pub fn account(self, name: &str, quote: Quote) -> String {
        match self {
            Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => mysql::ddl::account(name),
            _ => self.name(name, quote),
        }
    }

    /// Whether databases hold schemas; MySQL's databases are schemas.
    pub fn has_schemas(self) -> bool {
        self.layout() != tree::Layout::DatabaseIsSchema
    }

    pub fn layout(self) -> tree::Layout {
        self.catalog().layout()
    }

    /// The node listing a database's schemas, to reload when they change.
    pub fn schemas_node(self, db: &str) -> Node {
        match self.layout() {
            tree::Layout::Folders | tree::Layout::Service => Node::Folder {
                db: db.to_owned(),
                schema: self.completion().default_schema.to_owned(),
                folder: crate::Folder::Schemas,
            },
            _ => Node::Database { db: db.to_owned() },
        }
    }

    /// The node's text in the tree.
    pub fn label(self, node: &Node) -> String {
        tree::label(self, node)
    }

    /// One row: the server's description of itself. No parameters.
    pub fn version(self) -> &'static str {
        match self {
            Dialect::Postgres => postgres::VERSION,
            Dialect::SqlServer => mssql::VERSION,
            Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => mysql::VERSION,
            Dialect::Oracle => oracle::VERSION,
            Dialect::Sqlite => sqlite::VERSION,
            Dialect::Db2 => db2::VERSION,
        }
    }

    /// Data Compare's tables and views: (schema, name), run in the database.
    pub fn data_tables(self) -> &'static str {
        match self {
            Dialect::Postgres => postgres::DATA_TABLES,
            Dialect::SqlServer => mssql::DATA_TABLES,
            Dialect::MySql | Dialect::MariaDb => mysql::DATA_TABLES,
            Dialect::MySql4 => mysql::legacy::DATA_TABLES,
            Dialect::Oracle => oracle::DATA_TABLES,
            Dialect::Sqlite => sqlite::DATA_TABLES,
            Dialect::Db2 => db2::DATA_TABLES,
        }
    }

    /// A table's columns for Data Compare: (name, type, its place in the
    /// primary key, '1' when generated, '1' when read as hexadecimal). Takes
    /// the schema and the table.
    pub fn data_columns(self) -> &'static str {
        match self {
            Dialect::Postgres => postgres::DATA_COLUMNS,
            Dialect::SqlServer => mssql::DATA_COLUMNS,
            Dialect::MySql | Dialect::MariaDb => mysql::DATA_COLUMNS,
            Dialect::MySql4 => mysql::legacy::DATA_COLUMNS,
            Dialect::Oracle => oracle::DATA_COLUMNS,
            Dialect::Sqlite => sqlite::DATA_COLUMNS,
            Dialect::Db2 => db2::DATA_COLUMNS,
        }
    }

    /// A column as Data Compare reads it.
    pub fn data_column(self, column: &str, hex: bool, quote: Quote) -> String {
        let name = self.name(column, quote);
        match (hex, self) {
            (false, _) => name,
            (true, Dialect::Oracle) => format!("rawtohex({name}) {name}"),
            (true, _) => format!("hex({name}) as {name}"),
        }
    }

    /// `schema.table` as SQL writes it; MySQL's schema is the database.
    pub fn qualified(self, schema: &str, table: &str, quote: Quote) -> String {
        match schema.is_empty() {
            true => self.name(table, quote),
            false => format!("{}.{}", self.name(schema, quote), self.name(table, quote)),
        }
    }

    /// A table's rows; `schema` is left out when `None`.
    pub fn select_all(self, schema: Option<&str>, table: &str, quote: Quote) -> String {
        let table = match schema {
            Some(schema) => self.qualified(schema, table, quote),
            None => self.name(table, quote),
        };
        format!("SELECT * FROM {table}")
    }

    pub fn create_schema(self, schema: &str, quote: Quote) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::create_schema(schema, quote),
            Dialect::SqlServer => mssql::ddl::create_schema(schema, quote),
            Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => {
                mysql::ddl::create_database(schema, quote)
            }
            Dialect::Oracle => oracle::ddl::create_schema(schema, quote),
            Dialect::Sqlite => sqlite::ddl::create_schema(schema, quote),
            Dialect::Db2 => db2::ddl::create_schema(schema, quote),
        }
    }

    pub fn drop_schema(self, schema: &str, quote: Quote) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::drop_schema(schema, quote),
            Dialect::SqlServer => mssql::ddl::drop_schema(schema, quote),
            Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => {
                mysql::ddl::drop_database(schema, quote)
            }
            Dialect::Oracle => oracle::ddl::drop_schema(schema, quote),
            Dialect::Sqlite => sqlite::ddl::drop_schema(schema, quote),
            Dialect::Db2 => db2::ddl::drop_schema(schema, quote),
        }
    }

    pub fn drop_database(self, database: &str, quote: Quote) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::drop_database(database, quote),
            Dialect::SqlServer => mssql::ddl::drop_database(database, quote),
            Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => {
                mysql::ddl::drop_database(database, quote)
            }
            Dialect::Oracle => oracle::ddl::drop_database(database, quote),
            Dialect::Sqlite => sqlite::ddl::drop_schema(database, quote),
            Dialect::Db2 => db2::ddl::drop_database(database, quote),
        }
    }

    /// Oracle's DBMS_OUTPUT; the others send what is printed as warnings.
    pub fn server_output(self) -> Option<ServerOutput> {
        match self {
            Dialect::Oracle => Some(ServerOutput {
                enable: oracle::SERVER_OUTPUT_ON,
                disable: oracle::SERVER_OUTPUT_OFF,
                read: oracle::SERVER_OUTPUT,
            }),
            _ => None,
        }
    }

    /// What reads the database the connection is in, which `USE` moves it
    /// from; none where there is no `USE`.
    pub fn current_database(self) -> Option<&'static str> {
        match self {
            Dialect::SqlServer => Some("SELECT DB_NAME()"),
            Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => Some("SELECT DATABASE()"),
            _ => None,
        }
    }

    /// The statements of a batch, each run on its own: Oracle and Db2 run
    /// one at a time, SQL without its `;`, and SQLite's driver and MySQL 4.x
    /// only the first.
    pub fn statements(self, batch: &str) -> Vec<String> {
        match self {
            Dialect::Oracle => oracle::ddl::statements(batch),
            Dialect::Db2 => db2::ddl::statements(batch),
            Dialect::Sqlite => sqlite::ddl::statements(batch),
            Dialect::MySql4 => {
                crate::sql_edit::statements(batch, crate::sql_edit::Syntax::of(Some(self)))
            }
            _ => vec![batch.to_owned()],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_all_rows() {
        assert_eq!(
            Dialect::SqlServer.select_all(Some("hydro"), "Order", Quote::Needed),
            "SELECT * FROM hydro.[Order]"
        );
        assert_eq!(
            Dialect::Postgres.select_all(None, "Alerts", Quote::Needed),
            "SELECT * FROM \"Alerts\""
        );
        assert_eq!(
            Dialect::MySql.select_all(Some("waterdata"), "alerts", Quote::Always),
            "SELECT * FROM `waterdata`.`alerts`"
        );
    }
}
