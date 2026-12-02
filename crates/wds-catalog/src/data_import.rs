//! Tools › Import Data: what a file's values become in a table. A new
//! table's column types are read from the values, and each value is
//! written as the SQL its column takes; dates in ISO order are written so
//! that no server setting can misread them.

use crate::Dialect;
use crate::data_compare::{self, ValueKind};
use crate::table::ColumnDef;

/// How the file writes numbers: with a decimal point, or a comma.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Numbers {
    pub decimal_comma: bool,
}

/// What a new table's column holds, as its values show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Integer {
        big: bool,
    },
    Decimal {
        precision: u32,
        scale: u32,
    },
    /// Numbers with an exponent.
    Float,
    Boolean,
    Date,
    Timestamp,
    Text {
        length: usize,
    },
}

/// What a column takes, as the driver tells its type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Number,
    Boolean,
    Date,
    Time,
    Timestamp,
    /// Hexadecimal digits.
    Binary,
    Text,
}

impl Target {
    /// From the column's `java.sql.Types` code.
    pub fn of_sql_type(sql_type: i32) -> Self {
        match sql_type {
            91 => Self::Date,
            92 | 2013 => Self::Time,
            93 | 2014 => Self::Timestamp,
            _ => match ValueKind::of_sql_type(sql_type) {
                ValueKind::Number => Self::Number,
                ValueKind::Boolean => Self::Boolean,
                // SQL Server's geometry is binary to the driver.
                ValueKind::Binary if matches!(sql_type, -157 | -158) => Self::Text,
                ValueKind::Binary => Self::Binary,
                ValueKind::Text => Self::Text,
            },
        }
    }
}

impl Kind {
    pub fn target(self) -> Target {
        match self {
            Kind::Integer { .. } | Kind::Decimal { .. } | Kind::Float => Target::Number,
            Kind::Boolean => Target::Boolean,
            Kind::Date => Target::Date,
            Kind::Timestamp => Target::Timestamp,
            Kind::Text { .. } => Target::Text,
        }
    }
}

/// `text` as SQL writes a number, or `None`. Spaces between digit groups
/// go; a leading `+` too.
pub fn number(text: &str, numbers: Numbers) -> Option<String> {
    let mut out: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}'))
        .collect();
    if numbers.decimal_comma {
        if out.contains('.') {
            return None;
        }
        out = out.replace(',', ".");
    }
    let body = out.strip_prefix(['+', '-']).unwrap_or(&out);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    let valid = digits(whole)
        && digits(fraction)
        && !(whole.is_empty() && fraction.is_empty())
        && exponent.is_none_or(|e| {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && digits(e)
        });
    valid.then(|| out.trim_start_matches('+').to_owned())
}

/// Digits with leading zeros: a code, not a number.
fn code(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    digits.len() > 1 && digits.starts_with('0') && digits.chars().all(|c| c.is_ascii_digit())
}

fn integer(text: &str) -> Option<i64> {
    let text = text.trim();
    if code(text) {
        return None;
    }
    text.parse().ok()
}

fn truth(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "t" | "yes" | "y" | "1" => Some(true),
        "false" | "f" | "no" | "n" | "0" => Some(false),
        _ => None,
    }
}

/// A date, and a time of day, in ISO order: `2026-10-31`, `2026.10.31.`,
/// `2026/10/31 14:05:09.250`, `2026-10-31T14:05`.
pub fn date_time(text: &str) -> Option<(String, Option<String>)> {
    let text = text.trim();
    let (date, time) = match text.find([' ', 'T']) {
        Some(at) => (&text[..at], Some(text[at + 1..].trim())),
        None => (text, None),
    };
    let date = date.trim_end_matches('.');
    let parts: Vec<&str> = date.split(['-', '.', '/']).collect();
    let [year, month, day] = parts.as_slice() else {
        return None;
    };
    let (year, month, day): (u32, u32, u32) =
        (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    if !(1000..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    let time = match time.filter(|t| !t.is_empty()) {
        None => None,
        Some(time) => {
            let (clock, fraction) = time.split_once('.').unwrap_or((time, ""));
            let parts: Vec<u32> = clock
                .split(':')
                .map(|p| p.parse().ok())
                .collect::<Option<_>>()?;
            let (hour, minute, second) = match parts.as_slice() {
                [h, m] => (*h, *m, 0),
                [h, m, s] => (*h, *m, *s),
                _ => return None,
            };
            if hour > 23
                || minute > 59
                || second > 59
                || !fraction.chars().all(|c| c.is_ascii_digit())
            {
                return None;
            }
            let mut time = format!("{hour:02}:{minute:02}:{second:02}");
            if !fraction.is_empty() {
                time.push('.');
                time.push_str(fraction);
            }
            Some(time)
        }
    };
    Some((date, time))
}

/// What a column of these values is; `None` values and empty ones are
/// left out of the reckoning.
pub fn infer<'a>(values: impl IntoIterator<Item = Option<&'a str>>, numbers: Numbers) -> Kind {
    let (mut int, mut big, mut decimal, mut float, mut boolean, mut date, mut stamp) =
        (true, false, true, true, true, true, true);
    let (mut whole, mut scale, mut length, mut any) = (0u32, 0u32, 0usize, false);
    for value in values.into_iter().flatten() {
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        any = true;
        length = length.max(value.chars().count());
        if int {
            match integer(value) {
                Some(n) => big |= i32::try_from(n).is_err(),
                None => int = false,
            }
        }
        if code(value) {
            (decimal, float) = (false, false);
        }
        if decimal || float {
            match number(value, numbers) {
                Some(n) if n.contains(['e', 'E']) => decimal = false,
                Some(n) => {
                    let n = n.trim_start_matches('-');
                    let (w, f) = n.split_once('.').unwrap_or((n, ""));
                    whole = whole.max(w.trim_start_matches('0').len() as u32);
                    scale = scale.max(f.len() as u32);
                }
                None => (decimal, float) = (false, false),
            }
        }
        boolean &= matches!(value.to_ascii_lowercase().as_str(), "true" | "false");
        match date_time(value) {
            Some((_, None)) => {}
            Some((_, Some(_))) => date = false,
            None => (date, stamp) = (false, false),
        }
    }
    if !any {
        return Kind::Text { length: 0 };
    }
    if int {
        Kind::Integer { big }
    } else if decimal {
        Kind::Decimal {
            precision: (whole + scale).max(1),
            scale,
        }
    } else if float {
        Kind::Float
    } else if boolean {
        Kind::Boolean
    } else if date {
        Kind::Date
    } else if stamp {
        Kind::Timestamp
    } else {
        Kind::Text { length }
    }
}

/// A new table's column of `kind` on `dialect`.
pub fn column_def(name: &str, kind: Kind, dialect: Dialect) -> ColumnDef {
    use Dialect::*;
    let (data_type, length, precision, scale): (&str, String, String, String) = match kind {
        Kind::Integer { big } => match (dialect, big) {
            (Oracle, false) => ("NUMBER", String::new(), "10".into(), String::new()),
            (Oracle, true) => ("NUMBER", String::new(), "19".into(), String::new()),
            (Sqlite, _) => ("INTEGER", String::new(), String::new(), String::new()),
            (Postgres, false) => ("integer", String::new(), String::new(), String::new()),
            (Db2, false) => ("INTEGER", String::new(), String::new(), String::new()),
            (Db2, true) => ("BIGINT", String::new(), String::new(), String::new()),
            (_, false) => ("int", String::new(), String::new(), String::new()),
            (_, true) => ("bigint", String::new(), String::new(), String::new()),
        },
        Kind::Decimal { precision, scale } => {
            let most = match dialect {
                MySql | MariaDb => 65,
                MySql4 => 64,
                Db2 => 31,
                _ => 38,
            };
            let precision = precision.max(scale + 1).min(most);
            let scale = scale.min(precision - 1);
            let base = match dialect {
                Postgres => "numeric",
                Oracle => "NUMBER",
                Sqlite => return plain(name, "NUMERIC"),
                Db2 => "DECIMAL",
                _ => "decimal",
            };
            (
                base,
                String::new(),
                precision.to_string(),
                scale.to_string(),
            )
        }
        Kind::Float => {
            return plain(
                name,
                match dialect {
                    Postgres => "double precision",
                    SqlServer => "float",
                    MySql | MariaDb | MySql4 => "double",
                    Oracle => "BINARY_DOUBLE",
                    Sqlite => "REAL",
                    Db2 => "DOUBLE",
                },
            );
        }
        Kind::Boolean => {
            return match dialect {
                Postgres => plain(name, "boolean"),
                SqlServer => plain(name, "bit"),
                MySql | MariaDb => plain(name, "boolean"),
                // BOOLEAN came with 4.1.
                MySql4 => sized(name, "tinyint", "1"),
                Oracle => ColumnDef {
                    precision: "1".into(),
                    ..plain(name, "NUMBER")
                },
                Sqlite => plain(name, "INTEGER"),
                Db2 => plain(name, "BOOLEAN"),
            };
        }
        Kind::Date => {
            return plain(
                name,
                match dialect {
                    Oracle | Db2 => "DATE",
                    Sqlite => "TEXT",
                    _ => "date",
                },
            );
        }
        Kind::Timestamp => {
            return plain(
                name,
                match dialect {
                    Postgres => "timestamp",
                    SqlServer => "datetime2",
                    MySql | MariaDb | MySql4 => "datetime",
                    Oracle | Db2 => "TIMESTAMP",
                    Sqlite => "TEXT",
                },
            );
        }
        Kind::Text { length } => {
            // Room to spare, in steps of 50.
            let room = length.max(1).div_ceil(50) * 50;
            return match dialect {
                Postgres => plain(name, "text"),
                Sqlite => plain(name, "TEXT"),
                SqlServer if room > 4000 => sized(name, "nvarchar", "max"),
                SqlServer => sized(name, "nvarchar", &room.to_string()),
                MySql | MariaDb | MySql4 if room > 16000 => plain(name, "longtext"),
                MySql | MariaDb if room > 1000 => plain(name, "text"),
                // 4.x's VARCHAR holds 255 at most.
                MySql4 if room > 250 => plain(name, "text"),
                MySql | MariaDb | MySql4 => sized(name, "varchar", &room.to_string()),
                Oracle if room > 4000 => plain(name, "CLOB"),
                Oracle => sized(name, "VARCHAR2", &format!("{room} CHAR")),
                Db2 if room > 8000 => plain(name, "CLOB"),
                Db2 => sized(name, "VARCHAR", &room.to_string()),
            };
        }
    };
    ColumnDef {
        length,
        precision,
        scale,
        ..plain(name, data_type)
    }
}

/// The column's type as DDL writes it.
pub fn type_text(c: &ColumnDef) -> String {
    let base = c.data_type.trim();
    match (c.length.trim(), c.precision.trim(), c.scale.trim()) {
        (length, _, _) if !length.is_empty() => format!("{base}({length})"),
        (_, precision, "") if !precision.is_empty() => format!("{base}({precision})"),
        (_, precision, scale) if !precision.is_empty() => format!("{base}({precision},{scale})"),
        _ => base.to_owned(),
    }
}

/// What a column of the type written so takes.
pub fn target_of_type(text: &str) -> Target {
    let text = text.to_ascii_lowercase();
    let has = |of: &[&str]| of.iter().any(|word| text.contains(word));
    if has(&[
        "char", "text", "clob", "string", "json", "xml", "uuid", "interval", "point", "geo",
    ]) {
        Target::Text
    } else if has(&["timestamp", "datetime"]) {
        Target::Timestamp
    } else if has(&["date"]) {
        Target::Date
    } else if has(&["time"]) {
        Target::Time
    } else if has(&["bool", "bit"]) {
        Target::Boolean
    } else if has(&[
        "int", "num", "dec", "float", "double", "real", "money", "serial",
    ]) {
        Target::Number
    } else if has(&["binary", "blob", "bytea", "raw"]) {
        Target::Binary
    } else {
        Target::Text
    }
}

fn plain(name: &str, data_type: &str) -> ColumnDef {
    ColumnDef {
        name: name.to_owned(),
        data_type: data_type.to_owned(),
        nullable: true,
        ..ColumnDef::default()
    }
}

fn sized(name: &str, data_type: &str, length: &str) -> ColumnDef {
    ColumnDef {
        length: length.to_owned(),
        ..plain(name, data_type)
    }
}

/// `value` as SQL for a column of `target`; an error says why it cannot
/// go in. Dates and times not in ISO order are left to the server.
pub fn literal(
    value: Option<&str>,
    target: Target,
    numbers: Numbers,
    dialect: Dialect,
) -> Result<String, String> {
    let Some(value) = value else {
        return Ok("NULL".into());
    };
    let quoted = |text: &str| data_compare::literal(Some(text), ValueKind::Text, dialect);
    Ok(match target {
        Target::Text => quoted(value),
        Target::Number => {
            number(value, numbers).ok_or_else(|| format!("'{value}' is not a number"))?
        }
        Target::Boolean => {
            let on = truth(value).ok_or_else(|| format!("'{value}' is not true or false"))?;
            match (dialect, on) {
                (Dialect::SqlServer | Dialect::Oracle | Dialect::Sqlite, true) => "1".into(),
                (Dialect::SqlServer | Dialect::Oracle | Dialect::Sqlite, false) => "0".into(),
                (_, true) => "TRUE".into(),
                (_, false) => "FALSE".into(),
            }
        }
        Target::Binary => {
            let hex = value.trim().trim_start_matches("0x");
            if hex.len() % 2 != 0 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(format!("'{value}' is not hexadecimal"));
            }
            data_compare::literal(Some(hex), ValueKind::Binary, dialect)
        }
        Target::Time => quoted(value.trim()),
        Target::Date | Target::Timestamp => match date_time(value) {
            None => quoted(value.trim()),
            Some((date, time)) => {
                let stamp = target == Target::Timestamp || time.is_some();
                let time = time.unwrap_or_else(|| "00:00:00".into());
                match (dialect, stamp) {
                    (Dialect::Oracle, false) => format!("DATE '{date}'"),
                    (Dialect::Oracle, true) => format!("TIMESTAMP '{date} {time}'"),
                    // Read alike whatever the language and DATEFORMAT.
                    (Dialect::SqlServer, false) => format!("'{}'", date.replace('-', "")),
                    (Dialect::SqlServer, true) => format!("'{date}T{time}'"),
                    (_, false) => format!("'{date}'"),
                    (_, true) => format!("'{date} {time}'"),
                }
            }
        },
    })
}

/// One statement putting `rows`, each its values' SQL, in `table`'s
/// `columns`, both as SQL names them; Oracle's is a block of INSERTs.
pub fn insert(dialect: Dialect, table: &str, columns: &[String], rows: &[Vec<String>]) -> String {
    let columns = columns.join(", ");
    let values = |row: &Vec<String>| format!("({})", row.join(", "));
    match dialect {
        Dialect::Oracle => {
            let mut sql = String::from("BEGIN\n");
            for row in rows {
                sql.push_str(&format!(
                    "INSERT INTO {table} ({columns}) VALUES {};\n",
                    values(row)
                ));
            }
            sql.push_str("END;");
            sql
        }
        _ => {
            let rows: Vec<String> = rows.iter().map(values).collect();
            format!(
                "INSERT INTO {table} ({columns}) VALUES\n{}",
                rows.join(",\n")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POINT: Numbers = Numbers {
        decimal_comma: false,
    };
    const COMMA: Numbers = Numbers {
        decimal_comma: true,
    };

    fn kind(values: &[&str], numbers: Numbers) -> Kind {
        infer(values.iter().map(|v| Some(*v)), numbers)
    }

    #[test]
    fn reads_numbers() {
        assert_eq!(number(" 1 234.50 ", POINT).as_deref(), Some("1234.50"));
        assert_eq!(number("+7", POINT).as_deref(), Some("7"));
        assert_eq!(number("-3,25", COMMA).as_deref(), Some("-3.25"));
        assert_eq!(number("1.5e-3", POINT).as_deref(), Some("1.5e-3"));
        assert_eq!(number("3,25", POINT), None);
        assert_eq!(number("1.234,5", COMMA), None);
        assert_eq!(number("abc", POINT), None);
        assert_eq!(number(".", POINT), None);
    }

    #[test]
    fn infers_kinds() {
        assert_eq!(kind(&["1", "-20", ""], POINT), Kind::Integer { big: false });
        assert_eq!(
            kind(&["1", "3000000000"], POINT),
            Kind::Integer { big: true }
        );
        // Leading zeros keep a code a code.
        assert_eq!(kind(&["0012", "0400"], POINT), Kind::Text { length: 4 });
        assert_eq!(
            kind(&["12.5", "-0.125", "3"], POINT),
            Kind::Decimal {
                precision: 5,
                scale: 3
            }
        );
        assert_eq!(
            kind(&["12,5", "1 000,25"], COMMA),
            Kind::Decimal {
                precision: 6,
                scale: 2
            }
        );
        assert_eq!(kind(&["1e3", "2.5"], POINT), Kind::Float);
        assert_eq!(kind(&["true", "False"], POINT), Kind::Boolean);
        assert_eq!(kind(&["2026-10-31", "2026.01.02."], POINT), Kind::Date);
        assert_eq!(
            kind(&["2026-10-31 14:05", "2026-10-31"], POINT),
            Kind::Timestamp
        );
        assert_eq!(kind(&["Duna", "Tisza"], POINT), Kind::Text { length: 5 });
        assert_eq!(kind(&["", ""], POINT), Kind::Text { length: 0 });
    }

    #[test]
    fn dates_in_iso_order() {
        assert_eq!(date_time("2026.10.31."), Some(("2026-10-31".into(), None)));
        assert_eq!(
            date_time("2026/1/2T03:04:05.250"),
            Some(("2026-01-02".into(), Some("03:04:05.250".into())))
        );
        assert_eq!(date_time("31/10/2026"), None);
        assert_eq!(date_time("2026-13-01"), None);
        assert_eq!(date_time("2026-10-31 25:00"), None);
    }

    #[test]
    fn writes_values_for_each_server() {
        let lit = |v, t, d| literal(Some(v), t, POINT, d).unwrap();
        assert_eq!(
            lit("2026-10-31", Target::Date, Dialect::Oracle),
            "DATE '2026-10-31'"
        );
        assert_eq!(
            lit("2026-10-31", Target::Date, Dialect::SqlServer),
            "'20261031'"
        );
        assert_eq!(
            lit("2026-10-31 08:00", Target::Timestamp, Dialect::SqlServer),
            "'2026-10-31T08:00:00'"
        );
        assert_eq!(
            lit("2026-10-31", Target::Timestamp, Dialect::Postgres),
            "'2026-10-31 00:00:00'"
        );
        assert_eq!(
            lit("31-OCT-2026", Target::Date, Dialect::Oracle),
            "'31-OCT-2026'"
        );
        assert_eq!(lit("yes", Target::Boolean, Dialect::SqlServer), "1");
        assert_eq!(lit("false", Target::Boolean, Dialect::Postgres), "FALSE");
        assert_eq!(
            lit("O'Brien", Target::Text, Dialect::SqlServer),
            "N'O''Brien'"
        );
        assert_eq!(
            lit("0x0aFF", Target::Binary, Dialect::Postgres),
            "'\\x0aFF'"
        );
        assert_eq!(
            literal(None, Target::Number, POINT, Dialect::Db2).unwrap(),
            "NULL"
        );
        assert!(literal(Some("x1"), Target::Number, POINT, Dialect::MySql).is_err());
        assert!(literal(Some("maybe"), Target::Boolean, POINT, Dialect::MySql).is_err());
    }

    #[test]
    fn column_types() {
        let ty = |kind, dialect| {
            let c = column_def("c", kind, dialect);
            (c.data_type, c.length, c.precision, c.scale)
        };
        let s = |a: &str, b: &str, c: &str, d: &str| (a.into(), b.into(), c.into(), d.into());
        assert_eq!(
            ty(Kind::Text { length: 120 }, Dialect::Oracle),
            s("VARCHAR2", "150 CHAR", "", "")
        );
        assert_eq!(
            ty(Kind::Text { length: 5000 }, Dialect::SqlServer),
            s("nvarchar", "max", "", "")
        );
        assert_eq!(
            ty(
                Kind::Decimal {
                    precision: 50,
                    scale: 2
                },
                Dialect::Db2
            ),
            s("DECIMAL", "", "31", "2")
        );
        assert_eq!(
            ty(Kind::Integer { big: true }, Dialect::Oracle),
            s("NUMBER", "", "19", "")
        );
        assert_eq!(ty(Kind::Boolean, Dialect::Oracle), s("NUMBER", "", "1", ""));
    }

    #[test]
    fn targets_of_types() {
        for (text, target) in [
            ("VARCHAR2(150 CHAR)", Target::Text),
            ("numeric(5,3)", Target::Number),
            ("datetime2", Target::Timestamp),
            ("DATE", Target::Date),
            ("bit", Target::Boolean),
            ("bytea", Target::Binary),
            ("geometry", Target::Text),
        ] {
            assert_eq!(target_of_type(text), target, "{text}");
        }
        let c = column_def(
            "c",
            Kind::Decimal {
                precision: 5,
                scale: 3,
            },
            Dialect::Postgres,
        );
        assert_eq!(type_text(&c), "numeric(5,3)");
    }

    #[test]
    fn inserts_many_rows_at_once() {
        let rows = vec![
            vec!["1".to_owned(), "'a'".to_owned()],
            vec!["2".to_owned(), "NULL".to_owned()],
        ];
        let columns = ["id".to_owned(), "name".to_owned()];
        assert_eq!(
            insert(Dialect::Postgres, "s.t", &columns, &rows),
            "INSERT INTO s.t (id, name) VALUES\n(1, 'a'),\n(2, NULL)"
        );
        assert_eq!(
            insert(Dialect::Oracle, "T", &columns, &rows),
            "BEGIN\nINSERT INTO T (id, name) VALUES (1, 'a');\nINSERT INTO T (id, name) VALUES (2, NULL);\nEND;"
        );
    }
}
