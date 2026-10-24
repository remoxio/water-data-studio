//! Binary, LOB and XML values the Query Analyzer does not read whole: the
//! grid shows a placeholder, and the value is read again when opened, by
//! its row's primary key where the driver tells the table, or else by
//! running a query that only reads again.

use gpui_kit::ImageFormat;
use wds_catalog::data_compare::{ValueKind, literal, primary_key, table_columns};
use wds_catalog::sql_edit::{Syntax, reads_only};
use wds_catalog::{Dialect, Quote};
use wds_jdbc::{Column, Connection, Value, ValueAt, ValueData};

use crate::value_viewer;

/// The most of a picture read to show it.
const PICTURE_LIMIT: usize = 32 << 20;
/// The most characters of a text read to show it.
const TEXT_LIMIT: usize = 4 << 20;
/// The most bytes of other binary values read to show them in hex.
const HEX_LIMIT: usize = 64 << 10;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Binary,
    Text,
    Xml,
}

/// A value as [`wds_jdbc::Values::Summary`] reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub kind: Kind,
    /// In bytes or characters; `None` where the driver does not tell.
    pub size: Option<u64>,
    pub start: Vec<u8>,
}

impl Summary {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, ':');
        let kind = match parts.next()? {
            "binary" => Kind::Binary,
            "text" => Kind::Text,
            "xml" => Kind::Xml,
            _ => return None,
        };
        let size: i64 = parts.next()?.parse().ok()?;
        let hex = parts.next()?;
        let start = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
            .collect::<Option<Vec<u8>>>()?;
        Some(Self {
            kind,
            size: u64::try_from(size).ok(),
            start,
        })
    }

    pub fn picture(&self) -> Option<ImageFormat> {
        match self.kind {
            Kind::Binary => value_viewer::picture(&self.start),
            _ => None,
        }
    }

    /// A short value, which the summary holds whole: binary as `0x` and
    /// hex; pictures are never short enough to show so.
    pub fn short(&self) -> Option<String> {
        if self.kind != Kind::Binary {
            let text = std::str::from_utf8(&self.start).ok()?;
            return (self.size == Some(text.encode_utf16().count() as u64)).then(|| text.into());
        }
        let whole = self.size == Some(self.start.len() as u64);
        (whole && self.picture().is_none()).then(|| {
            let hex: String = self.start.iter().map(|b| format!("{b:02X}")).collect();
            format!("0x{hex}")
        })
    }

    /// What the grid shows in its place.
    pub fn placeholder(&self) -> String {
        let size = |text: fn(u64) -> String| {
            self.size
                .map(|size| format!(", {}", text(size)))
                .unwrap_or_default()
        };
        let bytes = |size: u64| value_viewer::size_text(size as usize);
        match (self.kind, self.picture()) {
            (Kind::Binary, Some(format)) => {
                let name = value_viewer::extension(format).to_uppercase();
                format!("<{name} image{}>", size(bytes))
            }
            (Kind::Binary, None) => format!("<binary{}>", size(bytes)),
            (Kind::Text, _) => format!("<text{}>", size(characters)),
            (Kind::Xml, _) => format!("<XML{}>", size(characters)),
        }
    }

    /// How much of the value to read to show it.
    fn limit(&self) -> usize {
        match (self.kind, self.picture()) {
            (Kind::Binary, Some(_)) => PICTURE_LIMIT,
            (Kind::Binary, None) => HEX_LIMIT,
            _ => TEXT_LIMIT,
        }
    }

    /// Whether `value` may be the one summed up.
    fn fits(&self, value: Option<&Value>) -> bool {
        let Some(value) = value else {
            return false;
        };
        let read = match &value.data {
            ValueData::Bytes(bytes) => bytes.as_slice(),
            ValueData::Text(text) => text.as_bytes(),
        };
        let start = read.starts_with(&self.start) || self.start.starts_with(read);
        start && self.size.is_none_or(|size| value.size == size as i64)
    }
}

fn characters(count: u64) -> String {
    match count {
        1 => "1 character".into(),
        n if n < 1_000_000 => format!("{n} characters"),
        n => format!("{:.1} million characters", n as f64 / 1e6),
    }
}

/// Which statement a result came from, and which of its result sets it is.
#[derive(Debug, Clone)]
pub struct Origin {
    pub sql: String,
    pub result: usize,
}

/// A value to read again: the result's columns and the row's values, the
/// large ones `None`.
pub struct Request {
    pub origin: Origin,
    pub row: usize,
    pub column: usize,
    pub summary: Summary,
    pub columns: Vec<Column>,
    pub values: Vec<Option<String>>,
    pub dialect: Option<Dialect>,
}

/// Reads the value again, as much of it as is shown; where it was read,
/// to save it whole from there.
pub fn read(conn: &Connection, request: &Request) -> Result<(Option<Value>, ValueAt), String> {
    let limit = request.summary.limit();
    if let Some(at) = by_key(conn, request)
        && let Ok(Some(value)) = conn.read_value(&at, limit)
    {
        return Ok((Some(value), at));
    }
    if !reads_only(&request.origin.sql, Syntax::of(request.dialect)) {
        return Err("The value can be read again only from a table with a primary key, or by running again a query that only reads. Run the query with the value's table and key.".into());
    }
    let at = ValueAt {
        sql: request.origin.sql.clone(),
        result: request.origin.result,
        row: request.row,
        column: request.column,
    };
    let value = conn.read_value(&at, limit).map_err(|err| err.to_string())?;
    if !request.summary.fits(value.as_ref()) {
        return Err("The query no longer gives the same value in this row: it changed, or the rows come in another order. Run the query again.".into());
    }
    Ok((value, at))
}

/// Where the value is, by its row's primary key; `None` when the driver
/// does not tell the table or the result lacks the key.
fn by_key(conn: &Connection, request: &Request) -> Option<ValueAt> {
    let dialect = request.dialect?;
    let source = &request.columns.get(request.column)?.source;
    let (table, column) = (source.table.trim(), source.column.trim());
    if table.is_empty() || column.is_empty() {
        return None;
    }
    let schema = match (source.schema.trim(), source.catalog.trim()) {
        ("", "") if dialect == Dialect::Sqlite => "main",
        ("", "") => return None,
        ("", catalog) => catalog,
        (schema, _) => schema,
    };
    let described = conn.query(dialect.data_columns(), &[schema, table]).ok()?;
    let key = primary_key(&table_columns(&described.rows));
    if key.is_empty() {
        return None;
    }
    let mut conditions = Vec::new();
    for name in &key {
        let ix = request.columns.iter().position(|c| {
            c.source.table.trim() == table && c.source.column.trim().eq_ignore_ascii_case(name)
        })?;
        let c = &request.columns[ix];
        let kind = ValueKind::of_sql_type(c.sql_type);
        // Dates and the like compare with text differently on each server.
        let plain = match kind {
            ValueKind::Number | ValueKind::Boolean => true,
            ValueKind::Text => matches!(c.sql_type, 1 | 12 | -1 | -9 | -15 | -16),
            ValueKind::Binary => false,
        };
        let value = request.values.get(ix)?.as_deref();
        if !plain || value.is_none() {
            return None;
        }
        conditions.push(format!(
            "{} = {}",
            dialect.name(name, Quote::Needed),
            literal(value, kind, dialect)
        ));
    }
    let sql = format!(
        "SELECT {} FROM {} WHERE {}",
        dialect.name(column, Quote::Needed),
        dialect.qualified(schema, table, Quote::Needed),
        conditions.join(" AND ")
    );
    Some(ValueAt {
        sql,
        result: 0,
        row: 0,
        column: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::{Kind, Summary};

    #[test]
    fn summaries_and_their_placeholders() {
        let png = Summary::parse("binary:4931:89504E470D0A1A0A").unwrap();
        assert_eq!(png.kind, Kind::Binary);
        assert_eq!(png.placeholder(), "<PNG image, 4.8 KB>");
        assert_eq!(png.short(), None);
        let short = Summary::parse("binary:3:0A0B0C").unwrap();
        assert_eq!(short.short().as_deref(), Some("0x0A0B0C"));
        let long = Summary::parse("binary:40:0A0B0C").unwrap();
        assert_eq!(long.short(), None);
        assert_eq!(long.placeholder(), "<binary, 40 bytes>");
        let json = Summary::parse("text:9:7B2261223A5B315D7D").unwrap();
        assert_eq!(json.short().as_deref(), Some("{\"a\":[1]}"));
        let xml = Summary::parse("xml:1234:3C613E").unwrap();
        assert_eq!(xml.short(), None);
        assert_eq!(xml.placeholder(), "<XML, 1234 characters>");
        let clob = Summary::parse("text:-1:").unwrap();
        assert_eq!(clob.size, None);
        assert_eq!(clob.placeholder(), "<text>");
        assert_eq!(
            Summary::parse("text:2500000:").unwrap().placeholder(),
            "<text, 2.5 million characters>"
        );
        for text in ["", "binary", "binary:x:", "blob:1:00", "binary:1:0", "****"] {
            assert_eq!(Summary::parse(text), None, "{text}");
        }
    }
}
