//! What differs between the database families WDS browses.

use crate::forms::Forms;
use crate::scripts::Scripts;
use crate::tree::{self, Catalog};
use crate::{Expand, Node, Quote, mssql, postgres};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Postgres,
    SqlServer,
}

impl Dialect {
    pub fn catalog(self) -> &'static dyn Catalog {
        match self {
            Dialect::Postgres => &postgres::Postgres,
            Dialect::SqlServer => &mssql::SqlServer,
        }
    }

    pub fn forms(self) -> &'static dyn Forms {
        match self {
            Dialect::Postgres => &postgres::Postgres,
            Dialect::SqlServer => &mssql::SqlServer,
        }
    }

    pub fn scripts(self) -> &'static dyn Scripts {
        match self {
            Dialect::Postgres => &postgres::Postgres,
            Dialect::SqlServer => &mssql::SqlServer,
        }
    }

    pub fn completion(self) -> crate::completion::Queries {
        match self {
            Dialect::Postgres => postgres::completion::QUERIES,
            Dialect::SqlServer => mssql::completion::queries(),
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
        }
    }

    /// One row: the server's description of itself. No parameters.
    pub fn version(self) -> &'static str {
        match self {
            Dialect::Postgres => postgres::VERSION,
            Dialect::SqlServer => mssql::VERSION,
        }
    }

    /// The first `rows` rows of a table; `schema` is left out when `None`.
    pub fn select_top(
        self,
        schema: Option<&str>,
        table: &str,
        rows: usize,
        quote: Quote,
    ) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::select_top(schema, table, rows, quote),
            Dialect::SqlServer => mssql::ddl::select_top(schema, table, rows, quote),
        }
    }

    pub fn create_schema(self, schema: &str, quote: Quote) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::create_schema(schema, quote),
            Dialect::SqlServer => mssql::ddl::create_schema(schema, quote),
        }
    }

    pub fn drop_schema(self, schema: &str, quote: Quote) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::drop_schema(schema, quote),
            Dialect::SqlServer => mssql::ddl::drop_schema(schema, quote),
        }
    }

    pub fn drop_database(self, database: &str, quote: Quote) -> String {
        match self {
            Dialect::Postgres => postgres::ddl::drop_database(database, quote),
            Dialect::SqlServer => mssql::ddl::drop_database(database, quote),
        }
    }
}
