//! Export Data's SQL: a table's rows as INSERT statements that load them
//! into a table like it.

use crate::data_compare::{DataColumn, literal};
use crate::{Dialect, Quote, Row};

/// The most rows SQL Server takes in one VALUES list.
const MOST_ROWS: usize = 1000;

/// How many rows one INSERT takes: Oracle's take one.
pub fn rows_per_insert(dialect: Dialect, wanted: usize) -> usize {
    match dialect {
        Dialect::Oracle => 1,
        _ => wanted.clamp(1, MOST_ROWS),
    }
}

/// What starts a transaction, and what ends it; Oracle's and Db2's start
/// on their own.
pub fn transaction(dialect: Dialect) -> (Option<&'static str>, &'static str) {
    match dialect {
        Dialect::Postgres | Dialect::Sqlite => (Some("BEGIN"), "COMMIT"),
        Dialect::SqlServer => (Some("BEGIN TRANSACTION"), "COMMIT TRANSACTION"),
        Dialect::MySql | Dialect::MariaDb | Dialect::MySql4 => {
            (Some("START TRANSACTION"), "COMMIT")
        }
        Dialect::Oracle | Dialect::Db2 => (None, "COMMIT"),
    }
}

/// What goes before and after a table's INSERTs so its identity column
/// takes the values given: SQL Server's IDENTITY_INSERT.
pub fn identity_around(
    dialect: Dialect,
    table: &str,
    columns: &[DataColumn],
) -> Option<(String, String)> {
    let identity = columns.iter().any(|c| c.identity && !c.generated);
    (identity && dialect == Dialect::SqlServer).then(|| {
        (
            format!("SET IDENTITY_INSERT {table} ON"),
            format!("SET IDENTITY_INSERT {table} OFF"),
        )
    })
}

/// The INSERTs of `rows` into `table`, as SQL names it, `per_insert` rows
/// each. Generated columns are left out; identity columns keep their
/// values.
pub fn inserts(
    dialect: Dialect,
    table: &str,
    columns: &[DataColumn],
    rows: &[Row],
    per_insert: usize,
    quote: Quote,
) -> Vec<String> {
    let written: Vec<usize> = (0..columns.len())
        .filter(|&c| !columns[c].generated)
        .collect();
    let names: Vec<String> = written
        .iter()
        .map(|&c| dialect.name(&columns[c].name, quote))
        .collect();
    let overriding = match dialect {
        Dialect::Postgres if written.iter().any(|&c| columns[c].identity) => {
            " OVERRIDING SYSTEM VALUE"
        }
        _ => "",
    };
    let head = format!("INSERT INTO {table} ({}){overriding}", names.join(", "));
    let values = |row: &Row| {
        let values: Vec<String> = written
            .iter()
            .map(|&c| {
                let value = row.get(c).and_then(|v| v.as_deref());
                literal(value, columns[c].kind, dialect)
            })
            .collect();
        format!("({})", values.join(", "))
    };
    rows.chunks(rows_per_insert(dialect, per_insert))
        .map(|chunk| match chunk {
            [row] => format!("{head} VALUES {}", values(row)),
            rows => {
                let lines: Vec<String> = rows
                    .iter()
                    .map(|row| format!("  {}", values(row)))
                    .collect();
                format!("{head} VALUES\n{}", lines.join(",\n"))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_compare::ValueKind;

    fn column(name: &str, kind: ValueKind) -> DataColumn {
        DataColumn {
            name: name.into(),
            kind,
            identity: false,
            generated: false,
        }
    }

    fn columns() -> Vec<DataColumn> {
        vec![
            DataColumn {
                identity: true,
                ..column("river_id", ValueKind::Number)
            },
            column("name", ValueKind::Text),
            DataColumn {
                generated: true,
                ..column("length_m", ValueKind::Number)
            },
            column("navigable", ValueKind::Boolean),
        ]
    }

    fn rows() -> Vec<Row> {
        vec![
            vec![
                Some("1".into()),
                Some("Duna".into()),
                Some("2850000".into()),
                Some("t".into()),
            ],
            vec![Some("2".into()), Some("Tisza's".into()), None, None],
        ]
    }

    #[test]
    fn a_row_an_insert() {
        let sql = inserts(
            Dialect::Postgres,
            "hydro.rivers",
            &columns(),
            &rows(),
            1,
            Quote::Needed,
        );
        assert_eq!(
            sql,
            [
                "INSERT INTO hydro.rivers (river_id, name, navigable) OVERRIDING SYSTEM VALUE \
                 VALUES (1, 'Duna', TRUE)",
                "INSERT INTO hydro.rivers (river_id, name, navigable) OVERRIDING SYSTEM VALUE \
                 VALUES (2, 'Tisza''s', NULL)",
            ]
        );
        assert_eq!(
            identity_around(Dialect::Postgres, "hydro.rivers", &columns()),
            None
        );
    }

    #[test]
    fn several_rows_an_insert_where_the_dialect_takes_them() {
        let sql = inserts(
            Dialect::SqlServer,
            "hydro.rivers",
            &columns(),
            &rows(),
            100,
            Quote::Needed,
        );
        assert_eq!(
            sql,
            [
                "INSERT INTO hydro.rivers (river_id, name, navigable) VALUES\n  \
              (1, N'Duna', 1),\n  (2, N'Tisza''s', NULL)"
            ]
        );
        let (on, off) = identity_around(Dialect::SqlServer, "hydro.rivers", &columns()).unwrap();
        assert_eq!(on, "SET IDENTITY_INSERT hydro.rivers ON");
        assert_eq!(off, "SET IDENTITY_INSERT hydro.rivers OFF");
        let oracle = inserts(
            Dialect::Oracle,
            "HYDRO.RIVERS",
            &columns(),
            &rows(),
            100,
            Quote::Needed,
        );
        assert_eq!(oracle.len(), 2);
        assert_eq!(rows_per_insert(Dialect::Postgres, 5000), MOST_ROWS);
    }
}
