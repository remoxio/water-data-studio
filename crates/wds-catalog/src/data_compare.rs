//! Data Compare: the rows of two tables or queries matched by key columns,
//! and the statements that make one side like the other.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::{Dialect, Quote, Row};

/// How a column's values are compared and written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Number,
    Boolean,
    /// Hexadecimal digits, as the driver or `hex()` gives them.
    Binary,
    Text,
}

impl ValueKind {
    /// From the column's `java.sql.Types` code.
    pub fn of_sql_type(sql_type: i32) -> Self {
        match sql_type {
            -6 | 5 | 4 | -5 | 6 | 7 | 8 | 2 | 3 => Self::Number,
            -7 | 16 => Self::Boolean,
            // BINARY, VARBINARY, LONGVARBINARY, BLOB; SQL Server's geometry
            // and geography.
            -2 | -3 | -4 | 2004 | -157 | -158 => Self::Binary,
            _ => Self::Text,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DataColumn {
    pub name: String,
    pub kind: ValueKind,
    /// The server numbers it: identity, serial, auto_increment.
    pub identity: bool,
    /// Computed or generated: scripts leave it out.
    pub generated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct DataSide {
    pub columns: Vec<DataColumn>,
    pub rows: Vec<Row>,
}

/// A column of a table as [`Dialect::data_columns`] describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct TableColumn {
    pub name: String,
    pub data_type: String,
    /// Its place in the primary key.
    pub key: Option<i64>,
    pub generated: bool,
    /// Read through hex(): binary and spatial values on MySQL.
    pub hex: bool,
}

/// The rows of [`Dialect::data_columns`].
pub fn table_columns(rows: &[Row]) -> Vec<TableColumn> {
    let text = |row: &Row, ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
    rows.iter()
        .map(|row| TableColumn {
            name: text(row, 0),
            data_type: text(row, 1),
            key: text(row, 2).parse().ok(),
            generated: text(row, 3) == "1",
            hex: text(row, 4) == "1",
        })
        .collect()
}

/// The primary key's columns, in key order.
pub fn primary_key(columns: &[TableColumn]) -> Vec<String> {
    let mut key: Vec<&TableColumn> = columns.iter().filter(|c| c.key.is_some()).collect();
    key.sort_by_key(|c| c.key);
    key.iter().map(|c| c.name.clone()).collect()
}

/// The SELECT that reads `wanted` of the table's columns (all when empty
/// or `*`), in the order of `sort`, or of `key` when it is empty.
#[allow(clippy::too_many_arguments)]
pub fn select(
    dialect: Dialect,
    schema: &str,
    table: &str,
    columns: &[TableColumn],
    wanted: &[String],
    key: &[String],
    sort: &str,
    quote: Quote,
) -> Result<String, String> {
    let chosen: Vec<&TableColumn> = if wanted.is_empty() || wanted == ["*"] {
        columns.iter().collect()
    } else {
        wanted
            .iter()
            .map(|name| {
                columns
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| format!("{table} has no column {name}."))
            })
            .collect::<Result<_, _>>()?
    };
    let list: Vec<String> = chosen
        .iter()
        .map(|c| dialect.data_column(&c.name, c.hex, quote))
        .collect();
    let order = if sort.trim().is_empty() {
        key.iter()
            .map(|name| dialect.name(name, quote))
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        // A column's name is quoted as the server needs; anything else is SQL as typed.
        sort.split(',')
            .map(|item| {
                let item = item.trim();
                let (name, direction) = match item.rsplit_once(char::is_whitespace) {
                    Some((name, dir))
                        if ["ASC", "DESC"].iter().any(|d| dir.eq_ignore_ascii_case(d)) =>
                    {
                        (name.trim_end(), format!(" {}", dir.to_ascii_uppercase()))
                    }
                    _ => (item, String::new()),
                };
                match columns.iter().find(|c| c.name.eq_ignore_ascii_case(name)) {
                    Some(c) => format!("{}{direction}", dialect.name(&c.name, quote)),
                    None => item.to_owned(),
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut sql = format!(
        "SELECT {} FROM {}",
        list.join(", "),
        dialect.qualified(schema, table, quote)
    );
    if !order.is_empty() {
        sql.push_str(&format!(" ORDER BY {order}"));
    }
    Ok(sql)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStatus {
    Same,
    OnlySource,
    OnlyTarget,
    Different,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RowDiff {
    pub status: RowStatus,
    pub source: Option<usize>,
    pub target: Option<usize>,
    /// Indexes into [`Comparison::columns`] of the values that differ.
    pub different: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Comparison {
    /// The columns both sides have, matched by name: (source, target) index.
    pub columns: Vec<(usize, usize)>,
    /// Indexes into `columns`.
    pub key: Vec<usize>,
    pub source_only: Vec<String>,
    pub target_only: Vec<String>,
    /// In key order.
    pub rows: Vec<RowDiff>,
}

impl Comparison {
    pub fn count(&self, status: RowStatus) -> usize {
        self.rows.iter().filter(|row| row.status == status).count()
    }
}

/// Matches the rows by the `key` columns; letter case in values counts
/// unless `ignore_case`.
pub fn compare(
    source: &DataSide,
    target: &DataSide,
    key: &[String],
    ignore_case: bool,
) -> Result<Comparison, String> {
    let mut columns = Vec::new();
    let mut source_only = Vec::new();
    for (s, column) in source.columns.iter().enumerate() {
        match position(&target.columns, &column.name) {
            Some(t) => columns.push((s, t)),
            None => source_only.push(column.name.clone()),
        }
    }
    let target_only = target
        .columns
        .iter()
        .filter(|column| position(&source.columns, &column.name).is_none())
        .map(|column| column.name.clone())
        .collect();
    if key.is_empty() {
        return Err("Choose the key columns that match the rows.".into());
    }
    let key = key
        .iter()
        .map(|name| {
            columns
                .iter()
                .position(|&(s, _)| source.columns[s].name.eq_ignore_ascii_case(name.trim()))
                .ok_or_else(|| format!("The key column {name} is not on both sides."))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let kinds: Vec<ValueKind> = columns
        .iter()
        .map(|&(s, _)| source.columns[s].kind)
        .collect();
    let key_of = |row: &Row, side: usize| -> Vec<Option<String>> {
        key.iter()
            .map(|&c| {
                let index = if side == 0 {
                    columns[c].0
                } else {
                    columns[c].1
                };
                normalized(cell(row, index), kinds[c], ignore_case)
            })
            .collect()
    };

    let mut targets: HashMap<Vec<Option<String>>, usize> = HashMap::new();
    for (index, row) in target.rows.iter().enumerate() {
        if targets.insert(key_of(row, 1), index).is_some() {
            return Err(duplicate("target", row, &key, &columns, 1));
        }
    }
    let mut seen = HashMap::new();
    let mut rows = Vec::new();
    for (index, row) in source.rows.iter().enumerate() {
        let row_key = key_of(row, 0);
        if seen.insert(row_key.clone(), index).is_some() {
            return Err(duplicate("source", row, &key, &columns, 0));
        }
        let Some(t) = targets.remove(&row_key) else {
            rows.push((
                row_key,
                RowDiff::only(RowStatus::OnlySource, Some(index), None),
            ));
            continue;
        };
        let different: Vec<usize> = columns
            .iter()
            .enumerate()
            .filter(|&(c, &(s, tc))| {
                normalized(cell(row, s), kinds[c], ignore_case)
                    != normalized(cell(&target.rows[t], tc), kinds[c], ignore_case)
            })
            .map(|(c, _)| c)
            .collect();
        let status = if different.is_empty() {
            RowStatus::Same
        } else {
            RowStatus::Different
        };
        rows.push((
            row_key,
            RowDiff {
                status,
                source: Some(index),
                target: Some(t),
                different,
            },
        ));
    }
    rows.extend(
        targets
            .into_iter()
            .map(|(row_key, t)| (row_key, RowDiff::only(RowStatus::OnlyTarget, None, Some(t)))),
    );
    rows.sort_by(|(a, _), (b, _)| compare_keys(a, b));
    Ok(Comparison {
        columns,
        key,
        source_only,
        target_only,
        rows: rows.into_iter().map(|(_, row)| row).collect(),
    })
}

impl RowDiff {
    fn only(status: RowStatus, source: Option<usize>, target: Option<usize>) -> Self {
        Self {
            status,
            source,
            target,
            different: Vec::new(),
        }
    }
}

fn position(columns: &[DataColumn], name: &str) -> Option<usize> {
    columns
        .iter()
        .position(|column| column.name.eq_ignore_ascii_case(name))
}

fn cell(row: &Row, index: usize) -> Option<&str> {
    row.get(index).and_then(|value| value.as_deref())
}

fn duplicate(
    side: &str,
    row: &Row,
    key: &[usize],
    columns: &[(usize, usize)],
    which: usize,
) -> String {
    let values: Vec<&str> = key
        .iter()
        .map(|&c| {
            let index = if which == 0 {
                columns[c].0
            } else {
                columns[c].1
            };
            cell(row, index).unwrap_or("NULL")
        })
        .collect();
    format!(
        "The key is not unique in the {side}: {} appears more than once.",
        values.join(", ")
    )
}

/// What decides whether two values are the same: 2850.0 and 2850.00 are,
/// t and true are.
fn normalized(value: Option<&str>, kind: ValueKind, ignore_case: bool) -> Option<String> {
    let value = value?;
    Some(match kind {
        ValueKind::Number => number(value),
        ValueKind::Boolean => match value.to_ascii_lowercase().as_str() {
            "t" | "true" | "1" | "y" | "yes" => "1".into(),
            "f" | "false" | "0" | "n" | "no" => "0".into(),
            other => other.to_owned(),
        },
        ValueKind::Binary => value.to_ascii_lowercase(),
        ValueKind::Text if ignore_case => value.to_lowercase(),
        ValueKind::Text => value.to_owned(),
    })
}

fn number(value: &str) -> String {
    let value = value.trim().trim_start_matches('+');
    if !value.contains('.') || value.contains(['e', 'E']) {
        return value.to_owned();
    }
    let trimmed = value.trim_end_matches('0').trim_end_matches('.');
    match trimmed {
        "-0" | "" | "-" => "0".into(),
        other => other.to_owned(),
    }
}

fn compare_keys(a: &[Option<String>], b: &[Option<String>]) -> Ordering {
    for (a, b) in a.iter().zip(b) {
        let order = match (a, b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(a), Some(b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
                (Ok(x), Ok(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
                _ => a.cmp(b),
            },
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    Ordering::Equal
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The target gets the source's rows.
    TargetLikeSource,
    SourceLikeTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Statements {
    pub insert: bool,
    pub update: bool,
    pub delete: bool,
}

/// The statements that make one side like the other: deletes, updates, then
/// inserts. `table` is the changed side's table as SQL names it.
#[allow(clippy::too_many_arguments)]
pub fn script(
    comparison: &Comparison,
    source: &DataSide,
    target: &DataSide,
    direction: Direction,
    statements: Statements,
    table: &str,
    dialect: Dialect,
    quote: Quote,
) -> Vec<String> {
    // `changed` takes the rows of `from`.
    let (from, changed, from_status, changed_status) = match direction {
        Direction::TargetLikeSource => {
            (source, target, RowStatus::OnlySource, RowStatus::OnlyTarget)
        }
        Direction::SourceLikeTarget => {
            (target, source, RowStatus::OnlyTarget, RowStatus::OnlySource)
        }
    };
    let pick = |pair: (usize, usize), changed_side: bool| -> usize {
        match (direction, changed_side) {
            (Direction::TargetLikeSource, true) | (Direction::SourceLikeTarget, false) => pair.1,
            _ => pair.0,
        }
    };
    let row_of = |diff: &RowDiff, changed_side: bool| -> Option<usize> {
        match (direction, changed_side) {
            (Direction::TargetLikeSource, true) | (Direction::SourceLikeTarget, false) => {
                diff.target
            }
            _ => diff.source,
        }
    };
    let name = |c: usize| {
        dialect.name(
            &changed.columns[pick(comparison.columns[c], true)].name,
            quote,
        )
    };
    let column = |c: usize| &changed.columns[pick(comparison.columns[c], true)];
    let literal_of = |row: &Row, c: usize, changed_side: bool| {
        let index = pick(comparison.columns[c], changed_side);
        literal(cell(row, index), column(c).kind, dialect)
    };
    let condition = |row: &Row| -> String {
        comparison
            .key
            .iter()
            .map(|&c| match cell(row, pick(comparison.columns[c], true)) {
                None => format!("{} IS NULL", name(c)),
                Some(_) => format!("{} = {}", name(c), literal_of(row, c, true)),
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };

    let mut deletes = Vec::new();
    let mut updates = Vec::new();
    let mut inserts = Vec::new();
    let written: Vec<usize> = (0..comparison.columns.len())
        .filter(|&c| !column(c).generated)
        .collect();
    let identity = written.iter().any(|&c| column(c).identity);
    for diff in &comparison.rows {
        match diff.status {
            status if status == changed_status && statements.delete => {
                let row = &changed.rows[row_of(diff, true).expect("on the changed side")];
                deletes.push(format!("DELETE FROM {table} WHERE {}", condition(row)));
            }
            status if status == from_status && statements.insert => {
                let row = &from.rows[row_of(diff, false).expect("on the other side")];
                let names: Vec<String> = written.iter().map(|&c| name(c)).collect();
                let values: Vec<String> =
                    written.iter().map(|&c| literal_of(row, c, false)).collect();
                let overriding = if identity && dialect == Dialect::Postgres {
                    " OVERRIDING SYSTEM VALUE"
                } else {
                    ""
                };
                inserts.push(format!(
                    "INSERT INTO {table} ({}){overriding} VALUES ({})",
                    names.join(", "),
                    values.join(", ")
                ));
            }
            RowStatus::Different if statements.update => {
                let set: Vec<String> = diff
                    .different
                    .iter()
                    .filter(|&&c| !column(c).generated && !comparison.key.contains(&c))
                    .map(|&c| {
                        let row = &from.rows[row_of(diff, false).expect("on both sides")];
                        format!("{} = {}", name(c), literal_of(row, c, false))
                    })
                    .collect();
                if set.is_empty() {
                    continue;
                }
                let row = &changed.rows[row_of(diff, true).expect("on both sides")];
                updates.push(format!(
                    "UPDATE {table} SET {} WHERE {}",
                    set.join(", "),
                    condition(row)
                ));
            }
            _ => {}
        }
    }
    if identity && dialect == Dialect::SqlServer && !inserts.is_empty() {
        inserts.insert(0, format!("SET IDENTITY_INSERT {table} ON"));
        inserts.push(format!("SET IDENTITY_INSERT {table} OFF"));
    }
    deletes.into_iter().chain(updates).chain(inserts).collect()
}

/// What turns a table's own triggers off while a script changes its rows,
/// and on again; none where the server cannot within a transaction.
pub fn triggers_off(dialect: Dialect, table: &str) -> Option<[String; 2]> {
    match dialect {
        Dialect::Postgres => Some([
            format!("ALTER TABLE {table} DISABLE TRIGGER USER"),
            format!("ALTER TABLE {table} ENABLE TRIGGER USER"),
        ]),
        Dialect::SqlServer => Some([
            format!("DISABLE TRIGGER ALL ON {table}"),
            format!("ENABLE TRIGGER ALL ON {table}"),
        ]),
        _ => None,
    }
}

/// How an identity column's numbering gets past the values a script
/// inserts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Renumber {
    /// The server moves it as the rows go in.
    Itself,
    /// This statement moves it.
    Statement(String),
    /// It stays: new rows may be given numbers the inserted ones have.
    Stays,
}

/// `table` as SQL names it.
pub fn renumber(dialect: Dialect, table: &str, column: &str, quote: Quote) -> Renumber {
    match dialect {
        Dialect::Postgres => Renumber::Statement(format!(
            "SELECT setval(pg_get_serial_sequence('{}', '{}'), max({})) FROM {table}",
            table.replace('\'', "''"),
            column.replace('\'', "''"),
            dialect.name(column, quote)
        )),
        Dialect::Oracle | Dialect::Db2 => Renumber::Stays,
        Dialect::SqlServer
        | Dialect::MySql
        | Dialect::MariaDb
        | Dialect::MySql4
        | Dialect::Sqlite => Renumber::Itself,
    }
}

/// A value as SQL writes it.
pub fn literal(value: Option<&str>, kind: ValueKind, dialect: Dialect) -> String {
    let Some(value) = value else {
        return "NULL".into();
    };
    match kind {
        // NaN and Infinity are words to SQL: quoted, as text.
        ValueKind::Number if value.parse::<f64>().is_ok_and(f64::is_finite) => value.to_owned(),
        ValueKind::Boolean => {
            let truth = matches!(
                value.to_ascii_lowercase().as_str(),
                "t" | "true" | "1" | "y" | "yes"
            );
            // Their booleans are numbers; MySQL 4.x has no TRUE and FALSE.
            match (dialect, truth) {
                (
                    Dialect::SqlServer
                    | Dialect::MySql
                    | Dialect::MariaDb
                    | Dialect::MySql4
                    | Dialect::Oracle
                    | Dialect::Sqlite,
                    on,
                ) => (if on { "1" } else { "0" }).into(),
                (_, true) => "TRUE".into(),
                (_, false) => "FALSE".into(),
            }
        }
        ValueKind::Binary if value.chars().all(|c| c.is_ascii_hexdigit()) => match dialect {
            Dialect::SqlServer => format!("0x{value}"),
            Dialect::MySql
            | Dialect::MariaDb
            | Dialect::MySql4
            | Dialect::Sqlite
            | Dialect::Db2 => {
                format!("X'{value}'")
            }
            Dialect::Postgres => format!("'\\x{value}'"),
            Dialect::Oracle => format!("HEXTORAW('{value}')"),
        },
        _ => {
            let mut text = value.replace('\'', "''");
            if matches!(dialect, Dialect::MySql | Dialect::MariaDb | Dialect::MySql4) {
                text = text.replace('\\', "\\\\");
            }
            match dialect {
                Dialect::SqlServer => format!("N'{text}'"),
                _ => format!("'{text}'"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_columns_are_quoted_and_expressions_kept() {
        let column = |name: &str| TableColumn {
            name: name.into(),
            data_type: "text".into(),
            key: None,
            generated: false,
            hex: false,
        };
        let sql = select(
            Dialect::Postgres,
            "hydro",
            "rivers",
            &[column("RiverName"), column("id")],
            &[],
            &[],
            "rivername desc, lower(id)",
            Quote::Needed,
        )
        .unwrap();
        assert!(
            sql.ends_with(r#"ORDER BY "RiverName" DESC, lower(id)"#),
            "{sql}"
        );
    }

    fn column(name: &str, kind: ValueKind) -> DataColumn {
        DataColumn {
            name: name.into(),
            kind,
            identity: false,
            generated: false,
        }
    }

    fn row(values: &[Option<&str>]) -> Row {
        values.iter().map(|v| v.map(str::to_owned)).collect()
    }

    fn rivers(rows: &[[Option<&str>; 3]]) -> DataSide {
        DataSide {
            columns: vec![
                DataColumn {
                    identity: true,
                    ..column("river_id", ValueKind::Number)
                },
                column("name", ValueKind::Text),
                column("length_km", ValueKind::Number),
            ],
            rows: rows.iter().map(|r| row(r)).collect(),
        }
    }

    #[test]
    fn rows_match_by_key_and_differ_by_value() {
        let source = rivers(&[
            [Some("2"), Some("Tisza"), Some("966.0")],
            [Some("1"), Some("Duna"), Some("2850.0")],
            [Some("3"), Some("Dráva"), Some("749.0")],
        ]);
        let target = rivers(&[
            [Some("1"), Some("Duna"), Some("2850.00")],
            [Some("2"), Some("TISZA"), Some("966.00")],
            [Some("9"), Some("Sajó"), Some("125.00")],
        ]);
        let key = ["river_id".to_owned()];
        let cmp = compare(&source, &target, &key, false).unwrap();
        let statuses: Vec<RowStatus> = cmp.rows.iter().map(|r| r.status).collect();
        assert_eq!(
            statuses,
            [
                RowStatus::Same,
                RowStatus::Different,
                RowStatus::OnlySource,
                RowStatus::OnlyTarget
            ]
        );
        assert_eq!(cmp.rows[1].different, [1]);
        let cmp = compare(&source, &target, &key, true).unwrap();
        assert_eq!(cmp.rows[1].status, RowStatus::Same);
    }

    #[test]
    fn keys_and_columns_must_be_on_both_sides() {
        let source = rivers(&[]);
        let mut target = rivers(&[]);
        target.columns.remove(2);
        let cmp = compare(&source, &target, &["river_id".into()], false).unwrap();
        assert_eq!(cmp.source_only, ["length_km"]);
        assert!(compare(&source, &target, &["length_km".into()], false).is_err());
        assert!(compare(&source, &target, &[], false).is_err());
        let doubled = rivers(&[[Some("1"), None, None], [Some("1.0"), None, None]]);
        let err = compare(&doubled, &target, &["river_id".into()], false).unwrap_err();
        assert!(err.contains("not unique"), "{err}");
    }

    #[test]
    fn scripts_make_the_target_like_the_source() {
        let source = rivers(&[
            [Some("1"), Some("Duna"), Some("2850.0")],
            [Some("2"), Some("Tisza"), Some("966.0")],
            [Some("4"), Some("Rába"), Some("311.0")],
        ]);
        let target = rivers(&[
            [Some("1"), Some("Duna"), Some("2850.0")],
            [Some("2"), Some("Tisza's"), Some("966.0")],
            [Some("9"), Some("Sajó"), Some("125.0")],
        ]);
        let cmp = compare(&source, &target, &["river_id".into()], false).unwrap();
        let all = Statements {
            insert: true,
            update: true,
            delete: true,
        };
        let sql = script(
            &cmp,
            &source,
            &target,
            Direction::TargetLikeSource,
            all,
            "hydro.rivers",
            Dialect::SqlServer,
            Quote::Needed,
        );
        assert_eq!(
            sql,
            [
                "DELETE FROM hydro.rivers WHERE river_id = 9",
                "UPDATE hydro.rivers SET name = N'Tisza' WHERE river_id = 2",
                "SET IDENTITY_INSERT hydro.rivers ON",
                "INSERT INTO hydro.rivers (river_id, name, length_km) VALUES (4, N'Rába', 311.0)",
                "SET IDENTITY_INSERT hydro.rivers OFF",
            ]
        );
        let sql = script(
            &cmp,
            &source,
            &target,
            Direction::SourceLikeTarget,
            Statements {
                update: false,
                ..all
            },
            "hydro.rivers",
            Dialect::Postgres,
            Quote::Needed,
        );
        assert_eq!(
            sql,
            [
                "DELETE FROM hydro.rivers WHERE river_id = 4",
                "INSERT INTO hydro.rivers (river_id, name, length_km) OVERRIDING SYSTEM VALUE \
                 VALUES (9, 'Sajó', 125.0)",
            ]
        );
    }

    #[test]
    fn literals_follow_the_dialect() {
        assert_eq!(literal(None, ValueKind::Text, Dialect::MySql), "NULL");
        assert_eq!(
            literal(Some("a'b\\c"), ValueKind::Text, Dialect::MySql),
            "'a''b\\\\c'"
        );
        assert_eq!(
            literal(Some("a\\c"), ValueKind::Text, Dialect::Postgres),
            "'a\\c'"
        );
        assert_eq!(
            literal(Some("t"), ValueKind::Boolean, Dialect::Postgres),
            "TRUE"
        );
        assert_eq!(
            literal(Some("0"), ValueKind::Boolean, Dialect::SqlServer),
            "0"
        );
        assert_eq!(
            literal(Some("E610"), ValueKind::Binary, Dialect::SqlServer),
            "0xE610"
        );
        assert_eq!(
            literal(Some("0101"), ValueKind::Binary, Dialect::MariaDb),
            "X'0101'"
        );
        assert_eq!(
            literal(Some("1e3"), ValueKind::Number, Dialect::Postgres),
            "1e3"
        );
        assert_eq!(
            literal(Some("n/a"), ValueKind::Number, Dialect::Postgres),
            "'n/a'"
        );
    }
}
