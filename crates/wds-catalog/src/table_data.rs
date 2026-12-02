//! A table's rows a page at a time, as its data tab reads them: filtered
//! and sorted as typed, else in the order of its primary key; and the
//! statements that change them.

use crate::data_compare::{ValueKind, literal};
use crate::sql_edit::{Syntax, statements, top_level};
use crate::{Dialect, Quote, Row};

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

/// A column's value: its name, `java.sql.Types` code, and the value as
/// read or typed.
pub type Cell<'a> = (&'a str, i32, Option<&'a str>);

/// A change to a table's rows, which finds a row by its key's values as
/// read.
pub enum RowChange<'a> {
    /// A new row with these values; the other columns take their defaults.
    Insert(Vec<Cell<'a>>),
    Update {
        key: Vec<Cell<'a>>,
        set: Vec<Cell<'a>>,
    },
    Delete {
        key: Vec<Cell<'a>>,
    },
}

/// Where a result's column comes from: its schema, table and column; none
/// for an expression's.
pub type ColumnSource = Option<(String, String, String)>;

/// The sources of a result's columns from what [`Dialect::describe_result`]
/// read, `names` its columns: the columns shown, in order.
pub fn described_sources(names: &[String], rows: &[Row]) -> Vec<ColumnSource> {
    let at = |name: &str| names.iter().position(|n| n.eq_ignore_ascii_case(name));
    let (Some(hidden), Some(schema), Some(table), Some(column)) = (
        at("is_hidden"),
        at("source_schema"),
        at("source_table"),
        at("source_column"),
    ) else {
        return Vec::new();
    };
    let text = |row: &Row, ix: usize| row.get(ix).cloned().flatten();
    rows.iter()
        .filter(|row| !matches!(text(row, hidden).as_deref(), Some("1" | "true")))
        .map(|row| Some((text(row, schema)?, text(row, table)?, text(row, column)?)))
        .collect()
}

impl Dialect {
    /// What asks the server where the columns of `sql`'s first result come
    /// from, where the driver does not tell: SQL Server's.
    pub fn describe_result(self, sql: &str) -> Option<String> {
        match self {
            Dialect::SqlServer => Some(format!(
                "EXEC sp_describe_first_result_set @tsql = N'{}', @params = NULL, \
                 @browse_information_mode = 1",
                sql.replace('\'', "''")
            )),
            _ => None,
        }
    }

    /// The statement that makes `change`.
    pub fn row_change(self, schema: &str, table: &str, change: &RowChange, quote: Quote) -> String {
        let table = self.qualified(schema, table, quote);
        let name = |(name, ..): &Cell| self.name(name, quote);
        let value = |(_, sql_type, value): &Cell| match value {
            Some(value) => self.value_literal(value, *sql_type),
            None => "NULL".to_owned(),
        };
        let condition = |key: &[Cell]| {
            key.iter()
                .map(|cell| match cell.2 {
                    None => format!("{} IS NULL", name(cell)),
                    Some(_) => format!("{} = {}", name(cell), value(cell)),
                })
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        match change {
            RowChange::Insert(cells) => {
                let names: Vec<String> = cells.iter().map(name).collect();
                let values: Vec<String> = cells.iter().map(value).collect();
                format!(
                    "INSERT INTO {table} ({}) VALUES ({})",
                    names.join(", "),
                    values.join(", ")
                )
            }
            RowChange::Update { key, set } => {
                let set: Vec<String> = set
                    .iter()
                    .map(|cell| format!("{} = {}", name(cell), value(cell)))
                    .collect();
                format!(
                    "UPDATE {table} SET {} WHERE {}",
                    set.join(", "),
                    condition(key)
                )
            }
            RowChange::Delete { key } => format!("DELETE FROM {table} WHERE {}", condition(key)),
        }
    }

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
            Dialect::Postgres
            | Dialect::MySql
            | Dialect::MariaDb
            | Dialect::MySql4
            | Dialect::Sqlite => {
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
        // 4.x has no subqueries.
        match self {
            Dialect::MySql4 => rows.replacen("SELECT *", "SELECT COUNT(*)", 1),
            _ => format!("SELECT COUNT(*) FROM ({rows}) counted"),
        }
    }

    /// Counts the rows `query` gives, `columns` to a row: in front of
    /// the count stays its WITH, and SQL Server's subquery loses an ORDER
    /// BY it does not allow there. Its columns are named again, as a
    /// subquery's must be unique and named; Oracle and SQLite need not.
    /// `None` for a query with no SELECT, and on MySQL 4.x, which has no
    /// subqueries.
    pub fn query_count(self, query: &str, columns: usize) -> Option<String> {
        if self == Dialect::MySql4 {
            return None;
        }
        let syntax = Syntax::of(Some(self));
        let query = statements(query, syntax).into_iter().next()?;
        let top = top_level(&query, syntax);
        let main = *top.selects.first()?;
        let end = match top.order {
            Some(order) if self == Dialect::SqlServer && !top.limited => order,
            _ => query.len(),
        };
        let names = match self {
            Dialect::Oracle | Dialect::Sqlite => String::new(),
            _ => {
                let names: Vec<String> = (1..=columns).map(|n| format!("c{n}")).collect();
                format!(" ({})", names.join(", "))
            }
        };
        // A line comment at its end would take the closing parenthesis.
        Some(format!(
            "{}SELECT COUNT(*) FROM ({}\n) wds_count{names}",
            &query[..main],
            query[main..end].trim_end()
        ))
    }

    /// A value, as read, to compare a column of `sql_type` with: Oracle's
    /// dates and times as typed literals, which need no session format;
    /// binary values without their `0x`.
    /// A typed truth value other than true or false is left to the server
    /// to refuse.
    pub fn value_literal(self, value: &str, sql_type: i32) -> String {
        let kind = ValueKind::of_sql_type(sql_type);
        let truth = matches!(
            value.to_ascii_lowercase().as_str(),
            "t" | "true" | "1" | "y" | "yes" | "f" | "false" | "0" | "n" | "no"
        );
        match (self, sql_type, kind) {
            (Dialect::Oracle, 91 | 93, _) => format!("TIMESTAMP '{}'", value.replace('\'', "''")),
            (_, _, ValueKind::Boolean) if !truth => literal(Some(value), ValueKind::Text, self),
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
    fn counts_queries() {
        let count = |dialect: Dialect, query: &str| dialect.query_count(query, 2).unwrap();
        assert_eq!(
            count(Dialect::Postgres, "select a, a from t; -- two"),
            "SELECT COUNT(*) FROM (select a, a from t\n) wds_count (c1, c2)"
        );
        assert_eq!(
            count(Dialect::SqlServer, "select a, b from t order by a"),
            "SELECT COUNT(*) FROM (select a, b from t\n) wds_count (c1, c2)"
        );
        assert_eq!(
            count(
                Dialect::SqlServer,
                "select top 5 a, b from t order by a -- last"
            ),
            "SELECT COUNT(*) FROM (select top 5 a, b from t order by a -- last\n) wds_count (c1, c2)"
        );
        assert_eq!(
            count(
                Dialect::SqlServer,
                "with c as (select a, row_number() over (order by a) b from t) select * from c order by b"
            ),
            "with c as (select a, row_number() over (order by a) b from t) \
             SELECT COUNT(*) FROM (select * from c\n) wds_count (c1, c2)"
        );
        assert_eq!(
            count(Dialect::Oracle, "select a, a from t order by a"),
            "SELECT COUNT(*) FROM (select a, a from t order by a\n) wds_count"
        );
        assert_eq!(Dialect::Postgres.query_count("values (1)", 1), None);
    }

    #[test]
    fn describes_sources() {
        let names: Vec<String> = [
            "is_hidden",
            "name",
            "source_schema",
            "source_table",
            "source_column",
        ]
        .map(String::from)
        .into();
        let row = |values: [Option<&str>; 5]| values.map(|v| v.map(String::from)).to_vec();
        let rows = [
            row([Some("0"), Some("id"), Some("dbo"), Some("t"), Some("id")]),
            row([Some("0"), Some("two"), None, None, None]),
            row([
                Some("1"),
                Some("part"),
                Some("dbo"),
                Some("t"),
                Some("part"),
            ]),
        ];
        assert_eq!(
            super::described_sources(&names, &rows),
            [Some(("dbo".into(), "t".into(), "id".into())), None]
        );
        assert_eq!(
            Dialect::SqlServer.describe_result("select 'a'").unwrap(),
            "EXEC sp_describe_first_result_set @tsql = N'select ''a''', @params = NULL, \
             @browse_information_mode = 1"
        );
    }

    #[test]
    fn changes_rows() {
        use super::RowChange;
        let key = vec![
            ("id", 4, Some("7")),
            ("taken", 93, Some("2026-10-27 08:00:00")),
        ];
        let q = Quote::Needed;
        assert_eq!(
            Dialect::Oracle.row_change(
                "hydro",
                "Stations",
                &RowChange::Update {
                    key: key.clone(),
                    set: vec![("name", 12, Some("it's")), ("level", 3, None)],
                },
                q
            ),
            "UPDATE \"hydro\".\"Stations\" SET \"name\" = 'it''s', \"level\" = NULL \
             WHERE \"id\" = 7 AND \"taken\" = TIMESTAMP '2026-10-27 08:00:00'"
        );
        assert_eq!(
            Dialect::SqlServer.row_change(
                "dbo",
                "t",
                &RowChange::Delete {
                    key: vec![("id", 4, Some("7")), ("part", 12, None)]
                },
                q
            ),
            "DELETE FROM dbo.t WHERE id = 7 AND part IS NULL"
        );
        assert_eq!(
            Dialect::Postgres.row_change(
                "public",
                "t",
                &RowChange::Insert(vec![("ok", -7, Some("true")), ("note", 12, Some(""))]),
                q
            ),
            "INSERT INTO public.t (ok, note) VALUES (TRUE, '')"
        );
        assert_eq!(Dialect::Postgres.value_literal("maybe", 16), "'maybe'");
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
        assert_eq!(Dialect::MySql4.value_literal("1", -7), "1");
        assert_eq!(
            Dialect::MySql4.table_count("db", "t", "a > 1", Quote::Needed),
            "SELECT COUNT(*) FROM db.t\nWHERE a > 1\n"
        );
        assert_eq!(
            Dialect::Sqlite.table_count("main", "t", " a > 2 ", q),
            "SELECT COUNT(*) FROM (SELECT * FROM main.t\nWHERE a > 2\n) counted"
        );
    }
}
