//! Results' rows as a file: delimited text, an Excel workbook, JSON, XML or
//! text as the Text tab shows them, each with options of its own, in the
//! encoding and with the line breaks asked for. Several results go in one
//! file, or as CSV in a zip of a file each.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use encoding_rs::{EncoderResult, Encoding};
use serde::{Deserialize, Serialize};

use crate::result_grid::ResultGrid;

/// A choice the dialog lists by label.
pub trait Listed: Copy + PartialEq + Sized + 'static {
    const ALL: &'static [Self];

    fn label(self) -> &'static str;

    fn of_label(label: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|item| item.label() == label)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Csv,
    Excel,
    Json,
    Xml,
    Text,
}

impl Listed for Format {
    const ALL: &'static [Self] = &[
        Format::Csv,
        Format::Excel,
        Format::Json,
        Format::Xml,
        Format::Text,
    ];

    fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Excel => "Excel Workbook",
            Format::Json => "JSON",
            Format::Xml => "XML",
            Format::Text => "Text",
        }
    }
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Excel => "xlsx",
            Format::Json => "json",
            Format::Xml => "xml",
            Format::Text => "txt",
        }
    }

    /// Several results as CSV go in a zip.
    pub fn zipped(self, results: usize) -> bool {
        self == Format::Csv && results > 1
    }

    /// The file's extension for so many results.
    pub fn extension_for(self, results: usize) -> &'static str {
        match self.zipped(results) {
            true => "zip",
            false => self.extension(),
        }
    }

    pub fn of_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        if extension.eq_ignore_ascii_case("zip") {
            return Some(Format::Csv);
        }
        Self::ALL
            .iter()
            .copied()
            .find(|format| format.extension().eq_ignore_ascii_case(extension))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum LineBreak {
    Lf,
    CrLf,
}

impl Default for LineBreak {
    fn default() -> Self {
        if cfg!(windows) {
            LineBreak::CrLf
        } else {
            LineBreak::Lf
        }
    }
}

impl Listed for LineBreak {
    const ALL: &'static [Self] = &[LineBreak::Lf, LineBreak::CrLf];

    fn label(self) -> &'static str {
        match self {
            LineBreak::Lf => "LF (Linux, macOS)",
            LineBreak::CrLf => "CRLF (Windows)",
        }
    }
}

impl LineBreak {
    fn text(self) -> &'static str {
        match self {
            LineBreak::Lf => "\n",
            LineBreak::CrLf => "\r\n",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Delimiter {
    #[default]
    Comma,
    Semicolon,
    Tab,
    Space,
    Bar,
}

impl Listed for Delimiter {
    const ALL: &'static [Self] = &[
        Delimiter::Comma,
        Delimiter::Semicolon,
        Delimiter::Tab,
        Delimiter::Space,
        Delimiter::Bar,
    ];

    fn label(self) -> &'static str {
        match self {
            Delimiter::Comma => "Comma ( , )",
            Delimiter::Semicolon => "Semicolon ( ; )",
            Delimiter::Tab => "Tab",
            Delimiter::Space => "Space",
            Delimiter::Bar => "Vertical bar ( | )",
        }
    }
}

impl Delimiter {
    fn char(self) -> char {
        match self {
            Delimiter::Comma => ',',
            Delimiter::Semicolon => ';',
            Delimiter::Tab => '\t',
            Delimiter::Space => ' ',
            Delimiter::Bar => '|',
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum QuoteMark {
    #[default]
    Double,
    Single,
    None,
}

impl Listed for QuoteMark {
    const ALL: &'static [Self] = &[QuoteMark::Double, QuoteMark::Single, QuoteMark::None];

    fn label(self) -> &'static str {
        match self {
            QuoteMark::Double => "Double quote ( \" )",
            QuoteMark::Single => "Single quote ( ' )",
            QuoteMark::None => "None",
        }
    }
}

impl QuoteMark {
    fn char(self) -> Option<char> {
        match self {
            QuoteMark::Double => Some('"'),
            QuoteMark::Single => Some('\''),
            QuoteMark::None => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum JsonRows {
    #[default]
    Objects,
    Arrays,
}

impl Listed for JsonRows {
    const ALL: &'static [Self] = &[JsonRows::Objects, JsonRows::Arrays];

    fn label(self) -> &'static str {
        match self {
            JsonRows::Objects => "Objects, values by column name",
            JsonRows::Arrays => "Arrays, after the column names",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum XmlValues {
    #[default]
    Attributed,
    Named,
}

impl Listed for XmlValues {
    const ALL: &'static [Self] = &[XmlValues::Attributed, XmlValues::Named];

    fn label(self) -> &'static str {
        match self {
            XmlValues::Attributed => "Value elements with a column attribute",
            XmlValues::Named => "Elements named after their columns",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Csv {
    pub delimiter: Delimiter,
    pub quote: QuoteMark,
    pub column_names: bool,
    pub row_numbers: bool,
    /// What a NULL is written as.
    pub null: String,
}

impl Default for Csv {
    fn default() -> Self {
        Self {
            delimiter: Delimiter::Comma,
            quote: QuoteMark::Double,
            column_names: true,
            row_numbers: false,
            null: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Excel {
    pub sheet: String,
    pub column_names: bool,
    pub row_numbers: bool,
    /// What a NULL is written as; nothing leaves its cell empty.
    pub null: String,
    pub fit_columns: bool,
}

impl Default for Excel {
    fn default() -> Self {
        Self {
            sheet: "Results".into(),
            column_names: true,
            row_numbers: false,
            null: String::new(),
            fit_columns: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Json {
    pub rows: JsonRows,
    pub indent: bool,
}

impl Default for Json {
    fn default() -> Self {
        Self {
            rows: JsonRows::Objects,
            indent: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Xml {
    pub root: String,
    pub row: String,
    pub values: XmlValues,
    pub indent: bool,
    pub leave_out_nulls: bool,
}

impl Default for Xml {
    fn default() -> Self {
        Self {
            root: "rows".into(),
            row: "row".into(),
            values: XmlValues::Attributed,
            indent: true,
            leave_out_nulls: false,
        }
    }
}

/// The dialog's choices, kept for the next save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub format: Format,
    pub encoding: String,
    pub line_break: LineBreak,
    /// Where the last file went.
    pub folder: Option<PathBuf>,
    pub csv: Csv,
    pub excel: Excel,
    pub json: Json,
    pub xml: Xml,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Csv,
            encoding: ENCODINGS[0].into(),
            line_break: LineBreak::default(),
            folder: None,
            csv: Csv::default(),
            excel: Excel::default(),
            json: Json::default(),
            xml: Xml::default(),
        }
    }
}

/// The name before a note is the one files declare.
pub const ENCODINGS: &[&str] = &[
    "UTF-8",
    "UTF-8 with BOM",
    "UTF-16 LE",
    "UTF-16 BE",
    "US-ASCII",
    "ISO-8859-1 (Western European)",
    "ISO-8859-2 (Central European)",
    "ISO-8859-15 (Western European with €)",
    "Windows-1250 (Central European)",
    "Windows-1251 (Cyrillic)",
    "Windows-1252 (Western European)",
    "Windows-1253 (Greek)",
    "Windows-1254 (Turkish)",
    "Windows-1257 (Baltic)",
    "KOI8-R (Russian)",
    "IBM866 (DOS Cyrillic)",
    "Shift_JIS (Japanese)",
    "EUC-JP (Japanese)",
    "GBK (Simplified Chinese)",
    "GB18030 (Chinese)",
    "Big5 (Traditional Chinese)",
    "EUC-KR (Korean)",
];

/// The name a file declares the encoding by.
fn charset(encoding: &str) -> &str {
    match encoding {
        "UTF-8 with BOM" => "UTF-8",
        "UTF-16 LE" | "UTF-16 BE" => "UTF-16",
        other => other.split(" (").next().unwrap_or(other),
    }
}

/// `text` in `encoding`, and whether some characters had no place in it
/// and went as `?`. UTF-16 starts with its byte order mark.
pub fn encode(text: &str, encoding: &str) -> (Vec<u8>, bool) {
    let utf16 = |bom: [u8; 2], bytes: fn(u16) -> [u8; 2]| {
        let mut out = bom.to_vec();
        out.extend(text.encode_utf16().flat_map(bytes));
        (out, false)
    };
    match encoding {
        "UTF-8 with BOM" => {
            let mut out = vec![0xEF, 0xBB, 0xBF];
            out.extend_from_slice(text.as_bytes());
            (out, false)
        }
        "UTF-16 LE" => utf16([0xFF, 0xFE], u16::to_le_bytes),
        "UTF-16 BE" => utf16([0xFE, 0xFF], u16::to_be_bytes),
        "US-ASCII" => below(text, 0x80),
        // What the label names elsewhere is Windows-1252.
        _ if charset(encoding) == "ISO-8859-1" => below(text, 0x100),
        _ => match Encoding::for_label(charset(encoding).as_bytes()) {
            Some(encoding) if encoding != encoding_rs::UTF_8 => legacy(text, encoding),
            _ => (text.as_bytes().to_vec(), false),
        },
    }
}

/// One byte a character, those from `end` on as `?`.
fn below(text: &str, end: u32) -> (Vec<u8>, bool) {
    let mut lost = false;
    let out = text
        .chars()
        .map(|c| {
            if (c as u32) < end {
                c as u8
            } else {
                lost = true;
                b'?'
            }
        })
        .collect();
    (out, lost)
}

fn legacy(text: &str, encoding: &'static Encoding) -> (Vec<u8>, bool) {
    let mut encoder = encoding.new_encoder();
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    let mut lost = false;
    loop {
        let room = encoder
            .max_buffer_length_from_utf8_without_replacement(rest.len())
            .unwrap_or(rest.len() * 4 + 16);
        out.reserve(room);
        let (result, read) =
            encoder.encode_from_utf8_to_vec_without_replacement(rest, &mut out, true);
        rest = &rest[read..];
        match result {
            EncoderResult::InputEmpty => return (out, lost),
            EncoderResult::OutputFull => {}
            EncoderResult::Unmappable(_) => {
                lost = true;
                out.push(b'?');
            }
        }
    }
}

/// The first `limit` rows of each result as text; none for a workbook.
/// `page` is the Text tab as it shows them all, for text.
pub fn text(
    grids: &[&ResultGrid],
    page: Option<&str>,
    settings: &Settings,
    limit: usize,
) -> Option<String> {
    let end = settings.line_break.text();
    let rows = |grid: &ResultGrid| grid.counts().0.min(limit);
    Some(match settings.format {
        Format::Excel => return None,
        // A blank line between results.
        Format::Csv => grids
            .iter()
            .map(|grid| csv(grid, &settings.csv, rows(grid), end))
            .collect::<Vec<_>>()
            .join(end),
        Format::Json => {
            let parts: Vec<String> = grids
                .iter()
                .map(|grid| json(grid, &settings.json, rows(grid), end))
                .collect();
            let joined = match (parts.as_slice(), settings.json.indent) {
                ([one], _) => one.clone(),
                (many, true) => {
                    let indented: Vec<String> = many
                        .iter()
                        .map(|part| {
                            part.split(end)
                                .map(|line| format!("  {line}"))
                                .collect::<Vec<_>>()
                                .join(end)
                        })
                        .collect();
                    format!("[{end}{}{end}]", indented.join(&format!(",{end}")))
                }
                (many, false) => format!("[{}]", many.join(",")),
            };
            joined + end
        }
        Format::Xml => xml(
            grids,
            &settings.xml,
            &rows,
            end,
            charset(&settings.encoding),
        ),
        Format::Text => {
            let lines: Vec<String> = match page {
                Some(page) => page.lines().take(limit).map(str::to_owned).collect(),
                None => grids
                    .iter()
                    .flat_map(|grid| {
                        let table = grid.shown_table(limit);
                        crate::output_text::table_lines(&table)
                            .into_iter()
                            .chain([String::new()])
                    })
                    .collect(),
            };
            lines.join(end) + end
        }
    })
}

/// The rows shown, written to `path`; true when some characters had no
/// place in the encoding.
pub fn save(
    grids: &[&ResultGrid],
    page: Option<&str>,
    settings: &Settings,
    path: &Path,
) -> Result<bool, String> {
    if settings.format == Format::Excel {
        return write_xlsx(grids, &settings.excel, path).map(|()| false);
    }
    if settings.format.zipped(grids.len()) {
        return zip_csv(grids, settings, path).map_err(|err| err.to_string());
    }
    let text = text(grids, page, settings, usize::MAX).unwrap_or_default();
    let (bytes, lost) = encode(&text, &settings.encoding);
    std::fs::write(path, bytes).map_err(|err| err.to_string())?;
    Ok(lost)
}

/// A CSV file a result, named after the zip: `results-1.csv`.
fn zip_csv(
    grids: &[&ResultGrid],
    settings: &Settings,
    path: &Path,
) -> Result<bool, Box<dyn std::error::Error>> {
    use chrono::{Datelike, Timelike};
    use zip::write::SimpleFileOptions;
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("result");
    let now = chrono::Local::now();
    let time = zip::DateTime::from_date_and_time(
        now.year() as u16,
        now.month() as u8,
        now.day() as u8,
        now.hour() as u8,
        now.minute() as u8,
        now.second() as u8,
    )?;
    let options = SimpleFileOptions::default().last_modified_time(time);
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path)?);
    let mut lost = false;
    for (ix, grid) in grids.iter().enumerate() {
        zip.start_file(format!("{stem}-{}.csv", ix + 1), options)?;
        let text = csv(
            grid,
            &settings.csv,
            grid.counts().0,
            settings.line_break.text(),
        );
        let (bytes, missing) = encode(&text, &settings.encoding);
        lost |= missing;
        zip.write_all(&bytes)?;
    }
    zip.finish()?;
    Ok(lost)
}

/// A line a row, after the column names; a value with the delimiter, the
/// quote or a line break quoted.
fn csv(grid: &ResultGrid, options: &Csv, rows: usize, end: &str) -> String {
    let delimiter = options.delimiter.char();
    let quote = options.quote.char();
    let field = |value: &str| match quote {
        Some(q) if value.contains([delimiter, q, '\n', '\r']) => {
            format!("{q}{}{q}", value.replace(q, &format!("{q}{q}")))
        }
        _ => value.to_owned(),
    };
    let columns = grid.columns();
    let mut lines: Vec<Vec<String>> = Vec::new();
    if options.column_names {
        let numbers = options.row_numbers.then(|| "#".to_owned());
        lines.push(
            numbers
                .into_iter()
                .chain(columns.iter().map(|column| field(&column.name)))
                .collect(),
        );
    }
    for row in 0..rows {
        let number = options.row_numbers.then(|| (row + 1).to_string());
        lines.push(
            number
                .into_iter()
                .chain(
                    (0..columns.len())
                        .map(|col| field(grid.shown_value(row, col).unwrap_or(&options.null))),
                )
                .collect(),
        );
    }
    let mut text = String::new();
    for line in lines {
        text.push_str(&line.join(&delimiter.to_string()));
        text.push_str(end);
    }
    text
}

/// Column names that are each another's: a second `name` is `name_2`.
fn unique_names(grid: &ResultGrid) -> Vec<String> {
    let mut seen = HashSet::new();
    grid.columns()
        .iter()
        .map(|column| {
            let mut name = column.name.clone();
            let mut n = 1;
            while !seen.insert(name.clone()) {
                n += 1;
                name = format!("{}_{n}", column.name);
            }
            name
        })
        .collect()
}

/// A value as JSON: numbers of numeric columns and booleans as such, NULL
/// as null.
fn json_value(grid: &ResultGrid, row: usize, col: usize) -> String {
    let string = |text: &str| serde_json::to_string(text).unwrap_or_default();
    match grid.shown_value(row, col) {
        None => "null".into(),
        Some(text) if grid.numeric(col) && json_number(text) => text.to_owned(),
        Some(text @ ("true" | "false")) if matches!(grid.columns()[col].sql_type, 16 | -7) => {
            text.to_owned()
        }
        Some(text) => string(text),
    }
}

/// Written as a JSON number, digit for digit.
fn json_number(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let text = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(at) => (&text[..at], Some(&text[at + 1..])),
        None => (text, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (mantissa, None),
    };
    digits(whole)
        && (whole == "0" || !whole.starts_with('0'))
        && fraction.is_none_or(digits)
        && exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
}

fn json(grid: &ResultGrid, options: &Json, rows: usize, end: &str) -> String {
    let string = |text: &str| serde_json::to_string(text).unwrap_or_default();
    let names: Vec<String> = unique_names(grid).iter().map(|name| string(name)).collect();
    let cols = 0..names.len();
    // Each level of a list: its opening, what goes between items, its close.
    let (open, between, colon) = match options.indent {
        true => (end.to_owned(), format!(",{end}"), ": "),
        false => (String::new(), ",".to_owned(), ":"),
    };
    let pad = |level: usize| match options.indent {
        true => "  ".repeat(level),
        false => String::new(),
    };
    let list = |items: Vec<String>, level: usize, brackets: [&str; 2]| -> String {
        if items.is_empty() {
            return format!("{}{}", brackets[0], brackets[1]);
        }
        let inner = pad(level + 1);
        let items: Vec<String> = items
            .into_iter()
            .map(|item| format!("{inner}{item}"))
            .collect();
        format!(
            "{}{open}{}{open}{}{}",
            brackets[0],
            items.join(&between),
            pad(level),
            brackets[1]
        )
    };
    match options.rows {
        JsonRows::Objects => list(
            (0..rows)
                .map(|row| {
                    let fields = cols
                        .clone()
                        .map(|col| format!("{}{colon}{}", names[col], json_value(grid, row, col)))
                        .collect();
                    list(fields, 1, ["{", "}"])
                })
                .collect(),
            0,
            ["[", "]"],
        ),
        // The rows' values on a line each.
        JsonRows::Arrays => {
            let comma = if options.indent { ", " } else { "," };
            let line = |values: Vec<String>| format!("[{}]", values.join(comma));
            let rows: Vec<String> = (0..rows)
                .map(|row| line(cols.clone().map(|col| json_value(grid, row, col)).collect()))
                .collect();
            list(
                vec![
                    format!("\"columns\"{colon}{}", line(names.clone())),
                    format!("\"rows\"{colon}{}", list(rows, 1, ["[", "]"])),
                ],
                0,
                ["{", "}"],
            )
        }
    }
}

/// XML 1.0 takes no control characters but tab and line breaks.
fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// `name` made an element name: what an element name cannot have as `_`.
fn xml_name(name: &str, otherwise: &str) -> String {
    let name: String = name
        .trim()
        .chars()
        .map(
            |c| match c.is_alphanumeric() || matches!(c, '_' | '-' | '.') {
                true => c,
                false => '_',
            },
        )
        .collect();
    match name.chars().next() {
        None => otherwise.to_owned(),
        Some(first) if first.is_alphabetic() || first == '_' => name,
        Some(_) => format!("_{name}"),
    }
}

/// Several results go under one `results` element.
fn xml(
    grids: &[&ResultGrid],
    options: &Xml,
    rows: &dyn Fn(&ResultGrid) -> usize,
    end: &str,
    charset: &str,
) -> String {
    let line = if options.indent { end } else { "" };
    let mut out = format!("<?xml version=\"1.0\" encoding=\"{charset}\"?>{end}");
    match grids {
        [one] => out.push_str(&xml_rows(one, options, rows(one), line, "")),
        many => {
            let pad = if options.indent { "  " } else { "" };
            out.push_str(&format!("<results>{line}"));
            for grid in many {
                out.push_str(&xml_rows(grid, options, rows(grid), line, pad));
            }
            out.push_str(&format!("</results>{line}"));
        }
    }
    if !out.ends_with(end) {
        out.push_str(end);
    }
    out
}

/// One result's rows, each line after `pad`.
fn xml_rows(grid: &ResultGrid, options: &Xml, rows: usize, line: &str, pad: &str) -> String {
    let (row_pad, value_pad) = match options.indent {
        true => (format!("{pad}  "), format!("{pad}    ")),
        false => (String::new(), String::new()),
    };
    let root = xml_name(&options.root, "rows");
    let row_name = xml_name(&options.row, "row");
    let names: Vec<String> = unique_names(grid)
        .iter()
        .map(|name| match options.values {
            XmlValues::Named => xml_name(name, "value"),
            XmlValues::Attributed => xml_escape(name),
        })
        .collect();
    let mut out = format!("{pad}<{root}>{line}");
    for row in 0..rows {
        out.push_str(&format!("{row_pad}<{row_name}>{line}"));
        for (col, name) in names.iter().enumerate() {
            let (open, close) = match options.values {
                XmlValues::Named => (name.clone(), name.as_str()),
                XmlValues::Attributed => (format!("value column=\"{name}\""), "value"),
            };
            match grid.shown_value(row, col) {
                Some(value) => out.push_str(&format!(
                    "{value_pad}<{open}>{}</{close}>{line}",
                    xml_escape(value)
                )),
                None if options.leave_out_nulls => {}
                None => out.push_str(&format!("{value_pad}<{open} null=\"true\"/>{line}")),
            }
        }
        out.push_str(&format!("{row_pad}</{row_name}>{line}"));
    }
    out.push_str(&format!("{pad}</{root}>{line}"));
    out
}

/// A sheet a result: the column names in bold, numbers of numeric columns
/// as numbers. Several sheets are numbered after the name.
fn write_xlsx(grids: &[&ResultGrid], options: &Excel, path: &Path) -> Result<(), String> {
    use rust_xlsxwriter::Workbook;
    let mut workbook = Workbook::new();
    let failed = |err: rust_xlsxwriter::XlsxError| err.to_string();
    let base: String = options.sheet.trim().chars().take(27).collect();
    for (ix, grid) in grids.iter().enumerate() {
        let sheet = workbook.add_worksheet();
        let name = match (grids.len(), base.is_empty()) {
            (1, false) => base.clone(),
            (1, true) => String::new(),
            (_, false) => format!("{base} {}", ix + 1),
            (_, true) => format!("Sheet{}", ix + 1),
        };
        if !name.is_empty() {
            sheet.set_name(&name).map_err(failed)?;
        }
        write_sheet(sheet, grid, options).map_err(failed)?;
    }
    workbook.save(path).map_err(failed)
}

fn write_sheet(
    sheet: &mut rust_xlsxwriter::Worksheet,
    grid: &ResultGrid,
    options: &Excel,
) -> Result<(), rust_xlsxwriter::XlsxError> {
    use rust_xlsxwriter::Format;
    let failed = |err: rust_xlsxwriter::XlsxError| err;
    let bold = Format::new().set_bold();
    let first = options.row_numbers as u16;
    let top = options.column_names as u32;
    if options.column_names {
        if options.row_numbers {
            sheet
                .write_string_with_format(0, 0, "#", &bold)
                .map_err(failed)?;
        }
        for (col, column) in grid.columns().iter().enumerate() {
            sheet
                .write_string_with_format(0, first + col as u16, &column.name, &bold)
                .map_err(failed)?;
        }
        sheet.set_freeze_panes(1, 0).map_err(failed)?;
    }
    for row in 0..grid.counts().0 {
        let at = top + row as u32;
        if options.row_numbers {
            sheet
                .write_number(at, 0, (row + 1) as f64)
                .map_err(failed)?;
        }
        for col in 0..grid.columns().len() {
            let to = first + col as u16;
            match grid.shown_value(row, col) {
                None if options.null.is_empty() => continue,
                None => sheet.write_string(at, to, &options.null),
                Some(value) => match value.parse::<f64>() {
                    Ok(number) if grid.numeric(col) => sheet.write_number(at, to, number),
                    _ => sheet.write_string(at, to, value),
                },
            }
            .map_err(failed)?;
        }
    }
    if options.fit_columns {
        sheet.autofit();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use wds_jdbc::{Column, ResultTable};

    use super::*;

    fn grid() -> ResultGrid {
        let column = |name: &str, sql_type: i32| Column {
            name: name.into(),
            sql_type,
            ..Column::default()
        };
        ResultGrid::new(ResultTable {
            columns: vec![column("name", 12), column("note", 12), column("km", 2)],
            rows: vec![
                vec![
                    Some("Duna".into()),
                    Some("long, \"blue\"".into()),
                    Some("2850.5".into()),
                ],
                vec![Some("Tisza".into()), None, Some("962".into())],
            ],
            truncated: false,
        })
    }

    fn settings(format: Format) -> Settings {
        Settings {
            format,
            line_break: LineBreak::CrLf,
            ..Settings::default()
        }
    }

    fn text_of(settings: &Settings) -> String {
        text(&[&grid()], None, settings, usize::MAX).expect("text")
    }

    /// The second result: one row of other columns.
    fn other() -> ResultGrid {
        ResultGrid::new(ResultTable {
            columns: vec![Column {
                name: "total".into(),
                sql_type: 4,
                ..Column::default()
            }],
            rows: vec![vec![Some("7".into())]],
            truncated: false,
        })
    }

    fn two(format: Format) -> String {
        let (first, second) = (grid(), other());
        text(&[&first, &second], None, &settings(format), usize::MAX).expect("text")
    }

    #[test]
    fn several_results_go_in_one_document() {
        let json: serde_json::Value = serde_json::from_str(&two(Format::Json)).expect("JSON");
        assert_eq!(json[0][1]["name"], "Tisza");
        assert_eq!(json[1][0]["total"], 7);
        let xml = two(Format::Xml);
        assert!(xml.contains("<results>\r\n  <rows>\r\n    <row>"), "{xml}");
        assert_eq!(xml.matches("<rows>").count(), 2);
        assert!(xml.ends_with("</results>\r\n"));
        let csv = two(Format::Csv);
        assert!(csv.ends_with("962\r\n\r\ntotal\r\n7\r\n"), "{csv}");
    }

    #[test]
    fn text_is_as_the_text_tab_shows_it() {
        let text_tab = two(Format::Text);
        assert!(text_tab.starts_with("name "), "{text_tab}");
        assert!(text_tab.contains("Tisza"));
        assert!(text_tab.contains("total"));
        let page = "first line\nsecond line";
        let mut settings = settings(Format::Text);
        settings.line_break = LineBreak::Lf;
        let shown = text(&[&grid()], Some(page), &settings, usize::MAX).expect("text");
        assert_eq!(shown, "first line\nsecond line\n");
    }

    #[test]
    fn several_csv_files_go_in_a_zip() {
        let dir = std::env::temp_dir().join(format!("wds-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("results.zip");
        let (first, second) = (grid(), other());
        save(&[&first, &second], None, &settings(Format::Csv), &path).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
        let names: Vec<String> = zip
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        assert_eq!(names, ["results-1.csv", "results-2.csv"]);
        let mut second_file = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("results-2.csv").unwrap(), &mut second_file)
            .unwrap();
        assert_eq!(second_file, "total\r\n7\r\n");
        let workbook = dir.join("results.xlsx");
        save(
            &[&first, &second],
            None,
            &settings(Format::Excel),
            &workbook,
        )
        .unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&workbook).unwrap()).unwrap();
        let mut sheets = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("xl/workbook.xml").unwrap(), &mut sheets)
            .unwrap();
        assert!(sheets.contains("name=\"Results 1\"") && sheets.contains("name=\"Results 2\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn csv_quotes_what_needs_it() {
        assert_eq!(
            text_of(&settings(Format::Csv)),
            "name,note,km\r\nDuna,\"long, \"\"blue\"\"\",2850.5\r\nTisza,,962\r\n"
        );
    }

    #[test]
    fn csv_takes_its_options() {
        let mut settings = settings(Format::Csv);
        settings.line_break = LineBreak::Lf;
        settings.csv = Csv {
            delimiter: Delimiter::Semicolon,
            quote: QuoteMark::Single,
            column_names: false,
            row_numbers: true,
            null: "(null)".into(),
        };
        assert_eq!(
            text_of(&settings),
            "1;Duna;long, \"blue\";2850.5\n2;Tisza;(null);962\n"
        );
    }

    #[test]
    fn the_filter_keeps_rows_with_its_text() {
        let mut grid = grid();
        grid.set_filter("BLUE");
        assert_eq!(grid.counts(), (1, 2));
        let csv = text(&[&grid], None, &settings(Format::Csv), usize::MAX).expect("text");
        assert_eq!(
            csv,
            "name,note,km\r\nDuna,\"long, \"\"blue\"\"\",2850.5\r\n"
        );
        grid.set_filter(" ");
        assert_eq!(grid.counts(), (2, 2));
    }

    #[test]
    fn json_objects_keep_the_column_order() {
        let text = text_of(&settings(Format::Json));
        let rows: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(rows[0]["note"], "long, \"blue\"");
        assert_eq!(rows[0]["km"], 2850.5);
        assert!(rows[1]["note"].is_null());
        assert!(text.find("\"name\"") < text.find("\"note\""));
        assert!(text.contains("\r\n    \"km\": 962\r\n"));
    }

    #[test]
    fn json_arrays_follow_the_column_names() {
        let mut settings = settings(Format::Json);
        settings.json = Json {
            rows: JsonRows::Arrays,
            indent: false,
        };
        assert_eq!(
            text_of(&settings),
            "{\"columns\":[\"name\",\"note\",\"km\"],\"rows\":[[\"Duna\",\"long, \\\"blue\\\"\",2850.5],[\"Tisza\",null,962]]}\r\n"
        );
    }

    #[test]
    fn json_numbers_are_kept_digit_for_digit() {
        assert!(json_number("12345678901234567890.10"));
        assert!(json_number("-1.5E+3"));
        assert!(!json_number(".5"));
        assert!(!json_number("012"));
        assert!(!json_number("NaN"));
    }

    #[test]
    fn xml_has_an_element_a_row() {
        let text = text_of(&settings(Format::Xml));
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<rows>\r\n"));
        assert!(text.contains("<value column=\"note\">long, &quot;blue&quot;</value>"));
        assert!(text.contains("<value column=\"note\" null=\"true\"/>"));
        assert_eq!(text.matches("<row>").count(), 2);
    }

    #[test]
    fn xml_elements_can_be_named_after_columns() {
        let mut settings = settings(Format::Xml);
        settings.encoding = "Windows-1250 (Central European)".into();
        settings.xml = Xml {
            root: "rivers".into(),
            row: "1 river".into(),
            values: XmlValues::Named,
            indent: false,
            leave_out_nulls: true,
        };
        assert_eq!(
            text_of(&settings),
            "<?xml version=\"1.0\" encoding=\"Windows-1250\"?>\r\n<rivers>\
             <_1_river><name>Duna</name><note>long, &quot;blue&quot;</note><km>2850.5</km></_1_river>\
             <_1_river><name>Tisza</name><km>962</km></_1_river></rivers>\r\n"
        );
    }

    #[test]
    fn encodings_write_their_bytes() {
        assert_eq!(
            encode("Ő€", "UTF-8 with BOM").0,
            b"\xEF\xBB\xBF\xC5\x90\xE2\x82\xAC"
        );
        assert_eq!(encode("Ő", "UTF-16 LE").0, b"\xFF\xFE\x50\x01");
        assert_eq!(encode("Ő", "UTF-16 BE").0, b"\xFE\xFF\x01\x50");
        assert_eq!(
            encode("Ő", "Windows-1250 (Central European)"),
            (vec![0xD5], false)
        );
        assert_eq!(
            encode("Ő", "ISO-8859-2 (Central European)"),
            (vec![0xD5], false)
        );
        assert_eq!(
            encode("éŐ", "ISO-8859-1 (Western European)"),
            (vec![0xE9, b'?'], true)
        );
        assert_eq!(encode("aé", "US-ASCII"), (b"a?".to_vec(), true));
        assert_eq!(
            encode("a€b", "Windows-1251 (Cyrillic)"),
            (vec![b'a', 0x88, b'b'], false)
        );
        assert_eq!(
            encode("aŐb", "Windows-1252 (Western European)"),
            (b"a?b".to_vec(), true)
        );
    }
}
