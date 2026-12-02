//! Random rows for tables, and random tables to put them in: values fit for
//! each column's type, foreign keys taken from the keys their tables have,
//! primary and unique keys that stay unique.

use std::collections::HashSet;

use crate::data_compare::{self, ValueKind};
use crate::forms::SampleType;
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, TableDef};
use crate::{Dialect, Quote, Row};

/// A small, fast generator; random enough for test data.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// From `low` to `high`, both included.
    pub fn between(&mut self, low: i64, high: i64) -> i64 {
        let (low, high) = (low.min(high), low.max(high));
        let span = (high - low) as u64 + 1;
        low + (self.next() % span) as i64
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.next() as usize % items.len()]
    }
}

/// A user-defined type: a domain's or alias type's base type as SQL writes
/// it, a composite type's fields' types in parentheses, or an enumeration's
/// values; and a domain's CHECKs, of VALUE.
#[derive(Debug, Clone, PartialEq)]
pub struct UserType {
    pub schema: String,
    pub name: String,
    pub base: String,
    pub values: Vec<String>,
    pub checks: Vec<String>,
}

/// The rows of [`crate::forms::Forms::user_types`]: (schema, name, base,
/// values one per line, checks one per line).
pub fn user_types(rows: &[Row]) -> Vec<UserType> {
    let text = |row: &Row, ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
    let lines = |text: String| -> Vec<String> {
        text.lines()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect()
    };
    rows.iter()
        .map(|row| UserType {
            schema: text(row, 0),
            name: text(row, 1),
            base: text(row, 2),
            values: lines(text(row, 3)),
            checks: lines(text(row, 4)),
        })
        .collect()
}

/// The user type of `column`, if it has one.
fn user_type<'a>(column: &ColumnDef, user_types: &'a [UserType]) -> Option<&'a UserType> {
    let lower = column.data_type.to_ascii_lowercase();
    let (qualifier, base) = match lower.rsplit_once('.') {
        Some((schema, name)) => (
            schema.trim_matches('"').to_owned(),
            name.trim_matches('"').to_owned(),
        ),
        None => (column.type_schema.to_ascii_lowercase(), lower.clone()),
    };
    user_types.iter().find(|t| {
        t.name.eq_ignore_ascii_case(&base)
            && (qualifier.is_empty() || t.schema.eq_ignore_ascii_case(&qualifier))
    })
}

/// What a column is filled with.
#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Integer {
        low: i64,
        high: i64,
    },
    /// Its whole part from `low` up to, not including, `high`.
    Decimal {
        low: i64,
        high: i64,
        scale: u32,
    },
    Float,
    Boolean,
    Text {
        length: usize,
        fixed: bool,
    },
    Date,
    Time,
    Timestamp,
    Uuid,
    Json,
    Inet,
    /// PostgreSQL's own point, or a geometry or geography.
    Point {
        srid: Option<u32>,
        native: bool,
        geography: bool,
    },
    Binary {
        length: usize,
    },
    Choice(Vec<String>),
    EmptyArray,
    /// Text a pattern makes.
    Pattern(Vec<Piece>),
    /// A composite or object type's fields, and its name.
    Composite(String, Vec<Kind>),
    /// An empty collection of a type of that name.
    Collection(String),
    /// A range of the kind, from a lower value to a higher.
    Range(Box<Kind>),
}

/// A part of a pattern: one of `chars`, `min` to `max` times.
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    chars: Vec<char>,
    min: usize,
    max: usize,
}

/// The pieces of a regular expression of literals, classes and counts, or
/// of a LIKE pattern; `None` for anything else.
fn pattern(text: &str, like: bool) -> Option<Vec<Piece>> {
    let letters: Vec<char> = ('A'..='Z').collect();
    let one = |chars: Vec<char>| Piece {
        chars,
        min: 1,
        max: 1,
    };
    let chars: Vec<char> = text.chars().collect();
    let mut pieces = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        at += 1;
        if like && c != '[' {
            pieces.push(match c {
                '%' => Piece {
                    chars: letters.clone(),
                    min: 0,
                    max: 4,
                },
                '_' => one(letters.clone()),
                c => one(vec![c]),
            });
            continue;
        }
        let piece = match c {
            '^' if at == 1 => continue,
            '$' if at == chars.len() => continue,
            '\\' => {
                let escaped = *chars.get(at)?;
                at += 1;
                match escaped {
                    'd' => one(('0'..='9').collect()),
                    'w' => one(('a'..='z').chain('0'..='9').collect()),
                    c if !c.is_alphanumeric() => one(vec![c]),
                    _ => return None,
                }
            }
            '[' => {
                let end = (at..chars.len()).find(|ix| chars[*ix] == ']')?;
                let class = &chars[at..end];
                at = end + 1;
                if class.first() == Some(&'^') {
                    return None;
                }
                let mut set = Vec::new();
                let mut ix = 0;
                while ix < class.len() {
                    if class.get(ix + 1) == Some(&'-') && ix + 2 < class.len() {
                        set.extend(class[ix]..=class[ix + 2]);
                        ix += 3;
                    } else {
                        set.push(class[ix]);
                        ix += 1;
                    }
                }
                one(set)
            }
            '.' => one(letters.clone()),
            '(' | ')' | '|' | '*' | '+' | '?' | '{' | '}' | '^' | '$' => return None,
            c => one(vec![c]),
        };
        let (min, max) = match chars.get(at) {
            _ if like => (1, 1),
            Some('?') => (0, 1),
            Some('*') => (0, 4),
            Some('+') => (1, 4),
            Some('{') => {
                let end = (at..chars.len()).find(|ix| chars[*ix] == '}')?;
                let count: String = chars[at + 1..end].iter().collect();
                let (min, max) = match count.split_once(',') {
                    Some((min, max)) => {
                        let min: usize = min.trim().parse().ok()?;
                        (min, max.trim().parse().unwrap_or(min + 3))
                    }
                    None => {
                        let n: usize = count.trim().parse().ok()?;
                        (n, n)
                    }
                };
                at = end;
                (min, max)
            }
            _ => (1, 1),
        };
        if !like && matches!(chars.get(at), Some('?' | '*' | '+' | '}')) {
            at += 1;
        }
        pieces.push(Piece { min, max, ..piece });
    }
    Some(pieces)
}

/// A value to write.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Number(String),
    Boolean(bool),
    Text(String),
    Date(String),
    Time(String),
    Timestamp(String),
    /// Hexadecimal digits.
    Binary(String),
    Point {
        x: String,
        y: String,
        srid: Option<u32>,
        native: bool,
        geography: bool,
    },
    /// An object or composite type's fields, and its name.
    Composite(String, Vec<Value>),
    /// An empty collection of the type of that name.
    Collection(String),
}

impl Value {
    /// As CSV and messages write it.
    pub fn text(&self) -> Option<String> {
        match self {
            Value::Null => None,
            Value::Boolean(on) => Some(on.to_string()),
            Value::Number(text)
            | Value::Text(text)
            | Value::Date(text)
            | Value::Time(text)
            | Value::Timestamp(text)
            | Value::Binary(text) => Some(text.clone()),
            Value::Point { x, y, native, .. } => Some(match native {
                true => format!("({x},{y})"),
                false => format!("POINT({x} {y})"),
            }),
            Value::Composite(_, fields) => {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|f| f.text().unwrap_or_default())
                    .collect();
                Some(format!("({})", fields.join(",")))
            }
            Value::Collection(_) => Some("()".into()),
        }
    }

    /// As `dialect` writes it in SQL.
    pub fn literal(&self, dialect: Dialect) -> String {
        let quoted = |text: &str| data_compare::literal(Some(text), ValueKind::Text, dialect);
        match self {
            Value::Null => "NULL".into(),
            Value::Number(n) => data_compare::literal(Some(n), ValueKind::Number, dialect),
            Value::Boolean(on) => {
                let text = if *on { "true" } else { "false" };
                match dialect {
                    // TINYINT(1), NUMBER(1), INTEGER.
                    Dialect::MySql
                    | Dialect::MariaDb
                    | Dialect::MySql4
                    | Dialect::Oracle
                    | Dialect::Sqlite => (if *on { "1" } else { "0" }).into(),
                    _ => data_compare::literal(Some(text), ValueKind::Boolean, dialect),
                }
            }
            Value::Text(text) => quoted(text),
            Value::Binary(hex) => data_compare::literal(Some(hex), ValueKind::Binary, dialect),
            // Oracle reads dates as its NLS settings say, unless typed.
            Value::Date(text) => match dialect {
                Dialect::Oracle => format!("DATE '{text}'"),
                _ => format!("'{text}'"),
            },
            Value::Time(text) => format!("'{text}'"),
            // Oracle's object types construct; PostgreSQL's read the text.
            Value::Composite(name, fields) => match dialect {
                Dialect::Oracle => {
                    let fields: Vec<String> = fields.iter().map(|f| f.literal(dialect)).collect();
                    format!("{name}({})", fields.join(", "))
                }
                _ => quoted(&self.text().unwrap_or_default()),
            },
            Value::Collection(name) => format!("{name}()"),
            Value::Point {
                x,
                y,
                srid,
                native,
                geography,
            } => match (dialect, native) {
                (Dialect::Postgres, true) => format!("'({x},{y})'"),
                (Dialect::Postgres, false) => match srid {
                    Some(srid) => format!("'SRID={srid};POINT({x} {y})'"),
                    None => format!("'POINT({x} {y})'"),
                },
                (Dialect::MySql | Dialect::MariaDb, _) => match srid {
                    Some(srid) => format!("ST_GeomFromText('POINT({x} {y})', {srid})"),
                    None => format!("ST_GeomFromText('POINT({x} {y})')"),
                },
                (Dialect::SqlServer, _) if *geography => {
                    format!("geography::Point({y}, {x}, {})", srid.unwrap_or(4326))
                }
                (Dialect::SqlServer, _) => {
                    format!("geometry::Point({x}, {y}, {})", srid.unwrap_or(0))
                }
                _ => format!("'POINT({x} {y})'"),
            },
            Value::Timestamp(text) => match dialect {
                Dialect::Oracle => format!("TIMESTAMP '{text}'"),
                Dialect::SqlServer => format!("'{}'", text.replacen(' ', "T", 1)),
                _ => format!("'{text}'"),
            },
        }
    }
}

/// Whether the server fills the column: identity, serial, auto-increment,
/// generated, a row version.
fn filled_by_server(column: &ColumnDef, dialect: Dialect) -> bool {
    let default = column.default.trim_start().to_ascii_uppercase();
    let data_type = column.data_type.to_ascii_lowercase();
    column.identity.is_some()
        || matches!(data_type.as_str(), "serial" | "smallserial" | "bigserial")
        || default.starts_with("GENERATED")
        || default.starts_with("AUTO_INCREMENT")
        || default.starts_with("AS ")
        || (dialect == Dialect::SqlServer
            && matches!(data_type.as_str(), "timestamp" | "rowversion"))
}

/// The type `text` writes, as a column of it: "numeric(6,1)".
fn parse_type(text: &str) -> ColumnDef {
    let (name, args) = match text.split_once('(') {
        Some((name, rest)) => (name.trim(), rest.trim_end_matches(')')),
        None => (text.trim(), ""),
    };
    let mut args = args.split(',').map(str::trim);
    let first = args.next().unwrap_or_default().to_owned();
    ColumnDef {
        data_type: name.to_owned(),
        length: first.clone(),
        precision: first,
        scale: args.next().unwrap_or_default().to_owned(),
        nullable: true,
        ..ColumnDef::default()
    }
}

/// The values of MySQL's `enum('a','b')` and `set(...)`.
fn listed_values(data_type: &str) -> Option<Vec<String>> {
    let lower = data_type.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("enum(")
        .or_else(|| lower.strip_prefix("set("))?;
    let inner = &data_type[data_type.len() - rest.len()..];
    let inner = inner.strip_suffix(')')?;
    Some(
        inner
            .split("','")
            .map(|v| v.trim_matches('\'').replace("''", "'"))
            .collect(),
    )
}

/// How `column` is filled; `None` for a type there is no value for.
fn kind(
    column: &ColumnDef,
    dialect: Dialect,
    user_types: &[UserType],
    times: bool,
    depth: u8,
) -> Option<Kind> {
    if column.array_dimensions.parse::<u32>().unwrap_or(0) > 0 {
        return Some(Kind::EmptyArray);
    }
    // MySQL's types come with their character set, collation and SRID.
    let mut lower = column.data_type.to_ascii_lowercase();
    let srid = ["srid ", "ref_system_id="].iter().find_map(|clause| {
        let at = lower.find(clause)? + clause.len();
        lower[at..].split_whitespace().next()?.parse::<u32>().ok()
    });
    let mut data_type = column.data_type.clone();
    let clauses = [" character set ", " collate ", " srid ", " ref_system_id="];
    if let Some(end) = clauses.iter().filter_map(|c| lower.find(c)).min() {
        lower.truncate(end);
        data_type.truncate(end);
    }
    if let Some(values) = listed_values(&data_type) {
        return Some(Kind::Choice(values));
    }
    let unsigned = lower.contains("unsigned");
    let base = match lower.rsplit_once('.') {
        Some((_, name)) => name.trim_matches('"'),
        None => lower.as_str(),
    };
    // Oracle's TIMESTAMP(6) WITH TIME ZONE: the sizes left out.
    let mut bare = String::new();
    let mut nesting = 0;
    for c in base.chars() {
        match c {
            '(' => nesting += 1,
            ')' => nesting -= 1,
            _ if nesting == 0 => bare.push(c),
            _ => {}
        }
    }
    let base = bare.split_whitespace().collect::<Vec<_>>().join(" ");
    let base = base
        .trim_end_matches(" unsigned")
        .trim_end_matches(" zerofill");
    let number = |text: &str| text.trim().parse::<u32>().ok();
    let length = || match column.length.trim() {
        "" | "max" | "-1" => 40,
        n => n.parse::<usize>().unwrap_or(40).clamp(1, 40),
    };
    let integer = |high: i64| Kind::Integer {
        low: if unsigned { 0 } else { 1 },
        high,
    };
    let time = |kind: Kind| times.then_some(kind);
    Some(match base {
        "tinyint" if column.length.trim() == "1" => Kind::Boolean,
        "tinyint" => Kind::Integer { low: 1, high: 100 },
        "smallint" | "int2" => integer(30_000),
        "int" | "integer" | "int4" | "mediumint" | "pls_integer" => integer(1_000_000),
        "bigint" | "int8" => integer(1_000_000_000),
        "year" => Kind::Integer {
            low: 1970,
            high: 2030,
        },
        "decimal" | "numeric" | "dec" | "fixed" | "number" | "money" | "smallmoney" => {
            let precision = number(&column.precision).unwrap_or(match base {
                "number" => 0,
                _ => 10,
            });
            let scale = number(&column.scale).unwrap_or(match (base, precision) {
                ("number", _) | (_, 0) => 0,
                _ => 2,
            });
            match (precision, scale) {
                (0, _) => integer(100_000),
                (p, 0) => integer(10i64.pow(p.min(9)) - 1),
                // Small: a domain may bound it too.
                (p, s) => Kind::Decimal {
                    low: 1,
                    high: 10i64.pow(p.saturating_sub(s).clamp(1, 3)),
                    scale: s.min(6),
                },
            }
        }
        "float" | "real" | "double" | "double precision" | "float4" | "float8" | "binary_float"
        | "binary_double" => Kind::Float,
        "boolean" | "bool" | "bit" => Kind::Boolean,
        "char" | "nchar" | "character" | "bpchar" => Kind::Text {
            length: length(),
            fixed: true,
        },
        "varchar" | "nvarchar" | "character varying" | "varchar2" | "nvarchar2" | "text"
        | "ntext" | "tinytext" | "mediumtext" | "longtext" | "clob" | "nclob" | "citext"
        | "string" | "name" | "sysname" | "long" => Kind::Text {
            length: length(),
            fixed: false,
        },
        "date" => time(Kind::Date)?,
        "time" | "time without time zone" | "time with time zone" | "timetz" => time(Kind::Time)?,
        "timestamp"
        | "datetime"
        | "datetime2"
        | "smalldatetime"
        | "timestamptz"
        | "timestamp without time zone"
        | "timestamp with time zone"
        | "datetimeoffset"
        | "timestamp with local time zone" => time(Kind::Timestamp)?,
        "uuid" | "uniqueidentifier" => Kind::Uuid,
        "int4range" | "int8range" => Kind::Range(Box::new(integer(1_000_000))),
        "numrange" => Kind::Range(Box::new(Kind::Decimal {
            low: 1,
            high: 1000,
            scale: 2,
        })),
        "daterange" => Kind::Range(Box::new(time(Kind::Date)?)),
        "tsrange" | "tstzrange" => Kind::Range(Box::new(time(Kind::Timestamp)?)),
        "json" | "jsonb" => Kind::Json,
        "inet" | "cidr" => Kind::Inet,
        "point" => Kind::Point {
            srid,
            native: dialect == Dialect::Postgres,
            geography: false,
        },
        "geometry" | "geography" if dialect != Dialect::Oracle => Kind::Point {
            srid,
            native: false,
            geography: base == "geography",
        },
        "bytea" | "binary" | "varbinary" | "blob" | "tinyblob" | "mediumblob" | "longblob"
        | "raw" | "image" => Kind::Binary {
            length: match column.length.trim().parse::<usize>() {
                Ok(n) if n > 0 => n.min(16),
                _ => 16,
            },
        },
        _ => {
            // A user-defined type, as its base type, or its values.
            let found = user_type(column, user_types)?;
            if !found.values.is_empty() {
                return Some(Kind::Choice(found.values.clone()));
            }
            if depth > 3 || found.base.is_empty() {
                return None;
            }
            let name = format!("{}.{}", found.schema, found.name);
            if found.base == "COLLECTION" {
                return Some(Kind::Collection(name));
            }
            if let Some(fields) = found
                .base
                .strip_prefix('(')
                .and_then(|f| f.strip_suffix(')'))
            {
                // NUMBER(8,5): commas within parentheses part no fields.
                let mut nesting = 0;
                let kinds = fields
                    .split(|c| {
                        match c {
                            '(' => nesting += 1,
                            ')' => nesting -= 1,
                            _ => {}
                        }
                        c == ',' && nesting == 0
                    })
                    .map(|field| kind(&parse_type(field), dialect, user_types, times, depth + 1))
                    .collect::<Option<Vec<Kind>>>()?;
                return Some(Kind::Composite(name, kinds));
            }
            return kind(
                &parse_type(&found.base),
                dialect,
                user_types,
                times,
                depth + 1,
            );
        }
    })
}

const WORDS: [&str; 24] = [
    "river", "stone", "delta", "harbor", "meadow", "summit", "valley", "willow", "canyon",
    "lagoon", "prairie", "glacier", "orchard", "spring", "ridge", "marsh", "cliff", "brook",
    "grove", "island", "forest", "bay", "dune", "falls",
];

fn random(kind: &Kind, rng: &mut Rng) -> Value {
    let two = |n: i64| format!("{n:02}");
    match kind {
        Kind::Integer { low, high } => Value::Number(rng.between(*low, *high).to_string()),
        Kind::Decimal { low, high, scale } => {
            let whole = rng.between(*low, (*high - 1).max(*low));
            let fraction = match high > low {
                true => rng.between(0, 10i64.pow(*scale) - 1),
                false => 0,
            };
            Value::Number(format!(
                "{whole}.{fraction:0width$}",
                width = *scale as usize
            ))
        }
        Kind::Float => Value::Number(format!(
            "{}.{}",
            rng.between(1, 99_999),
            two(rng.between(0, 99))
        )),
        Kind::Boolean => Value::Boolean(rng.between(0, 1) == 1),
        Kind::Text { length, fixed } => {
            let mut text = String::new();
            while text.len() < *length {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(rng.pick(&WORDS));
            }
            text.truncate(match fixed {
                true => *length,
                false => rng.between(1.min(*length as i64), *length as i64) as usize,
            });
            Value::Text(text.trim_end().to_owned())
        }
        Kind::Date => Value::Date(date(rng)),
        Kind::Time => Value::Time(time(rng)),
        Kind::Timestamp => Value::Timestamp(format!("{} {}", date(rng), time(rng))),
        Kind::Uuid => {
            let hex: String = (0..32)
                .map(|_| char::from_digit(rng.between(0, 15) as u32, 16).expect("a digit"))
                .collect();
            Value::Text(format!(
                "{}-{}-4{}-a{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[13..16],
                &hex[17..20],
                &hex[20..]
            ))
        }
        // An array of short strings: what an index over a JSON array takes.
        Kind::Json => {
            let mut code = || -> String {
                (0..2)
                    .map(|_| char::from(b'A' + rng.between(0, 25) as u8))
                    .collect()
            };
            Value::Text(format!("[\"{}\", \"{}\"]", code(), code()))
        }
        Kind::Point {
            srid,
            native,
            geography,
        } => Value::Point {
            // Somewhere in Hungary: a longitude and a latitude either way.
            x: format!("{}.{:02}", rng.between(16, 22), rng.between(0, 99)),
            y: format!("{}.{:02}", rng.between(45, 48), rng.between(0, 99)),
            srid: *srid,
            native: *native,
            geography: *geography,
        },
        Kind::Inet => Value::Text(format!(
            "10.{}.{}.{}",
            rng.between(0, 255),
            rng.between(0, 255),
            rng.between(1, 254)
        )),
        Kind::Binary { length } => Value::Binary(
            (0..*length)
                .map(|_| format!("{:02X}", rng.between(0, 255)))
                .collect(),
        ),
        Kind::Choice(values) => Value::Text(rng.pick(values).clone()),
        Kind::EmptyArray => Value::Text("{}".into()),
        Kind::Pattern(pieces) => Value::Text(
            pieces
                .iter()
                .flat_map(|piece| {
                    let count = rng.between(piece.min as i64, piece.max as i64) as usize;
                    (0..count)
                        .map(|_| *rng.pick(&piece.chars))
                        .collect::<Vec<char>>()
                })
                .collect(),
        ),
        Kind::Composite(name, kinds) => Value::Composite(
            name.clone(),
            kinds.iter().map(|kind| random(kind, rng)).collect(),
        ),
        Kind::Collection(name) => Value::Collection(name.clone()),
        // Short, so that ranges that must not overlap seldom do.
        Kind::Range(kind) => {
            let (low, high) = match **kind {
                Kind::Timestamp => {
                    let day = date(rng);
                    let start = rng.between(0, 11);
                    let end = rng.between(start + 1, 23);
                    (
                        format!("{day} {start:02}:00:00"),
                        format!("{day} {end:02}:00:00"),
                    )
                }
                Kind::Date => {
                    let month = format!("{}-{:02}", rng.between(2000, 2025), rng.between(1, 12));
                    let start = rng.between(1, 20);
                    let end = rng.between(start + 1, 28);
                    (format!("{month}-{start:02}"), format!("{month}-{end:02}"))
                }
                _ => {
                    let (a, b) = (random(kind, rng), random(kind, rng));
                    let (a, b) = (a.text().unwrap_or_default(), b.text().unwrap_or_default());
                    let numbers = (
                        a.parse::<f64>().unwrap_or(0.),
                        b.parse::<f64>().unwrap_or(0.),
                    );
                    match numbers.0 <= numbers.1 {
                        true => (a, b),
                        false => (b, a),
                    }
                }
            };
            Value::Text(format!("[{low},{high})"))
        }
    }
}

fn date(rng: &mut Rng) -> String {
    format!(
        "{}-{:02}-{:02}",
        rng.between(2000, 2025),
        rng.between(1, 12),
        rng.between(1, 28)
    )
}

fn time(rng: &mut Rng) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        rng.between(0, 23),
        rng.between(0, 59),
        rng.between(0, 59)
    )
}

/// What a table's CHECK constraints tell of its columns' values.
#[derive(Debug, Default)]
struct Hints {
    json: Vec<String>,
    choices: Vec<(String, Vec<String>)>,
    patterns: Vec<(String, Vec<Piece>)>,
    /// (greater, lesser, strictly) pairs of columns.
    orders: Vec<(String, String, bool)>,
    /// (column, lowest, highest) of numbers.
    bounds: Vec<(String, Option<i64>, Option<i64>)>,
}

/// The simple shapes of the CHECKs of `def` and of its columns' domains: a
/// column IN a list of texts, JSON, matching a pattern, compared with
/// numbers or with another column.
fn hints(def: &TableDef, user_types: &[UserType]) -> Hints {
    let mut hints = Hints::default();
    let is_column = |word: &str| {
        def.columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(word))
    };
    // A domain's VALUE is the column, as a rule's @variable is; a rule is
    // bound to its column or its type.
    let domains = def.columns.iter().flat_map(|column| {
        let rule = user_types.iter().find(|t| {
            !column.rule.is_empty()
                && format!("{}.{}", t.schema, t.name).eq_ignore_ascii_case(&column.rule)
        });
        let checks = rule
            .or_else(|| user_type(column, user_types))
            .map_or(&[][..], |t| t.checks.as_slice());
        checks.iter().map(|check| {
            let mut plain = String::new();
            let mut chars = check.chars().peekable();
            while let Some(c) = chars.next() {
                if c == '@' {
                    while chars
                        .peek()
                        .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                    {
                        chars.next();
                    }
                    plain.push_str("VALUE");
                } else {
                    plain.push(c);
                }
            }
            plain
                .split_inclusive(|c: char| !(c.is_alphanumeric() || c == '_'))
                .map(|part| {
                    let word = part.trim_end_matches(|c: char| !(c.is_alphanumeric() || c == '_'));
                    match word.eq_ignore_ascii_case("value") {
                        true => format!("{}{}", column.name, &part[word.len()..]),
                        false => part.to_owned(),
                    }
                })
                .collect::<String>()
        })
    });
    let checks: Vec<String> = def
        .constraints
        .iter()
        .filter(|c| c.kind == ConstraintKind::Check)
        .map(|c| c.check.clone())
        .chain(domains)
        .collect();
    for check in &checks {
        // The texts it quotes, and the rest with each text a "?".
        let (mut texts, mut shape) = (Vec::new(), String::new());
        let mut parts = check.split('\'');
        shape.push_str(parts.next().unwrap_or_default());
        let rest: Vec<&str> = parts.collect();
        for pair in rest.chunks(2) {
            texts.push(pair[0].to_owned());
            shape.push_str(" ? ");
            shape.push_str(pair.get(1).copied().unwrap_or_default());
        }
        let lower = shape.to_ascii_lowercase();
        let mut cleaned = String::new();
        let mut chars = lower.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                // A cast: ::numeric, ::text.
                ':' if chars.peek() == Some(&':') => {
                    chars.next();
                    while chars
                        .peek()
                        .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                    {
                        chars.next();
                    }
                }
                '[' | ']' | '`' | '"' | '(' | ')' => cleaned.push(' '),
                '>' | '<' | '=' | ',' => {
                    cleaned.push(' ');
                    cleaned.push(c);
                    if chars.peek() == Some(&'=') {
                        cleaned.push(chars.next().expect("peeked"));
                    }
                    cleaned.push(' ');
                }
                _ => cleaned.push(c),
            }
        }
        let mut quoted = texts.iter();
        let words: Vec<String> = cleaned
            .split_whitespace()
            .filter(|w| *w != "check")
            .map(|w| match w {
                // A quoted number counts as the number.
                "?" => quoted
                    .next()
                    .filter(|t| t.trim().parse::<f64>().is_ok())
                    .map_or("?".to_owned(), |t| t.trim().to_owned()),
                w => w.to_owned(),
            })
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let columns: Vec<&ColumnDef> = words.iter().filter_map(|w| is_column(w)).collect();
        let Some(first) = columns.first() else {
            continue;
        };
        let only_one = columns.iter().all(|c| c.name == first.name);
        if words
            .iter()
            .any(|w| ["isjson", "json_valid", "json"].contains(w))
            && only_one
        {
            hints.json.push(first.name.clone());
            continue;
        }
        // A regular expression's flags come after it.
        if only_one && !texts.is_empty() && !words.iter().any(|w| *w == "not" || w.starts_with('!'))
        {
            let like = words.contains(&"like");
            let regex = words
                .iter()
                .any(|w| w.starts_with('~') || ["regexp_like", "rlike", "regexp"].contains(w));
            if let Some(pieces) = (like || regex).then(|| pattern(&texts[0], like)).flatten() {
                hints.patterns.push((first.name.clone(), pieces));
                continue;
            }
        }
        let listing = ["?", "=", "or", "in", "any", "array", ","];
        if only_one
            && !texts.is_empty()
            && words.iter().all(|w| {
                listing.contains(w) || w.eq_ignore_ascii_case(&first.name) || w.starts_with('_')
            })
        {
            hints.choices.push((first.name.clone(), texts));
            continue;
        }
        let number = |w: &str| w.parse::<f64>().ok().map(|n| n as i64);
        for words in words.split(|w| *w == "and") {
            match words {
                [a, op, b] if is_column(a).is_some() && is_column(b).is_some() => {
                    let (a, b) = (
                        is_column(a).expect("a column"),
                        is_column(b).expect("a column"),
                    );
                    match *op {
                        ">" | ">=" => {
                            hints
                                .orders
                                .push((a.name.clone(), b.name.clone(), *op == ">"))
                        }
                        "<" | "<=" => {
                            hints
                                .orders
                                .push((b.name.clone(), a.name.clone(), *op == "<"))
                        }
                        _ => {}
                    }
                }
                [a, op, n] if is_column(a).is_some() && number(n).is_some() => {
                    let n = number(n).expect("a number");
                    let name = is_column(a).expect("a column").name.clone();
                    match *op {
                        ">" => hints.bounds.push((name, Some(n + 1), None)),
                        ">=" => hints.bounds.push((name, Some(n), None)),
                        "<" => hints.bounds.push((name, None, Some(n - 1))),
                        "<=" => hints.bounds.push((name, None, Some(n))),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    // A period's start comes before its end.
    for element in &def.elements {
        let lower = element.trim_start().to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("period for") else {
            continue;
        };
        let Some((_, inner)) = rest.split_once('(') else {
            continue;
        };
        let names: Vec<&str> = inner
            .trim_end_matches(')')
            .split(',')
            .map(|n| {
                n.trim()
                    .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))
            })
            .collect();
        if let [start, end] = names.as_slice()
            && let (Some(start), Some(end)) = (is_column(start), is_column(end))
        {
            hints
                .orders
                .push((end.name.clone(), start.name.clone(), true));
        }
    }
    hints
}

/// How a written column gets its values.
#[derive(Debug, Clone, PartialEq)]
enum Fill {
    Random(Kind),
    Null,
    /// A part of the keys of a foreign key's table: the foreign key's
    /// index, and the part.
    Referred(usize, usize),
    /// An integer key: the next after the largest, read by the read of
    /// this index, up to the highest.
    Next(usize, i64),
    /// A text key: random, made unique.
    UniqueText(Kind),
    /// A key of listed values: one not taken, those taken read by the read
    /// of this index.
    UniqueChoice(Vec<String>, usize),
}

/// How a table's rows are made.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The table as SQL names it.
    pub table: String,
    pub columns: Vec<String>,
    fills: Vec<Fill>,
    /// What is read first: each foreign key's keys, then each integer key's
    /// largest value.
    reads: Vec<String>,
    /// The key columns' places when every one takes a foreign key's keys,
    /// which repeat: rows are kept only with keys not taken yet.
    distinct: Vec<usize>,
    /// (greater, lesser, strictly) places of columns a CHECK orders.
    orders: Vec<(usize, usize, bool)>,
    dialect: Dialect,
}

/// The plan for rows of `def`; an error says why there are none. `exists`:
/// the table is there to read from.
pub fn plan(
    def: &TableDef,
    dialect: Dialect,
    quote: Quote,
    user_types: &[UserType],
    times: bool,
    exists: bool,
) -> Result<Plan, String> {
    let name = |text: &str| dialect.name(text, quote);
    let qualified = |schema: &str, table: &str| match schema.is_empty() {
        true => name(table),
        false => format!("{}.{}", name(schema), name(table)),
    };
    let table = qualified(&def.schema, &def.name);
    let keyed = |column: &str| {
        def.constraints.iter().any(|c| {
            matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique)
                && c.columns.iter().any(|k| k == column)
        })
    };
    let foreign: Vec<&ConstraintDef> = def
        .constraints
        .iter()
        .filter(|c| c.kind == ConstraintKind::ForeignKey && !c.ref_table.is_empty())
        .collect();
    let mut reads: Vec<String> = foreign
        .iter()
        .map(|fk| {
            let schema = if fk.ref_schema.is_empty() {
                def.schema.as_str()
            } else {
                fk.ref_schema.as_str()
            };
            let columns: Vec<String> = fk.ref_columns.iter().map(|c| name(c)).collect();
            let not_null: Vec<String> =
                columns.iter().map(|c| format!("{c} IS NOT NULL")).collect();
            format!(
                "SELECT DISTINCT {} FROM {} WHERE {}",
                columns.join(", "),
                qualified(schema, &fk.ref_table),
                not_null.join(" AND ")
            )
        })
        .collect();
    let hints = hints(def, user_types);
    let (mut columns, mut fills) = (Vec::new(), Vec::new());
    for column in &def.columns {
        if filled_by_server(column, dialect) {
            continue;
        }
        let hinted = |kind: Option<Kind>| -> Option<Kind> {
            let named = |name: &String| name.eq_ignore_ascii_case(&column.name);
            if let Some((_, values)) = hints.choices.iter().find(|(name, _)| named(name)) {
                return Some(Kind::Choice(values.clone()));
            }
            if let Some((_, pieces)) = hints.patterns.iter().find(|(name, _)| named(name)) {
                return Some(Kind::Pattern(pieces.clone()));
            }
            let bounds = || hints.bounds.iter().filter(|(name, ..)| named(name));
            match kind {
                Some(Kind::Text { .. }) if hints.json.iter().any(named) => Some(Kind::Json),
                Some(Kind::Integer { mut low, mut high }) => {
                    for (_, lowest, highest) in bounds() {
                        low = lowest.map_or(low, |n| low.max(n));
                        high = highest.map_or(high, |n| high.min(n));
                    }
                    Some(Kind::Integer {
                        low,
                        high: high.max(low),
                    })
                }
                Some(Kind::Decimal {
                    mut low,
                    mut high,
                    scale,
                }) => {
                    for (_, lowest, highest) in bounds() {
                        low = lowest.map_or(low, |n| low.max(n));
                        high = highest.map_or(high, |n| high.min(n));
                    }
                    Some(Kind::Decimal {
                        low,
                        high: high.max(low),
                        scale,
                    })
                }
                kind => kind,
            }
        };
        let referred = foreign.iter().enumerate().find_map(|(ix, fk)| {
            let part = fk.columns.iter().position(|c| *c == column.name)?;
            (part < fk.ref_columns.len()).then_some((ix, part))
        });
        let fill = match (
            referred,
            hinted(kind(column, dialect, user_types, times, 0)),
        ) {
            (Some((ix, part)), _) => Fill::Referred(ix, part),
            (None, Some(Kind::Integer { high, .. })) if keyed(&column.name) => {
                reads.push(format!("SELECT MAX({}) FROM {table}", name(&column.name)));
                Fill::Next(reads.len() - 1, high)
            }
            (None, Some(Kind::Choice(values))) if keyed(&column.name) => {
                reads.push(format!(
                    "SELECT DISTINCT {} FROM {table}",
                    name(&column.name)
                ));
                Fill::UniqueChoice(values, reads.len() - 1)
            }
            (None, Some(kind @ Kind::Text { .. })) if keyed(&column.name) => Fill::UniqueText(kind),
            (None, Some(kind)) => Fill::Random(kind),
            // Its default, then, or NULL.
            (None, None) if !column.default.trim().is_empty() => continue,
            (None, None) if column.nullable => Fill::Null,
            (None, None) => {
                return Err(format!(
                    "{table}: there is no value for {} of {}",
                    column.name, column.data_type
                ));
            }
        };
        columns.push(column.name.clone());
        fills.push(fill);
    }
    let key: Vec<&String> = def
        .constraints
        .iter()
        .filter(|c| matches!(c.kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique))
        .flat_map(|c| &c.columns)
        .collect();
    let places: Vec<Option<usize>> = key
        .iter()
        .map(|k| columns.iter().position(|c| c == *k))
        .collect();
    let referred =
        |place: &Option<usize>| place.is_some_and(|ix| matches!(fills[ix], Fill::Referred(..)));
    let distinct = match !places.is_empty() && places.iter().all(referred) {
        true => places.into_iter().flatten().collect(),
        false => Vec::new(),
    };
    let place = |name: &String| columns.iter().position(|c| c.eq_ignore_ascii_case(name));
    let orders = hints
        .orders
        .iter()
        .filter_map(|(greater, lesser, strictly)| {
            Some((place(greater)?, place(lesser)?, *strictly))
        })
        .collect();
    Ok(Plan {
        table,
        columns,
        fills,
        orders,
        reads: if exists {
            reads
        } else {
            reads.iter().map(|_| String::new()).collect()
        },
        distinct,
        dialect,
    })
}

impl Plan {
    /// What the rows need read first, in order; an empty one is not read
    /// and has no rows.
    pub fn reads(&self) -> &[String] {
        &self.reads
    }

    /// `count` rows, from the rows of [`Self::reads`]; an error when a
    /// foreign key's table has no rows.
    pub fn rows(
        &self,
        read: &[Vec<Row>],
        count: usize,
        rng: &mut Rng,
    ) -> Result<Vec<Vec<Value>>, String> {
        let rows_of = |ix: usize| read.get(ix).map(Vec::as_slice).unwrap_or_default();
        let mut next: Vec<i64> = (0..self.reads.len())
            .map(|ix| {
                rows_of(ix)
                    .first()
                    .and_then(|row| row.first().cloned().flatten())
                    .and_then(|max| max.trim().parse::<f64>().ok())
                    .map_or(1, |max| max as i64 + 1)
            })
            .collect();
        for (ix, fill) in self.fills.iter().enumerate() {
            if let Fill::Referred(fk, _) = fill
                && rows_of(*fk).is_empty()
            {
                return Err(format!(
                    "{}: {} refers to a table with no rows",
                    self.table, self.columns[ix]
                ));
            }
        }
        // The listed values each key has taken.
        let mut taken: Vec<HashSet<String>> = (0..self.reads.len())
            .map(|ix| {
                rows_of(ix)
                    .iter()
                    .filter_map(|row| row.first().cloned().flatten())
                    .collect()
            })
            .collect();
        let mut seen = HashSet::new();
        let mut rows = Vec::with_capacity(count);
        let mut tries = 0;
        'rows: while rows.len() < count && tries < count * 20 {
            tries += 1;
            // Each foreign key's row of keys.
            let picked: Vec<Option<&Row>> = (0..self.reads.len())
                .map(|ix| {
                    let rows = rows_of(ix);
                    (!rows.is_empty()).then(|| rng.pick(rows))
                })
                .collect();
            let mut row = Vec::with_capacity(self.fills.len());
            for fill in &self.fills {
                row.push(match fill {
                    Fill::Random(kind) => random(kind, rng),
                    Fill::Null => Value::Null,
                    Fill::Referred(fk, part) => picked[*fk]
                        .and_then(|row| row.get(*part).cloned().flatten())
                        .map_or(Value::Null, |key| match key.parse::<f64>() {
                            Ok(_) => Value::Number(key),
                            Err(_) => Value::Text(key),
                        }),
                    // A key runs out: no more rows.
                    Fill::Next(ix, high) => {
                        if next[*ix] > *high {
                            break 'rows;
                        }
                        next[*ix] += 1;
                        Value::Number((next[*ix] - 1).to_string())
                    }
                    Fill::UniqueChoice(values, ix) => {
                        let free: Vec<&String> =
                            values.iter().filter(|v| !taken[*ix].contains(*v)).collect();
                        if free.is_empty() {
                            break 'rows;
                        }
                        let value = (*rng.pick(&free)).clone();
                        taken[*ix].insert(value.clone());
                        Value::Text(value)
                    }
                    Fill::UniqueText(kind) => match random(kind, rng) {
                        Value::Text(text) => {
                            let length = match kind {
                                Kind::Text { length, .. } => *length,
                                _ => 40,
                            };
                            let suffix = format!("{}", rows.len() + 1);
                            let room = length.saturating_sub(suffix.len());
                            let text: String = text.chars().take(room).collect();
                            Value::Text(format!("{text}{suffix}"))
                        }
                        other => other,
                    },
                });
            }
            for &(greater, lesser, strictly) in &self.orders {
                let wrong = match (row[greater].text(), row[lesser].text()) {
                    (Some(a), Some(b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
                        (Ok(a), Ok(b)) => a < b || (strictly && a == b),
                        _ => a < b || (strictly && a == b),
                    },
                    _ => false,
                };
                if wrong {
                    row.swap(greater, lesser);
                }
                // A start and an end: hours apart, not years, so that spans
                // that must not overlap seldom do.
                if let (Value::Timestamp(end), Value::Timestamp(start)) =
                    (&row[greater], &row[lesser])
                    && let (Some((day, _)), Some(hour)) = (
                        start.split_once(' '),
                        start.get(11..13).and_then(|h| h.parse::<i64>().ok()),
                    )
                    && end.get(..10) != Some(day)
                {
                    let later = (hour + rng.between(1, 6)).min(23);
                    let (start, end) = match later > hour {
                        true => (start.clone(), format!("{day} {later:02}:00:00")),
                        false => (format!("{day} 20:00:00"), format!("{day} 23:00:00")),
                    };
                    (row[lesser], row[greater]) = (Value::Timestamp(start), Value::Timestamp(end));
                }
                // Equal, and the greater must be more.
                if let (Value::Number(a), Value::Number(b)) = (&row[greater], &row[lesser])
                    && strictly
                    && a.parse::<f64>().ok() == b.parse::<f64>().ok()
                    && let Ok(a) = a.parse::<i64>()
                {
                    row[greater] = Value::Number((a + 1).to_string());
                }
            }
            if !self.distinct.is_empty() {
                let key: Vec<&Value> = self.distinct.iter().map(|ix| &row[*ix]).collect();
                if !seen.insert(format!("{key:?}")) {
                    continue;
                }
            }
            rows.push(row);
        }
        Ok(rows)
    }

    /// The INSERTs of `rows`.
    pub fn inserts(&self, rows: &[Vec<Value>], quote: Quote) -> Vec<String> {
        let names: Vec<String> = self
            .columns
            .iter()
            .map(|c| self.dialect.name(c, quote))
            .collect();
        rows.iter()
            .map(|row| {
                let values: Vec<String> = row.iter().map(|v| v.literal(self.dialect)).collect();
                format!(
                    "INSERT INTO {} ({}) VALUES ({})",
                    self.table,
                    names.join(", "),
                    values.join(", ")
                )
            })
            .collect()
    }

    /// `rows` as CSV, a header line first.
    pub fn csv(&self, rows: &[Vec<Value>]) -> String {
        let field = |text: &str| {
            if text.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", text.replace('"', "\"\""))
            } else {
                text.to_owned()
            }
        };
        let mut out = String::new();
        let header: Vec<String> = self.columns.iter().map(|c| field(c)).collect();
        out.push_str(&header.join(","));
        out.push('\n');
        for row in rows {
            let values: Vec<String> = row
                .iter()
                .map(|v| v.text().map(|t| field(&t)).unwrap_or_default())
                .collect();
            out.push_str(&values.join(","));
            out.push('\n');
        }
        out
    }
}

/// The order to fill `tables` in: each after the tables it refers to, a
/// cycle in the order given.
pub fn order(tables: &[TableDef]) -> Vec<usize> {
    let refers = |child: &TableDef, parent: &TableDef| {
        !std::ptr::eq(child, parent)
            && child.constraints.iter().any(|c| {
                c.kind == ConstraintKind::ForeignKey
                    && c.ref_table.eq_ignore_ascii_case(&parent.name)
                    && (c.ref_schema.is_empty()
                        || c.ref_schema.eq_ignore_ascii_case(&parent.schema))
            })
    };
    let mut order = Vec::with_capacity(tables.len());
    let mut left: Vec<usize> = (0..tables.len()).collect();
    while !left.is_empty() {
        let ready = left
            .iter()
            .position(|&ix| {
                !left
                    .iter()
                    .any(|&other| other != ix && refers(&tables[ix], &tables[other]))
            })
            .unwrap_or(0);
        order.push(left.remove(ready));
    }
    order
}

/// A random table of `columns` columns besides its key, named `name`, its
/// columns by `prefix`, of the dialect's `types`.
pub fn random_table(
    schema: &str,
    name: &str,
    prefix: &str,
    columns: usize,
    types: &[SampleType],
    times: bool,
    rng: &mut Rng,
) -> TableDef {
    let column = |name: String, sample: &SampleType, nullable: bool| ColumnDef {
        name,
        data_type: sample.data_type.into(),
        length: sample.length.into(),
        precision: sample.precision.into(),
        scale: sample.scale.into(),
        nullable,
        ..ColumnDef::default()
    };
    let mut usable: Vec<&SampleType> = types.iter().filter(|t| times || !t.time).collect();
    if usable.is_empty() {
        usable.push(&types[0]);
    }
    // In the prefix's case.
    let lower = prefix.chars().any(char::is_lowercase) && !prefix.chars().any(char::is_uppercase);
    let key = format!("{prefix}{}", if lower { "id" } else { "ID" });
    let mut def = TableDef {
        schema: schema.into(),
        name: name.into(),
        columns: vec![column(key.clone(), &types[0], false)],
        constraints: vec![ConstraintDef {
            name: format!("{name}_PK"),
            kind: ConstraintKind::PrimaryKey,
            columns: vec![key],
            ..ConstraintDef::default()
        }],
        ..TableDef::default()
    };
    for n in 1..=columns {
        let sample = rng.pick(&usable);
        def.columns
            .push(column(format!("{prefix}{n}"), sample, true));
    }
    def
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, data_type: &str, length: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: data_type.into(),
            length: length.into(),
            nullable: true,
            ..ColumnDef::default()
        }
    }

    fn stations() -> TableDef {
        TableDef {
            schema: "hydro".into(),
            name: "stations".into(),
            columns: vec![
                ColumnDef {
                    nullable: false,
                    ..column("station_id", "integer", "")
                },
                column("code", "station_code", ""),
                column("river_id", "integer", ""),
                column("status", "station_status", ""),
                column("installed_on", "date", ""),
                ColumnDef {
                    precision: "7".into(),
                    scale: "1".into(),
                    ..column("level", "level_cm", "")
                },
                column("location", "geo_point", ""),
            ],
            constraints: vec![
                ConstraintDef {
                    kind: ConstraintKind::PrimaryKey,
                    columns: vec!["station_id".into()],
                    ..ConstraintDef::default()
                },
                ConstraintDef {
                    kind: ConstraintKind::ForeignKey,
                    columns: vec!["river_id".into()],
                    ref_table: "rivers".into(),
                    ref_columns: vec!["river_id".into()],
                    ..ConstraintDef::default()
                },
            ],
            ..TableDef::default()
        }
    }

    fn types() -> Vec<UserType> {
        let row =
            |cells: [&str; 5]| -> Row { cells.iter().map(|c| Some((*c).to_owned())).collect() };
        user_types(&[
            row([
                "hydro",
                "station_code",
                "text",
                "",
                "CHECK ((VALUE ~ '^[A-Z]{2}[0-9]{3}$'::text))",
            ]),
            row(["hydro", "station_status", "", "active\nretired", ""]),
            row([
                "hydro",
                "level_cm",
                "numeric(7,1)",
                "",
                "CHECK (((VALUE >= ('-500'::integer)::numeric) AND (VALUE <= (2000)::numeric)))",
            ]),
            row([
                "hydro",
                "geo_point",
                "(double precision,double precision)",
                "",
                "",
            ]),
        ])
    }

    #[test]
    fn rows_fit_their_columns_and_keys() {
        let plan = plan(
            &stations(),
            Dialect::Postgres,
            Quote::Needed,
            &types(),
            true,
            true,
        )
        .expect("a plan");
        assert_eq!(
            plan.reads(),
            [
                "SELECT DISTINCT river_id FROM hydro.rivers WHERE river_id IS NOT NULL",
                "SELECT MAX(station_id) FROM hydro.stations"
            ]
        );
        let read = vec![
            vec![vec![Some("4".into())], vec![Some("7".into())]],
            vec![vec![Some("41".into())]],
        ];
        let rows = plan.rows(&read, 3, &mut Rng::new(7)).expect("rows");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][0], Value::Number("42".into()));
        assert_eq!(rows[2][0], Value::Number("44".into()));
        for row in &rows {
            assert!(
                matches!(&row[1], Value::Text(code) if code.len() == 5
                && code[..2].chars().all(|c| c.is_ascii_uppercase())
                && code[2..].chars().all(|c| c.is_ascii_digit())),
                "{:?}",
                row[1]
            );
            assert!(matches!(&row[2], Value::Number(id) if id == "4" || id == "7"));
            assert!(matches!(&row[3], Value::Text(s) if s == "active" || s == "retired"));
            // Within its domain's CHECK.
            assert!(matches!(&row[5], Value::Number(n)
                if n.contains('.') && n.parse::<f64>().is_ok_and(|n| n <= 2000.)));
            assert!(matches!(&row[6], Value::Composite(name, fields)
                if name == "hydro.geo_point" && fields.len() == 2));
        }
        let inserts = plan.inserts(&rows[..1], Quote::Needed);
        assert!(inserts[0].starts_with(
            "INSERT INTO hydro.stations (station_id, code, river_id, status, installed_on, level, location) VALUES (42, '"
        ));
        assert!(plan.csv(&rows).starts_with("station_id,code,river_id"));
        // No rivers: no stations.
        assert!(
            plan.rows(&[Vec::new(), Vec::new()], 3, &mut Rng::new(1))
                .is_err()
        );
    }

    #[test]
    fn parents_come_first() {
        let child = stations();
        let parent = TableDef {
            schema: "hydro".into(),
            name: "rivers".into(),
            ..TableDef::default()
        };
        assert_eq!(order(&[child, parent]), [1, 0]);
    }

    #[test]
    fn values_follow_the_dialect() {
        assert_eq!(
            Value::Timestamp("2024-05-06 07:08:09".into()).literal(Dialect::Oracle),
            "TIMESTAMP '2024-05-06 07:08:09'"
        );
        assert_eq!(
            Value::Timestamp("2024-05-06 07:08:09".into()).literal(Dialect::SqlServer),
            "'2024-05-06T07:08:09'"
        );
        assert_eq!(Value::Boolean(true).literal(Dialect::MySql), "1");
        assert_eq!(
            Value::Text("O'Neil".into()).literal(Dialect::Postgres),
            "'O''Neil'"
        );
        let column = column("status", "enum('on','off')", "");
        assert_eq!(
            kind(&column, Dialect::MySql, &[], true, 0),
            Some(Kind::Choice(vec!["on".into(), "off".into()]))
        );
    }
}
