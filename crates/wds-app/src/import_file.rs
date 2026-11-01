//! Import Data's files as rows of text: CSV and other delimited text in
//! the encoding chosen, and Excel and OpenDocument sheets.

use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};

pub const DELIMITERS: &[&str] = &["Auto", "Comma", "Semicolon", "Tab", "Pipe"];

/// How a file is read.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadAs {
    pub encoding: String,
    /// One of [`DELIMITERS`].
    pub delimiter: String,
    /// The sheet of a workbook; its first when `None`.
    pub sheet: Option<String>,
    /// The first row names the columns.
    pub header: bool,
}

#[derive(Clone)]
pub struct Read {
    pub names: Vec<String>,
    /// As many values a row as there are names.
    pub rows: Vec<Vec<String>>,
    /// The delimiter of a text file.
    pub delimiter: Option<char>,
    /// Some bytes of a text file were not of its encoding.
    pub not_encoding: bool,
}

/// A workbook rather than text.
pub fn is_sheet(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(extension.as_str(), "xlsx" | "xlsm" | "xlsb" | "xls" | "ods")
}

pub fn sheets(path: &Path) -> Result<Vec<String>, String> {
    let book = open_workbook_auto(path).map_err(|err| err.to_string())?;
    Ok(book.sheet_names())
}

pub fn read(path: &Path, how: &ReadAs) -> Result<Read, String> {
    let (mut rows, delimiter, not_encoding) = match is_sheet(path) {
        true => (read_sheet(path, how.sheet.as_deref())?, None, false),
        false => {
            let bytes = std::fs::read(path).map_err(|err| err.to_string())?;
            let (text, not_encoding) = crate::export::decode(&bytes, &how.encoding);
            let tab = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("tsv") || e.eq_ignore_ascii_case("tab"));
            let delimiter = match how.delimiter.as_str() {
                "Comma" => ',',
                "Semicolon" => ';',
                "Tab" => '\t',
                "Pipe" => '|',
                _ if tab => '\t',
                _ => guess_delimiter(&text),
            };
            (records(&text, delimiter), Some(delimiter), not_encoding)
        }
    };
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let names = match how.header && !rows.is_empty() {
        true => names(rows.remove(0), width),
        false => (1..=width).map(|n| format!("Column {n}")).collect(),
    };
    for row in &mut rows {
        row.resize(width, String::new());
    }
    Ok(Read {
        names,
        rows,
        delimiter,
        not_encoding,
    })
}

/// The header's names, each one of its own: an empty one is numbered, a
/// repeated one gets `_2`.
fn names(header: Vec<String>, width: usize) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(width);
    for n in 0..width {
        let name = header.get(n).map(|h| h.trim()).unwrap_or_default();
        let base = match name {
            "" => format!("Column {}", n + 1),
            name => name.to_owned(),
        };
        let mut name = base.clone();
        let mut count = 1;
        while names.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
            count += 1;
            name = format!("{base}_{count}");
        }
        names.push(name);
    }
    names
}

/// The rows of delimited text: fields in double quotes may hold the
/// delimiter, line breaks and doubled quotes. Empty lines are left out.
fn records(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let (mut row, mut field) = (Vec::new(), String::new());
    let (mut quoted, mut was_quoted) = (false, false);
    let mut chars = text.chars().peekable();
    let mut end_row = |row: &mut Vec<String>, field: &mut String, was_quoted: bool| {
        let lone = row.is_empty() && field.is_empty() && !was_quoted;
        row.push(std::mem::take(field));
        let row = std::mem::take(row);
        if !lone {
            rows.push(row);
        }
    };
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
        } else if c == '"' && field.is_empty() && !was_quoted {
            (quoted, was_quoted) = (true, true);
        } else if c == delimiter {
            row.push(std::mem::take(&mut field));
            was_quoted = false;
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            end_row(&mut row, &mut field, was_quoted);
            was_quoted = false;
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() || was_quoted {
        end_row(&mut row, &mut field, was_quoted);
    }
    rows
}

/// The delimiter that splits the first lines alike into most fields.
fn guess_delimiter(text: &str) -> char {
    let head: String = text.lines().take(50).collect::<Vec<_>>().join("\n");
    let score = |delimiter: char| {
        let counts: Vec<usize> = records(&head, delimiter).iter().map(Vec::len).collect();
        let Some(&first) = counts.first() else {
            return 0;
        };
        let alike = counts.iter().filter(|&&n| n == first).count();
        if first > 1 { alike * first } else { 0 }
    };
    [',', ';', '\t', '|']
        .into_iter()
        .max_by_key(|d| score(*d))
        .filter(|d| score(*d) > 0)
        .unwrap_or(',')
}

fn read_sheet(path: &Path, sheet: Option<&str>) -> Result<Vec<Vec<String>>, String> {
    let mut book = open_workbook_auto(path).map_err(|err| err.to_string())?;
    let name = match sheet {
        Some(sheet) => sheet.to_owned(),
        None => book
            .sheet_names()
            .into_iter()
            .next()
            .ok_or("The workbook has no sheets.")?,
    };
    let range = book.worksheet_range(&name).map_err(|err| err.to_string())?;
    Ok(range
        .rows()
        .map(|row| row.iter().map(cell_text).collect())
        .collect())
}

/// A cell as text: whole numbers without a fraction, dates in ISO order.
fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Int(n) => n.to_string(),
        Data::Float(f) if f.fract() == 0. && f.abs() < 1e15 => (*f as i64).to_string(),
        Data::Float(f) => f.to_string(),
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(d) => match d.as_datetime() {
            Some(at) if d.is_datetime() => {
                let time = at.time();
                match time == chrono::NaiveTime::MIN {
                    true => at.format("%Y-%m-%d").to_string(),
                    false if at.and_utc().timestamp_subsec_millis() > 0 => {
                        at.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
                    }
                    false => at.format("%Y-%m-%d %H:%M:%S").to_string(),
                }
            }
            _ => d.as_f64().to_string(),
        },
        Data::Error(_) | Data::Empty => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_quoted_fields() {
        let text =
            "id;name;note\r\n1;\"Duna; Tisza\";\"say \"\"hi\"\"\"\n\n2;Rába;\"two\nlines\"\n3;;\n";
        assert_eq!(guess_delimiter(text), ';');
        let rows = records(text, ';');
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[1], ["1", "Duna; Tisza", "say \"hi\""]);
        assert_eq!(rows[2], ["2", "Rába", "two\nlines"]);
        assert_eq!(rows[3], ["3", "", ""]);
    }

    #[test]
    fn guesses_delimiters() {
        assert_eq!(guess_delimiter("a,b,c\n1,2,3\n"), ',');
        assert_eq!(guess_delimiter("a\tb\n1\t2,5\n"), '\t');
        assert_eq!(guess_delimiter("a|b\n1|2\n"), '|');
        assert_eq!(guess_delimiter("one column\nvalue\n"), ',');
    }

    #[test]
    fn reads_workbooks() {
        use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};
        let path = std::env::temp_dir().join("wds_import_test.xlsx");
        let mut book = Workbook::new();
        let sheet = book.add_worksheet();
        sheet.set_name("Readings").unwrap();
        let date = Format::new().set_num_format("yyyy-mm-dd");
        let stamp = Format::new().set_num_format("yyyy-mm-dd hh:mm");
        for (col, name) in ["station", "level", "count", "measured", "taken", "ok"]
            .iter()
            .enumerate()
        {
            sheet.write_string(0, col as u16, *name).unwrap();
        }
        let rows = [
            ("Budapest", 3.25, 7.0, (2026, 10, 31), true),
            ("Szeged", -0.5, 12.0, (2026, 11, 1), false),
        ];
        for (n, (station, level, count, (y, m, d), ok)) in rows.into_iter().enumerate() {
            let row = n as u32 + 1;
            sheet.write_string(row, 0, station).unwrap();
            sheet.write_number(row, 1, level).unwrap();
            sheet.write_number(row, 2, count).unwrap();
            let day = ExcelDateTime::from_ymd(y, m, d).unwrap();
            sheet
                .write_datetime_with_format(row, 3, &day, &date)
                .unwrap();
            let at = ExcelDateTime::from_ymd(y, m, d)
                .unwrap()
                .and_hms(14, 5, 0)
                .unwrap();
            sheet
                .write_datetime_with_format(row, 4, &at, &stamp)
                .unwrap();
            sheet.write_boolean(row, 5, ok).unwrap();
        }
        book.save(&path).unwrap();
        assert_eq!(sheets(&path).unwrap(), ["Readings"]);
        let how = ReadAs {
            encoding: "UTF-8".into(),
            delimiter: "Auto".into(),
            sheet: None,
            header: true,
        };
        let read = read(&path, &how).unwrap();
        assert_eq!(
            read.names,
            ["station", "level", "count", "measured", "taken", "ok"]
        );
        assert_eq!(
            read.rows[0],
            [
                "Budapest",
                "3.25",
                "7",
                "2026-10-31",
                "2026-10-31 14:05:00",
                "true"
            ]
        );
        assert_eq!(read.rows[1][1], "-0.5");
    }

    #[test]
    fn names_columns_once_each() {
        let header = ["id", "", "Name", "name"].map(String::from).to_vec();
        assert_eq!(
            names(header, 5),
            ["id", "Column 2", "Name", "name_2", "Column 5"]
        );
    }
}
