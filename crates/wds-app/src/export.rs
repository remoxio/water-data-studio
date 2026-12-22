//! Results' rows as a file: delimited text, an Excel workbook, JSON, XML or
//! text as the Text tab shows them, each with options of its own, in the
//! encoding and with the line breaks asked for. Several results go in one
//! file, or as CSV in a zip of a file each. Export Data writes tables the
//! same ways, and as INSERT statements, a chunk of rows at a time.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use encoding_rs::{EncoderResult, Encoding};
use serde::{Deserialize, Serialize};
use wds_catalog::data_compare::DataColumn;
use wds_catalog::{Dialect, Quote, Row, data_export};
use wds_jdbc::{Column, ResultTable};

use crate::result_grid::ResultGrid;
use crate::value_format::{self, Values};

/// The most rows an Excel sheet holds, its header among them.
const SHEET_ROWS: usize = 1_048_576;
/// The most text a Query Analyzer is given.
const QUERY_TEXT: usize = 32 << 20;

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
    /// Export Data's own.
    Sql,
}

impl Listed for Format {
    const ALL: &'static [Self] = &[
        Format::Csv,
        Format::Excel,
        Format::Json,
        Format::Xml,
        Format::Text,
        Format::Sql,
    ];

    fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Excel => "Excel Workbook",
            Format::Json => "JSON",
            Format::Xml => "XML",
            Format::Text => "Text",
            Format::Sql => "SQL INSERT Statements",
        }
    }
}

impl Format {
    /// What Save Results offers.
    pub const SAVED: &'static [Self] = &[
        Format::Csv,
        Format::Excel,
        Format::Json,
        Format::Xml,
        Format::Text,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Excel => "xlsx",
            Format::Json => "json",
            Format::Xml => "xml",
            Format::Text => "txt",
            Format::Sql => "sql",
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

/// What ends a statement in a script.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Separator {
    /// As Settings › Scripts has it for the dialect.
    #[default]
    Options,
    Semicolon,
    Go,
    Slash,
}

impl Listed for Separator {
    const ALL: &'static [Self] = &[
        Separator::Options,
        Separator::Semicolon,
        Separator::Go,
        Separator::Slash,
    ];

    fn label(self) -> &'static str {
        match self {
            Separator::Options => "As Settings › Scripts sets it",
            Separator::Semicolon => "Semicolon ( ; )",
            Separator::Go => "GO on a line of its own",
            Separator::Slash => "Slash ( / ) on a line of its own",
        }
    }
}

impl Separator {
    /// The separator line, empty for `;`; `options` is the dialect's own.
    pub fn text(self, options: String) -> String {
        match self {
            Separator::Options => options,
            Separator::Semicolon => String::new(),
            Separator::Go => "GO".into(),
            Separator::Slash => "/".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sql {
    /// Each table's CREATE first, its foreign keys and triggers after its
    /// rows.
    pub create: bool,
    /// Names with their schema.
    pub qualify: bool,
    pub rows_per_insert: usize,
    pub separator: Separator,
    /// Rows in a transaction of their own, and a batch; none for 0.
    pub commit_every: usize,
}

impl Default for Sql {
    fn default() -> Self {
        Self {
            create: true,
            qualify: true,
            rows_per_insert: 1,
            separator: Separator::Options,
            commit_every: 0,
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
    pub sql: Sql,
    /// How CSV, text and workbooks write dates, times and decimals.
    pub values: Values,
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
            sql: Sql::default(),
            values: Values::default(),
        }
    }
}

impl Settings {
    pub fn end(&self) -> &'static str {
        self.line_break.text()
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

/// The byte order mark `encode` starts a text in `encoding` with.
fn bom(encoding: &str) -> usize {
    match encoding {
        "UTF-8 with BOM" => 3,
        "UTF-16 LE" | "UTF-16 BE" => 2,
        _ => 0,
    }
}

/// `bytes` read as `encoding`, or as the byte order mark they start with
/// says, and whether some bytes were not of it.
pub fn decode(bytes: &[u8], encoding: &str) -> (String, bool) {
    if let Some((found, bom)) = Encoding::for_bom(bytes) {
        let (text, errors) = found.decode_without_bom_handling(&bytes[bom..]);
        return (text.into_owned(), errors);
    }
    let found = match encoding {
        "UTF-16 LE" => encoding_rs::UTF_16LE,
        "UTF-16 BE" => encoding_rs::UTF_16BE,
        other => Encoding::for_label(charset(other).as_bytes()).unwrap_or(encoding_rs::UTF_8),
    };
    let (text, errors) = found.decode_without_bom_handling(bytes);
    (text.into_owned(), errors)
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

/// The grids' first `limit` rows with dates, times and decimals as
/// `settings` write them, when not as the database gives them: CSV and
/// text only.
fn formatted(grids: &[&ResultGrid], settings: &Settings, limit: usize) -> Option<Vec<ResultGrid>> {
    let own = matches!(settings.format, Format::Csv | Format::Text);
    (own && !settings.values.as_given()).then(|| {
        grids
            .iter()
            .map(|grid| {
                let mut table = grid.shown_table(limit);
                value_format::apply(&mut table, &settings.values);
                ResultGrid::new(table)
            })
            .collect()
    })
}

/// The first `limit` rows of each result as text; none for a workbook.
/// `page` is the Text tab as it shows them all, for text.
pub fn text(
    grids: &[&ResultGrid],
    page: Option<&str>,
    settings: &Settings,
    limit: usize,
) -> Option<String> {
    let owned = formatted(grids, settings, limit);
    let refs: Vec<&ResultGrid>;
    let (grids, page) = match &owned {
        Some(owned) => {
            refs = owned.iter().collect();
            (&refs[..], None)
        }
        None => (grids, page),
    };
    let end = settings.line_break.text();
    let rows = |grid: &ResultGrid| grid.counts().0.min(limit);
    Some(match settings.format {
        Format::Excel | Format::Sql => return None,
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
        return write_xlsx(grids, &settings.excel, &settings.values, path).map(|()| false);
    }
    if settings.format.zipped(grids.len()) {
        let owned = formatted(grids, settings, usize::MAX);
        let refs: Vec<&ResultGrid> = owned.iter().flatten().collect();
        let grids = if owned.is_some() { &refs[..] } else { grids };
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
    use zip::write::SimpleFileOptions;
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("result");
    let options = SimpleFileOptions::default().last_modified_time(zip_now());
    let mut zip = zip::ZipWriter::new(File::create(path)?);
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

/// A value as a field; one with the delimiter, the quote or a line break
/// quoted.
fn csv_field(value: &str, delimiter: char, quote: Option<char>) -> String {
    match quote {
        Some(q) if value.contains([delimiter, q, '\n', '\r']) => {
            format!("{q}{}{q}", value.replace(q, &format!("{q}{q}")))
        }
        _ => value.to_owned(),
    }
}

/// The line of column names, when the options want one.
fn csv_header(columns: &[Column], options: &Csv, end: &str) -> String {
    if !options.column_names {
        return String::new();
    }
    let (delimiter, quote) = (options.delimiter.char(), options.quote.char());
    let names: Vec<String> = options
        .row_numbers
        .then(|| "#".to_owned())
        .into_iter()
        .chain(columns.iter().map(|c| csv_field(&c.name, delimiter, quote)))
        .collect();
    names.join(&delimiter.to_string()) + end
}

/// A line a row; their numbers count on from `first`.
fn csv_rows(grid: &ResultGrid, options: &Csv, rows: usize, first: usize, end: &str) -> String {
    let (delimiter, quote) = (options.delimiter.char(), options.quote.char());
    let mut text = String::new();
    for row in 0..rows {
        let number = options.row_numbers.then(|| (first + row).to_string());
        let line: Vec<String> = number
            .into_iter()
            .chain((0..grid.columns().len()).map(|col| {
                let value = grid.shown_value(row, col).unwrap_or(&options.null);
                csv_field(value, delimiter, quote)
            }))
            .collect();
        text.push_str(&line.join(&delimiter.to_string()));
        text.push_str(end);
    }
    text
}

/// A line a row, after the column names.
fn csv(grid: &ResultGrid, options: &Csv, rows: usize, end: &str) -> String {
    csv_header(grid.columns(), options, end) + &csv_rows(grid, options, rows, 1, end)
}

/// Column names that are each another's: a second `name` is `name_2`.
fn unique_names(columns: &[Column]) -> Vec<String> {
    let mut seen = HashSet::new();
    columns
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

/// How JSON lists are laid out: an item a line, indented a level deeper
/// than the list, or all on one line.
#[derive(Clone, Copy)]
struct JsonLayout<'a> {
    indent: bool,
    end: &'a str,
}

impl JsonLayout<'_> {
    fn pad(self, level: usize) -> String {
        match self.indent {
            true => "  ".repeat(level),
            false => String::new(),
        }
    }

    /// What goes before the item at `index` of a list at `level`.
    fn item(self, index: usize, level: usize) -> String {
        let line = if self.indent { self.end } else { "" };
        let comma = if index == 0 { "" } else { "," };
        format!("{comma}{line}{}", self.pad(level + 1))
    }

    /// A list's closing bracket, after `items` items.
    fn close(self, items: usize, level: usize, bracket: &str) -> String {
        match items > 0 && self.indent {
            true => format!("{}{}{bracket}", self.end, self.pad(level)),
            false => bracket.to_owned(),
        }
    }

    fn colon(self) -> &'static str {
        if self.indent { ": " } else { ":" }
    }

    fn comma(self) -> &'static str {
        if self.indent { ", " } else { "," }
    }
}

/// The column names as JSON strings.
fn json_names(columns: &[Column]) -> Vec<String> {
    unique_names(columns)
        .iter()
        .map(|name| serde_json::to_string(name).unwrap_or_default())
        .collect()
}

/// A row at `level`: an object of its values by column name, or an array
/// of them on one line.
fn json_row(
    grid: &ResultGrid,
    row: usize,
    rows_as: JsonRows,
    names: &[String],
    layout: JsonLayout,
    level: usize,
) -> String {
    match rows_as {
        JsonRows::Objects => {
            let mut out = "{".to_owned();
            for (col, name) in names.iter().enumerate() {
                out.push_str(&layout.item(col, level));
                out.push_str(&format!(
                    "{name}{}{}",
                    layout.colon(),
                    json_value(grid, row, col)
                ));
            }
            out + &layout.close(names.len(), level, "}")
        }
        JsonRows::Arrays => {
            let values: Vec<String> = (0..names.len())
                .map(|col| json_value(grid, row, col))
                .collect();
            format!("[{}]", values.join(layout.comma()))
        }
    }
}

/// The level a table's rows are listed at, the table being at `level`.
fn json_list_level(options: &Json, level: usize) -> usize {
    match options.rows {
        JsonRows::Objects => level,
        JsonRows::Arrays => level + 1,
    }
}

/// A table at `level` up to its first row: an array of objects, or the
/// column names and the array of rows.
fn json_open(columns: &[Column], options: &Json, layout: JsonLayout, level: usize) -> String {
    match options.rows {
        JsonRows::Objects => "[".into(),
        JsonRows::Arrays => format!(
            "{{{}\"columns\"{colon}[{}]{}\"rows\"{colon}[",
            layout.item(0, level),
            json_names(columns).join(layout.comma()),
            layout.item(1, level),
            colon = layout.colon(),
        ),
    }
}

/// Rows of a table at `level`, `written` of its rows written before them.
fn json_rows(
    grid: &ResultGrid,
    options: &Json,
    rows: usize,
    layout: JsonLayout,
    level: usize,
    written: usize,
) -> String {
    let names = json_names(grid.columns());
    let list = json_list_level(options, level);
    let mut out = String::new();
    for row in 0..rows {
        out.push_str(&layout.item(written + row, list));
        out.push_str(&json_row(grid, row, options.rows, &names, layout, list + 1));
    }
    out
}

/// The end of a table at `level` of `written` rows.
fn json_close(options: &Json, layout: JsonLayout, level: usize, written: usize) -> String {
    let rows = layout.close(written, json_list_level(options, level), "]");
    match options.rows {
        JsonRows::Objects => rows,
        JsonRows::Arrays => rows + &layout.close(2, level, "}"),
    }
}

fn json(grid: &ResultGrid, options: &Json, rows: usize, end: &str) -> String {
    let layout = JsonLayout {
        indent: options.indent,
        end,
    };
    json_open(grid.columns(), options, layout, 0)
        + &json_rows(grid, options, rows, layout, 0, 0)
        + &json_close(options, layout, 0, rows)
}

/// XML 1.0 takes no control characters but tab and line breaks.
pub(crate) fn xml_escape(text: &str) -> String {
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

fn xml_declaration(charset: &str, end: &str) -> String {
    format!("<?xml version=\"1.0\" encoding=\"{charset}\"?>{end}")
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
    let mut out = xml_declaration(charset, end);
    match grids {
        [one] => out.push_str(&xml_table(one, options, rows(one), line, "")),
        many => {
            let pad = if options.indent { "  " } else { "" };
            out.push_str(&format!("<results>{line}"));
            for grid in many {
                out.push_str(&xml_table(grid, options, rows(grid), line, pad));
            }
            out.push_str(&format!("</results>{line}"));
        }
    }
    if !out.ends_with(end) {
        out.push_str(end);
    }
    out
}

/// A table's root element, after `pad`; it names the table it holds.
fn xml_open(options: &Xml, table: Option<&str>, line: &str, pad: &str) -> String {
    let root = xml_name(&options.root, "rows");
    match table {
        Some(table) => format!("{pad}<{root} table=\"{}\">{line}", xml_escape(table)),
        None => format!("{pad}<{root}>{line}"),
    }
}

fn xml_close(options: &Xml, line: &str, pad: &str) -> String {
    format!("{pad}</{}>{line}", xml_name(&options.root, "rows"))
}

/// One result's rows, each line after `pad`.
fn xml_table(grid: &ResultGrid, options: &Xml, rows: usize, line: &str, pad: &str) -> String {
    xml_open(options, None, line, pad)
        + &xml_rows(grid, options, rows, line, pad)
        + &xml_close(options, line, pad)
}

/// The rows' elements, inside a root element after `pad`.
fn xml_rows(grid: &ResultGrid, options: &Xml, rows: usize, line: &str, pad: &str) -> String {
    let (row_pad, value_pad) = match options.indent {
        true => (format!("{pad}  "), format!("{pad}    ")),
        false => (String::new(), String::new()),
    };
    let row_name = xml_name(&options.row, "row");
    let names: Vec<String> = unique_names(grid.columns())
        .iter()
        .map(|name| match options.values {
            XmlValues::Named => xml_name(name, "value"),
            XmlValues::Attributed => xml_escape(name),
        })
        .collect();
    let mut out = String::new();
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
    out
}

/// A sheet a result: the column names in bold, numbers of numeric columns
/// as numbers. Several sheets are numbered after the name.
fn write_xlsx(
    grids: &[&ResultGrid],
    options: &Excel,
    values: &Values,
    path: &Path,
) -> Result<(), String> {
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
        sheet_header(sheet, grid.columns(), options).map_err(failed)?;
        let top = options.column_names as u32;
        sheet_rows(sheet, grid, options, values, top, 1).map_err(failed)?;
        if options.fit_columns {
            sheet.autofit();
        }
    }
    workbook.save(path).map_err(failed)
}

/// The column names in bold, the first row kept in view.
fn sheet_header(
    sheet: &mut rust_xlsxwriter::Worksheet,
    columns: &[Column],
    options: &Excel,
) -> Result<(), rust_xlsxwriter::XlsxError> {
    if !options.column_names {
        return Ok(());
    }
    let bold = rust_xlsxwriter::Format::new().set_bold();
    let first = options.row_numbers as u16;
    if options.row_numbers {
        sheet.write_string_with_format(0, 0, "#", &bold)?;
    }
    for (col, column) in columns.iter().enumerate() {
        sheet.write_string_with_format(0, first + col as u16, &column.name, &bold)?;
    }
    sheet.set_freeze_panes(1, 0)?;
    Ok(())
}

/// The rows from sheet row `top` on, numbered from `first`; dates and
/// times as such, in the form `values` ask for.
fn sheet_rows(
    sheet: &mut rust_xlsxwriter::Worksheet,
    grid: &ResultGrid,
    options: &Excel,
    values: &Values,
    top: u32,
    first: usize,
) -> Result<(), rust_xlsxwriter::XlsxError> {
    let left = options.row_numbers as u16;
    let kinds: Vec<value_format::Kind> = grid.columns().iter().map(value_format::kind).collect();
    for row in 0..grid.counts().0 {
        let at = top + row as u32;
        if options.row_numbers {
            sheet.write_number(at, 0, (first + row) as f64)?;
        }
        for (col, kind) in kinds.iter().enumerate() {
            let to = left + col as u16;
            match grid.shown_value(row, col) {
                None if options.null.is_empty() => continue,
                None => sheet.write_string(at, to, &options.null),
                Some(value) => match value_format::excel(value, *kind, values) {
                    Some((moment, pattern)) => {
                        let format = rust_xlsxwriter::Format::new().set_num_format(pattern);
                        sheet.write_datetime_with_format(at, to, &moment, &format)
                    }
                    None => match value.parse::<f64>() {
                        Ok(number) if grid.numeric(col) => sheet.write_number(at, to, number),
                        _ => sheet.write_string(at, to, value),
                    },
                },
            }?;
        }
    }
    Ok(())
}

/// What a table's rows become as SQL: INSERTs into `table`, as the dialect
/// writes its name.
pub struct SqlTable {
    pub dialect: Dialect,
    pub table: String,
    pub columns: Vec<DataColumn>,
    pub quote: Quote,
    /// Ends each statement: a line of its own, else `;`.
    pub separator: String,
}

/// Export Data's tables as they are read, into a file each or into one.
pub struct TableWriter {
    settings: Settings,
    out: Out,
    /// More than one table goes in the file.
    several: bool,
    /// The tables begun.
    tables: usize,
    table: Option<Table>,
    sheets: HashSet<String>,
    lost: bool,
}

struct Table {
    name: String,
    columns: Vec<Column>,
    rows: usize,
    /// Text lines its columns up over all the rows, so they are kept.
    kept: Vec<Vec<Option<String>>>,
    sql: Option<SqlTable>,
}

enum Out {
    Text {
        file: BufWriter<File>,
        started: bool,
    },
    /// CSV, a file a table.
    Zip {
        zip: Box<zip::ZipWriter<File>>,
        options: zip::write::SimpleFileOptions,
        started: bool,
    },
    Workbook {
        workbook: Box<rust_xlsxwriter::Workbook>,
        path: PathBuf,
    },
    /// Text for a Query Analyzer.
    Memory(Vec<u8>),
}

/// The zip's entries are dated now.
fn zip_now() -> zip::DateTime {
    use chrono::{Datelike, Timelike};
    let now = chrono::Local::now();
    zip::DateTime::from_date_and_time(
        now.year() as u16,
        now.month() as u8,
        now.day() as u8,
        now.hour() as u8,
        now.minute() as u8,
        now.second() as u8,
    )
    .unwrap_or_default()
}

/// `name` as an Excel sheet takes it: without `[]:*?/\`, at most 31
/// characters, and not one of `taken`.
fn sheet_name(name: &str, taken: &HashSet<String>) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '[' | ']' | ':' | '*' | '?' | '/' | '\\' => '_',
            c => c,
        })
        .collect();
    let clean = match clean.trim().trim_matches('\'') {
        "" => "Sheet".to_owned(),
        clean => clean.to_owned(),
    };
    let base: String = clean.chars().take(31).collect();
    let mut name = base.clone();
    let mut n = 1;
    while taken.contains(&name.to_lowercase()) {
        n += 1;
        let suffix = format!(" {n}");
        let kept: String = base.chars().take(31 - suffix.len()).collect();
        name = format!("{kept}{suffix}");
    }
    name
}

impl TableWriter {
    /// Writes text for a Query Analyzer: UTF-8, its lines ending in LF.
    pub fn in_memory(settings: &Settings, several: bool) -> Self {
        Self {
            settings: Settings {
                encoding: ENCODINGS[0].into(),
                line_break: LineBreak::Lf,
                ..settings.clone()
            },
            out: Out::Memory(Vec::new()),
            several,
            tables: 0,
            table: None,
            sheets: HashSet::new(),
            lost: false,
        }
    }

    /// Writes to `path`; `several` tables go in it, or one.
    pub fn create(path: &Path, settings: &Settings, several: bool) -> Result<Self, String> {
        let failed = |err: std::io::Error| format!("{}: {err}", path.display());
        let out = match settings.format {
            Format::Excel => Out::Workbook {
                workbook: Box::new(rust_xlsxwriter::Workbook::new()),
                path: path.to_owned(),
            },
            Format::Csv if several => Out::Zip {
                zip: Box::new(zip::ZipWriter::new(File::create(path).map_err(failed)?)),
                options: zip::write::SimpleFileOptions::default().last_modified_time(zip_now()),
                started: false,
            },
            _ => Out::Text {
                file: BufWriter::new(File::create(path).map_err(failed)?),
                started: false,
            },
        };
        Ok(Self {
            settings: settings.clone(),
            out,
            several,
            tables: 0,
            table: None,
            sheets: HashSet::new(),
            lost: false,
        })
    }

    fn end(&self) -> &'static str {
        self.settings.end()
    }

    fn json_layout(&self) -> JsonLayout<'static> {
        JsonLayout {
            indent: self.settings.json.indent,
            end: self.end(),
        }
    }

    /// An XML line's end, and the pad of a table's root element.
    fn xml_line(&self) -> (&'static str, &'static str) {
        let indent = self.settings.xml.indent;
        let line = if indent { self.end() } else { "" };
        let pad = if indent && self.several { "  " } else { "" };
        (line, pad)
    }

    fn write(&mut self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let encoding = self.settings.encoding.clone();
        let (bytes, lost) = encode(text, &encoding);
        self.lost |= lost;
        let (writer, started): (&mut dyn Write, &mut bool) = match &mut self.out {
            Out::Text { file, started } => (file, started),
            Out::Zip { zip, started, .. } => (zip.as_mut(), started),
            Out::Workbook { .. } => return Ok(()),
            Out::Memory(text) => {
                if text.len() + bytes.len() > QUERY_TEXT {
                    return Err(format!(
                        "More than {} MB is too much for a Query Analyzer; export to a file.",
                        QUERY_TEXT >> 20
                    ));
                }
                text.extend_from_slice(&bytes);
                return Ok(());
            }
        };
        let bytes = match *started {
            true => &bytes[bom(&encoding).min(bytes.len())..],
            false => &bytes[..],
        };
        *started = true;
        writer.write_all(bytes).map_err(|err| err.to_string())
    }

    /// Whole statements, as a script writes them: SQL only.
    pub fn statements(&mut self, statements: &[String], separator: &str) -> Result<(), String> {
        if statements.is_empty() {
            return Ok(());
        }
        let text = wds_catalog::script(statements, separator).replace('\n', self.end());
        self.write(&text)
    }

    /// Starts the table called `name`, of these columns; as SQL, with
    /// what its INSERTs need.
    pub fn begin(
        &mut self,
        name: &str,
        columns: &[Column],
        sql: Option<SqlTable>,
    ) -> Result<(), String> {
        let end = self.end();
        let first = self.tables == 0;
        self.tables += 1;
        match self.settings.format {
            Format::Csv => {
                if let Out::Zip {
                    zip,
                    options,
                    started,
                } = &mut self.out
                {
                    zip.start_file(format!("{name}.csv"), *options)
                        .map_err(|err| err.to_string())?;
                    *started = false;
                }
                let header = csv_header(columns, &self.settings.csv, end);
                self.write(&header)?;
            }
            Format::Excel => {
                let name = sheet_name(name, &self.sheets);
                self.sheets.insert(name.to_lowercase());
                let options = self.settings.excel.clone();
                if let Out::Workbook { workbook, .. } = &mut self.out {
                    let sheet = workbook.add_worksheet();
                    sheet.set_name(&name).map_err(|err| err.to_string())?;
                    sheet_header(sheet, columns, &options).map_err(|err| err.to_string())?;
                }
            }
            Format::Json => {
                let layout = self.json_layout();
                let mut text = String::new();
                if self.several {
                    if first {
                        text.push('{');
                    }
                    text.push_str(&layout.item(self.tables - 1, 0));
                    text.push_str(&serde_json::to_string(name).unwrap_or_default());
                    text.push_str(layout.colon());
                }
                let level = self.several as usize;
                text.push_str(&json_open(columns, &self.settings.json, layout, level));
                self.write(&text)?;
            }
            Format::Xml => {
                let (line, pad) = self.xml_line();
                let mut text = String::new();
                if first {
                    text.push_str(&xml_declaration(charset(&self.settings.encoding), end));
                    if self.several {
                        text.push_str(&format!("<tables>{line}"));
                    }
                }
                text.push_str(&xml_open(&self.settings.xml, Some(name), line, pad));
                self.write(&text)?;
            }
            Format::Text => {
                if self.several {
                    self.write(&format!("{name}{end}"))?;
                }
            }
            Format::Sql => {
                if let Some(sql) = &sql
                    && let Some((on, _)) =
                        data_export::identity_around(sql.dialect, &sql.table, &sql.columns)
                {
                    let separator = sql.separator.clone();
                    self.statements(&[on], &separator)?;
                }
            }
        }
        self.table = Some(Table {
            name: name.to_owned(),
            columns: columns.to_vec(),
            rows: 0,
            kept: Vec::new(),
            sql,
        });
        Ok(())
    }

    /// The table's next rows.
    pub fn rows(&mut self, rows: Vec<Vec<Option<String>>>) -> Result<(), String> {
        let Some(mut table) = self.table.take() else {
            return Err("No table was begun.".into());
        };
        let result = self.write_rows(&mut table, rows);
        self.table = Some(table);
        result
    }

    fn write_rows(
        &mut self,
        table: &mut Table,
        rows: Vec<Vec<Option<String>>>,
    ) -> Result<(), String> {
        let end = self.end();
        let count = rows.len();
        let written = table.rows;
        table.rows += count;
        if let (Format::Sql, Some(sql)) = (self.settings.format, &table.sql) {
            let every = self.settings.sql.commit_every;
            if every == 0 {
                let statements = data_export::inserts(
                    sql.dialect,
                    &sql.table,
                    &sql.columns,
                    &rows,
                    self.settings.sql.rows_per_insert,
                    sql.quote,
                );
                let separator = sql.separator.clone();
                return self.statements(&statements, &separator);
            }
            // Transactions of `every` rows, whichever chunk they come in.
            let (mut rest, mut done) = (&rows[..], written);
            while !rest.is_empty() {
                let into = done % every;
                let (part, more) = rest.split_at((every - into).min(rest.len()));
                self.commit_group(sql, part, into == 0, into + part.len() == every)?;
                (rest, done) = (more, done + part.len());
            }
            return Ok(());
        }
        let mut chunk = ResultTable {
            columns: table.columns.clone(),
            rows,
            truncated: false,
        };
        if matches!(self.settings.format, Format::Csv | Format::Text) {
            value_format::apply(&mut chunk, &self.settings.values);
        }
        if self.settings.format == Format::Text {
            table.kept.extend(chunk.rows);
            return Ok(());
        }
        let grid = ResultGrid::new(chunk);
        let text = match self.settings.format {
            Format::Csv => csv_rows(&grid, &self.settings.csv, count, written + 1, end),
            Format::Json => {
                let level = self.several as usize;
                let layout = self.json_layout();
                json_rows(&grid, &self.settings.json, count, layout, level, written)
            }
            Format::Xml => {
                let (line, pad) = self.xml_line();
                xml_rows(&grid, &self.settings.xml, count, line, pad)
            }
            Format::Excel => {
                let options = self.settings.excel.clone();
                let top = options.column_names as usize + written;
                if top + count > SHEET_ROWS {
                    return Err(format!(
                        "An Excel sheet holds at most {SHEET_ROWS} rows; {} has more.",
                        table.name
                    ));
                }
                let values = self.settings.values.clone();
                if let Out::Workbook { workbook, .. } = &mut self.out {
                    let sheet = workbook
                        .worksheet_from_index(self.tables - 1)
                        .map_err(|err| err.to_string())?;
                    sheet_rows(sheet, &grid, &options, &values, top as u32, written + 1)
                        .map_err(|err| err.to_string())?;
                }
                String::new()
            }
            Format::Text | Format::Sql => String::new(),
        };
        self.write(&text)
    }

    /// Rows of a transaction: it starts with them when `open`, and ends,
    /// with the batch, when `close`. Oracle's go in a block to be one batch.
    fn commit_group(
        &mut self,
        sql: &SqlTable,
        rows: &[Row],
        open: bool,
        close: bool,
    ) -> Result<(), String> {
        let lines = !sql.separator.is_empty();
        let block = lines && sql.dialect == Dialect::Oracle;
        let (begin, commit) = data_export::transaction(sql.dialect);
        let pad = if block { "  " } else { "" };
        let mut text = String::new();
        if open {
            match (block, begin) {
                (true, _) => text.push_str("BEGIN\n"),
                (false, Some(begin)) => text.push_str(&format!("{begin};\n")),
                (false, None) => {}
            }
        }
        let statements = data_export::inserts(
            sql.dialect,
            &sql.table,
            &sql.columns,
            rows,
            self.settings.sql.rows_per_insert,
            sql.quote,
        );
        for statement in statements {
            let statement = statement.replace('\n', &format!("\n{pad}"));
            text.push_str(&format!("{pad}{statement};\n"));
        }
        if close {
            text.push_str(&format!("{pad}{commit};\n"));
            if block {
                text.push_str("END;\n");
            }
            if lines {
                text.push_str(&format!("{}\n", sql.separator));
            }
        }
        let end = self.end();
        self.write(&text.replace('\n', end))
    }

    /// Ends the table; `linked` are SQL's statements that follow its rows.
    pub fn end_table(&mut self, linked: &[String], separator: &str) -> Result<(), String> {
        let Some(table) = self.table.take() else {
            return Ok(());
        };
        let end = self.end();
        match self.settings.format {
            Format::Csv => {}
            Format::Excel => {
                if self.settings.excel.fit_columns
                    && let Out::Workbook { workbook, .. } = &mut self.out
                {
                    let sheet = workbook
                        .worksheet_from_index(self.tables - 1)
                        .map_err(|err| err.to_string())?;
                    sheet.autofit();
                }
            }
            Format::Json => {
                let level = self.several as usize;
                let layout = self.json_layout();
                let text = json_close(&self.settings.json, layout, level, table.rows);
                self.write(&text)?;
            }
            Format::Xml => {
                let (line, pad) = self.xml_line();
                let text = xml_close(&self.settings.xml, line, pad);
                self.write(&text)?;
            }
            Format::Text => {
                let lines = crate::output_text::table_lines(&ResultTable {
                    columns: table.columns,
                    rows: table.kept,
                    truncated: false,
                });
                let mut text = lines.join(end) + end;
                if self.several {
                    text.push_str(end);
                }
                self.write(&text)?;
            }
            Format::Sql => {
                let every = self.settings.sql.commit_every;
                if let Some(sql) = &table.sql {
                    // The last transaction, short of its rows.
                    if every > 0 && table.rows % every != 0 {
                        self.commit_group(sql, &[], false, true)?;
                    }
                    if let Some((_, off)) =
                        data_export::identity_around(sql.dialect, &sql.table, &sql.columns)
                    {
                        self.statements(&[off], separator)?;
                    }
                }
                self.statements(linked, separator)?;
            }
        }
        Ok(())
    }

    /// The text for a Query Analyzer.
    pub fn finish_text(mut self) -> Result<String, String> {
        self.close()?;
        match self.out {
            Out::Memory(text) => String::from_utf8(text).map_err(|err| err.to_string()),
            _ => Err("The export was not to a Query Analyzer.".into()),
        }
    }

    /// Ends the file; true when some characters had no place in the
    /// encoding.
    pub fn finish(mut self) -> Result<bool, String> {
        self.close()?;
        let lost = self.lost;
        match self.out {
            Out::Text { mut file, .. } => file.flush().map_err(|err| err.to_string())?,
            Out::Zip { zip, .. } => {
                zip.finish().map_err(|err| err.to_string())?;
            }
            Out::Workbook { mut workbook, path } => {
                workbook.save(&path).map_err(|err| err.to_string())?;
            }
            Out::Memory(_) => {}
        }
        Ok(lost)
    }

    /// What follows the last table.
    fn close(&mut self) -> Result<(), String> {
        let end = self.end();
        match self.settings.format {
            Format::Json => {
                let text = match self.several {
                    true => self.json_layout().close(self.tables, 0, "}") + end,
                    false => end.to_owned(),
                };
                self.write(&text)?;
            }
            Format::Xml => {
                let (line, _) = self.xml_line();
                let mut text = match self.several {
                    true => format!("</tables>{line}"),
                    false => String::new(),
                };
                if line.is_empty() {
                    text.push_str(end);
                }
                self.write(&text)?;
            }
            _ => {}
        }
        Ok(())
    }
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

    /// The tables written by a [`TableWriter`], a row a chunk; the file's
    /// text.
    fn written(settings: &Settings, tables: &[(&str, ResultGrid)], several: bool) -> String {
        let dir = std::env::temp_dir().join(format!("wds-tables-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("out-{:?}-{several}", settings.format));
        let mut writer = TableWriter::create(&path, settings, several).unwrap();
        for (name, grid) in tables {
            let table = grid.shown_table(usize::MAX);
            writer.begin(name, &table.columns, None).unwrap();
            for row in table.rows {
                writer.rows(vec![row]).unwrap();
            }
            writer.end_table(&[], "").unwrap();
        }
        writer.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        text
    }

    #[test]
    fn a_table_in_chunks_is_written_as_a_whole() {
        for format in [Format::Csv, Format::Json, Format::Text] {
            let mut whole = text_of(&settings(format));
            // Text leaves out the blank line that ends a result there.
            if format == Format::Text {
                whole.truncate(whole.len() - 2);
            }
            assert_eq!(
                written(&settings(format), &[("rivers", grid())], false),
                whole
            );
        }
        let mut arrays = settings(Format::Json);
        arrays.json.rows = JsonRows::Arrays;
        assert_eq!(
            written(&arrays, &[("rivers", grid())], false),
            text_of(&arrays)
        );
        let xml = written(&settings(Format::Xml), &[("hydro.rivers", grid())], false);
        assert_eq!(
            xml,
            text_of(&settings(Format::Xml)).replace("<rows>", "<rows table=\"hydro.rivers\">")
        );
    }

    #[test]
    fn several_tables_go_in_one_file_by_name() {
        let tables = [("rivers", grid()), ("totals", other())];
        let json: serde_json::Value =
            serde_json::from_str(&written(&settings(Format::Json), &tables, true)).expect("JSON");
        assert_eq!(json["rivers"][1]["name"], "Tisza");
        assert_eq!(json["totals"][0]["total"], 7);
        let mut flat = settings(Format::Json);
        flat.json.indent = false;
        let json: serde_json::Value =
            serde_json::from_str(&written(&flat, &tables, true)).expect("JSON");
        assert_eq!(json["totals"][0]["total"], 7);
        let xml = written(&settings(Format::Xml), &tables, true);
        assert!(
            xml.contains("<tables>\r\n  <rows table=\"rivers\">\r\n    <row>"),
            "{xml}"
        );
        assert!(xml.ends_with("</rows>\r\n</tables>\r\n"), "{xml}");
        let text = written(&settings(Format::Text), &tables, true);
        assert!(text.starts_with("rivers\r\nname "), "{text}");
        assert!(text.contains("\r\n\r\ntotals\r\n"), "{text}");
    }

    #[test]
    fn tables_as_sql_are_inserts() {
        use wds_catalog::data_compare::ValueKind;
        let dir = std::env::temp_dir().join(format!("wds-sql-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rivers.sql");
        let mut settings = settings(Format::Sql);
        settings.line_break = LineBreak::Lf;
        settings.sql.rows_per_insert = 10;
        let table = grid().shown_table(usize::MAX);
        let sql = SqlTable {
            dialect: Dialect::SqlServer,
            table: "hydro.rivers".into(),
            columns: table
                .columns
                .iter()
                .map(|c| DataColumn {
                    name: c.name.clone(),
                    kind: ValueKind::of_sql_type(c.sql_type),
                    identity: c.name == "name",
                    generated: false,
                })
                .collect(),
            quote: Quote::Needed,
            separator: "GO".into(),
        };
        let mut writer = TableWriter::create(&path, &settings, false).unwrap();
        writer
            .statements(
                &["CREATE TABLE hydro.rivers (name nvarchar(40))".into()],
                "GO",
            )
            .unwrap();
        writer.begin("rivers", &table.columns, Some(sql)).unwrap();
        writer.rows(table.rows).unwrap();
        writer.end_table(&["ALTER TABLE x".into()], "GO").unwrap();
        writer.finish().unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "CREATE TABLE hydro.rivers (name nvarchar(40))\nGO\n\
             SET IDENTITY_INSERT hydro.rivers ON\nGO\n\
             INSERT INTO hydro.rivers (name, note, km) VALUES\n  \
             (N'Duna', N'long, \"blue\"', 2850.5),\n  (N'Tisza', NULL, 962)\nGO\n\
             SET IDENTITY_INSERT hydro.rivers OFF\nGO\nALTER TABLE x\nGO\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Five rows into hydro.rivers, `chunk` at a time, as SQL in memory.
    fn committed(dialect: Dialect, separator: &str, every: usize, chunk: usize) -> String {
        use wds_catalog::data_compare::ValueKind;
        let mut settings = settings(Format::Sql);
        settings.sql.commit_every = every;
        let columns = vec![Column {
            name: "id".into(),
            sql_type: 4,
            ..Column::default()
        }];
        let sql = SqlTable {
            dialect,
            table: "rivers".into(),
            columns: vec![DataColumn {
                name: "id".into(),
                kind: ValueKind::Number,
                identity: false,
                generated: false,
            }],
            quote: Quote::Needed,
            separator: separator.into(),
        };
        let mut writer = TableWriter::in_memory(&settings, false);
        writer.begin("rivers", &columns, Some(sql)).unwrap();
        let rows: Vec<Row> = (1..=5).map(|n| vec![Some(n.to_string())]).collect();
        for part in rows.chunks(chunk) {
            writer.rows(part.to_vec()).unwrap();
        }
        writer.end_table(&[], separator).unwrap();
        writer.finish_text().unwrap()
    }

    #[test]
    fn commits_group_rows_into_batches() {
        let insert = |n: u8| format!("INSERT INTO rivers (id) VALUES ({n});\n");
        let batch = |rows: &[u8]| {
            let inserts: String = rows.iter().map(|n| insert(*n)).collect();
            format!("BEGIN TRANSACTION;\n{inserts}COMMIT TRANSACTION;\nGO\n")
        };
        let expected = batch(&[1, 2]) + &batch(&[3, 4]) + &batch(&[5]);
        // Batches cross the chunks the rows come in.
        assert_eq!(committed(Dialect::SqlServer, "GO", 2, 3), expected);
        assert_eq!(committed(Dialect::SqlServer, "GO", 2, 1), expected);
        let postgres = committed(Dialect::Postgres, "", 10, 2);
        assert!(postgres.starts_with("BEGIN;\nINSERT"), "{postgres}");
        assert!(postgres.ends_with("VALUES (5);\nCOMMIT;\n"), "{postgres}");
        let oracle = committed(Dialect::Oracle, "/", 5, 5);
        assert_eq!(
            oracle,
            // Oracle quotes a lowercase name.
            "BEGIN\n  INSERT INTO rivers (\"id\") VALUES (1);\n  \
             INSERT INTO rivers (\"id\") VALUES (2);\n  INSERT INTO rivers (\"id\") VALUES (3);\n  \
             INSERT INTO rivers (\"id\") VALUES (4);\n  INSERT INTO rivers (\"id\") VALUES (5);\n  \
             COMMIT;\nEND;\n/\n"
        );
        // Without commits, each statement is followed by its separator.
        assert_eq!(
            committed(Dialect::SqlServer, "GO", 0, 5)
                .matches("\nGO\n")
                .count(),
            5
        );
    }

    #[test]
    fn dates_and_decimals_take_their_form_in_csv() {
        use crate::value_format::{DateStyle, Decimal, TimeStyle};
        let grid = ResultGrid::new(ResultTable {
            columns: vec![
                Column {
                    name: "at".into(),
                    sql_type: 93,
                    ..Column::default()
                },
                Column {
                    name: "km".into(),
                    sql_type: 3,
                    ..Column::default()
                },
            ],
            rows: vec![vec![
                Some("2026-09-30 20:05:00".into()),
                Some("2850.5".into()),
            ]],
            truncated: false,
        });
        let mut settings = settings(Format::Csv);
        settings.values = Values {
            date: DateStyle::DayDots,
            time: TimeStyle::Minutes,
            decimal: Decimal::Comma,
        };
        let text = text(&[&grid], None, &settings, usize::MAX).unwrap();
        assert_eq!(text, "at,km\r\n30.09.2026 20:05,\"2850,5\"\r\n");
    }

    #[test]
    fn sheets_are_named_as_excel_takes_them() {
        let mut taken = HashSet::new();
        assert_eq!(sheet_name("a/b:c", &taken), "a_b_c");
        let long = "x".repeat(40);
        let first = sheet_name(&long, &taken);
        assert_eq!(first.len(), 31);
        taken.insert(first.to_lowercase());
        let second = sheet_name(&long, &taken);
        assert!(second.ends_with(" 2") && second.len() == 31, "{second}");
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
