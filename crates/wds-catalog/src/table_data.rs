//! A table's rows a page at a time, as its data tab reads them: filtered
//! and sorted as typed, else in the order of its primary key.

use crate::data_compare::{ValueKind, literal};
use crate::{Dialect, Quote};

/// One page of a table's rows.
pub struct Page<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    /// What follows WHERE, as typed; empty for every row.
    pub filter: &'a str,
    /// What follows ORDER BY, as typed; empty for the key's order.
    pub order: &'a str,
    pub key: &'a [String],
    pub offset: usize,
    pub rows: usize,
}

impl Dialect {
    /// The SELECT of a page. Typed text ends its line, so a comment in it
    /// does not take what follows.
    pub fn table_page(self, page: &Page, quote: Quote) -> String {
        let mut sql = self.table_rows(page.schema, page.table, page.filter, quote);
        let order = match page.order.trim() {
            "" => page
                .key
                .iter()
                .map(|column| self.name(column, quote))
                .collect::<Vec<_>>()
                .join(", "),
            typed => typed.to_owned(),
        };
        let (rows, offset) = (page.rows, page.offset);
        match self {
            // OFFSET needs an order.
            Dialect::SqlServer => {
                let order = if order.is_empty() {
                    "(SELECT NULL)"
                } else {
                    &order
                };
                sql.push_str(&format!(
                    "ORDER BY {order}\nOFFSET {offset} ROWS FETCH NEXT {rows} ROWS ONLY"
                ));
            }
            Dialect::Oracle | Dialect::Db2 => {
                if !order.is_empty() {
                    sql.push_str(&format!("ORDER BY {order}\n"));
                }
                sql.push_str(&match offset {
                    0 => format!("FETCH FIRST {rows} ROWS ONLY"),
                    _ => format!("OFFSET {offset} ROWS FETCH NEXT {rows} ROWS ONLY"),
                });
            }
            Dialect::Postgres | Dialect::MySql | Dialect::MariaDb | Dialect::Sqlite => {
                if !order.is_empty() {
                    sql.push_str(&format!("ORDER BY {order}\n"));
                }
                sql.push_str(&format!("LIMIT {rows}"));
                if offset > 0 {
                    sql.push_str(&format!(" OFFSET {offset}"));
                }
            }
        }
        sql
    }

    /// How many rows the filter lets through.
    pub fn table_count(self, schema: &str, table: &str, filter: &str, quote: Quote) -> String {
        let rows = self.table_rows(schema, table, filter, quote);
        format!("SELECT COUNT(*) FROM ({rows}) counted")
    }

    /// A value, as read, to compare a column of `sql_type` with: Oracle's
    /// dates and times as typed literals, which need no session format;
    /// binary values without their `0x`.
    pub fn value_literal(self, value: &str, sql_type: i32) -> String {
        let kind = ValueKind::of_sql_type(sql_type);
        match (self, sql_type, kind) {
            (Dialect::Oracle, 91 | 93, _) => format!("TIMESTAMP '{}'", value.replace('\'', "''")),
            (_, _, ValueKind::Binary) => literal(Some(value.trim_start_matches("0x")), kind, self),
            _ => literal(Some(value), kind, self),
        }
    }

    fn table_rows(self, schema: &str, table: &str, filter: &str, quote: Quote) -> String {
        let mut sql = format!("SELECT * FROM {}\n", self.qualified(schema, table, quote));
        if !filter.trim().is_empty() {
            sql.push_str(&format!("WHERE {}\n", filter.trim()));
        }
        sql
    }
}

#[cfg(test)]
mod tests {
    use super::Page;
    use crate::{Dialect, Quote};

    fn page<'a>(filter: &'a str, order: &'a str, key: &'a [String], offset: usize) -> Page<'a> {
        Page {
            schema: "hydro",
            table: "Stations",
            filter,
            order,
            key,
            offset,
            rows: 501,
        }
    }

    #[test]
    fn pages_in_each_dialect() {
        let key = ["id".to_owned(), "part".to_owned()];
        let q = Quote::Needed;
        assert_eq!(
            Dialect::Postgres.table_page(&page("", "", &key, 0), q),
            "SELECT * FROM hydro.\"Stations\"\nORDER BY id, part\nLIMIT 501"
        );
        assert_eq!(
            Dialect::MySql.table_page(&page("a = 1 -- note", "b desc", &key, 500), q),
            "SELECT * FROM hydro.Stations\nWHERE a = 1 -- note\nORDER BY b desc\nLIMIT 501 OFFSET 500"
        );
        assert_eq!(
            Dialect::SqlServer.table_page(&page("", "", &[], 1000), q),
            "SELECT * FROM hydro.Stations\nORDER BY (SELECT NULL)\nOFFSET 1000 ROWS FETCH NEXT 501 ROWS ONLY"
        );
        assert_eq!(
            Dialect::Oracle.table_page(&page("", "", &[], 0), q),
            "SELECT * FROM \"hydro\".\"Stations\"\nFETCH FIRST 501 ROWS ONLY"
        );
        assert_eq!(
            Dialect::Db2.table_page(&page("x is null", "", &key, 501), q),
            "SELECT * FROM \"hydro\".\"Stations\"\nWHERE x is null\nORDER BY \"id\", \"part\"\nOFFSET 501 ROWS FETCH NEXT 501 ROWS ONLY"
        );
        assert_eq!(
            Dialect::Oracle.value_literal("2026-10-26 10:00:00", 93),
            "TIMESTAMP '2026-10-26 10:00:00'"
        );
        assert_eq!(Dialect::Postgres.value_literal("it's", 12), "'it''s'");
        assert_eq!(Dialect::MySql.value_literal("12.5", 3), "12.5");
        assert_eq!(
            Dialect::Sqlite.table_count("main", "t", " a > 2 ", q),
            "SELECT COUNT(*) FROM (SELECT * FROM main.t\nWHERE a > 2\n) counted"
        );
    }
}
