//! How dates, times and decimals go into text files and workbooks: as the
//! database gives them, or in a form chosen from a list.

use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};
use wds_jdbc::{Column, ResultTable};

use crate::export::Listed;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum DateStyle {
    #[default]
    Given,
    Iso,
    Slashes,
    DayDots,
    MonthSlashes,
    DaySlashes,
    YearDots,
}

impl Listed for DateStyle {
    const ALL: &'static [Self] = &[
        DateStyle::Given,
        DateStyle::Iso,
        DateStyle::Slashes,
        DateStyle::DayDots,
        DateStyle::MonthSlashes,
        DateStyle::DaySlashes,
        DateStyle::YearDots,
    ];

    fn label(self) -> &'static str {
        match self {
            DateStyle::Given => "As the database gives it",
            DateStyle::Iso => "2026-12-31",
            DateStyle::Slashes => "2026/12/31",
            DateStyle::DayDots => "31.12.2026",
            DateStyle::MonthSlashes => "12/31/2026",
            DateStyle::DaySlashes => "31/12/2026",
            DateStyle::YearDots => "2026. 12. 31.",
        }
    }
}

impl DateStyle {
    /// As chrono and Excel write it.
    fn patterns(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            DateStyle::Given => return None,
            DateStyle::Iso => ("%Y-%m-%d", "yyyy-mm-dd"),
            DateStyle::Slashes => ("%Y/%m/%d", "yyyy/mm/dd"),
            DateStyle::DayDots => ("%d.%m.%Y", "dd.mm.yyyy"),
            DateStyle::MonthSlashes => ("%m/%d/%Y", "mm/dd/yyyy"),
            DateStyle::DaySlashes => ("%d/%m/%Y", "dd/mm/yyyy"),
            DateStyle::YearDots => ("%Y. %m. %d.", "yyyy. mm. dd."),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum TimeStyle {
    #[default]
    Given,
    Seconds,
    Fractions,
    Minutes,
    Twelve,
}

impl Listed for TimeStyle {
    const ALL: &'static [Self] = &[
        TimeStyle::Given,
        TimeStyle::Seconds,
        TimeStyle::Fractions,
        TimeStyle::Minutes,
        TimeStyle::Twelve,
    ];

    fn label(self) -> &'static str {
        match self {
            TimeStyle::Given => "As the database gives it",
            TimeStyle::Seconds => "23:59:59",
            TimeStyle::Fractions => "23:59:59.123",
            TimeStyle::Minutes => "23:59",
            TimeStyle::Twelve => "11:59:59 PM",
        }
    }
}

impl TimeStyle {
    fn patterns(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            TimeStyle::Given => return None,
            TimeStyle::Seconds => ("%H:%M:%S", "hh:mm:ss"),
            TimeStyle::Fractions => ("%H:%M:%S%.f", "hh:mm:ss.000"),
            TimeStyle::Minutes => ("%H:%M", "hh:mm"),
            TimeStyle::Twelve => ("%I:%M:%S %p", "hh:mm:ss AM/PM"),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Decimal {
    #[default]
    Point,
    Comma,
}

impl Listed for Decimal {
    const ALL: &'static [Self] = &[Decimal::Point, Decimal::Comma];

    fn label(self) -> &'static str {
        match self {
            Decimal::Point => "Point ( . )",
            Decimal::Comma => "Comma ( , )",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Values {
    pub date: DateStyle,
    pub time: TimeStyle,
    pub decimal: Decimal,
}

impl Values {
    pub fn as_given(&self) -> bool {
        *self == Self::default()
    }

    /// Dates and times keep the database's form.
    fn dates_given(&self) -> bool {
        self.date == DateStyle::Given && self.time == TimeStyle::Given
    }
}

/// What a column holds, as far as its form goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Date,
    Time,
    /// A date and a time: TIMESTAMP, DATETIME, Oracle's DATE.
    Moment,
    Number,
    Other,
}

pub fn kind(column: &Column) -> Kind {
    match column.sql_type {
        91 => Kind::Date,
        // TIME, TIME WITH TIME ZONE.
        92 | 2013 => Kind::Time,
        // TIMESTAMP, WITH TIME ZONE; Oracle's with (local) time zone; SQL
        // Server's datetimeoffset.
        93 | 2014 | -101 | -102 | -155 => Kind::Moment,
        _ if crate::result_grid::is_numeric(column) => Kind::Number,
        _ => Kind::Other,
    }
}

/// A date, a time or both as drivers write them: `2026-12-31`,
/// `23:59:59.5`, `2026-12-31 23:59:59.5+01`, with a `T` or an offset.
struct Moment<'a> {
    date: Option<NaiveDate>,
    time: Option<NaiveTime>,
    offset: &'a str,
}

fn parse(text: &str, kind: Kind) -> Option<Moment<'_>> {
    let text = text.trim();
    let (date, rest) = match kind {
        Kind::Time => (None, text),
        _ => {
            let date = NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()?;
            (Some(date), text[10..].trim_start_matches(['T', ' ']))
        }
    };
    if rest.is_empty() {
        return Some(Moment {
            date,
            time: None,
            offset: "",
        });
    }
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == ':' || c == '.'))
        .unwrap_or(rest.len());
    let time = NaiveTime::parse_from_str(&rest[..end], "%H:%M:%S%.f").ok()?;
    Some(Moment {
        date,
        time: Some(time),
        offset: rest[end..].trim(),
    })
}

/// `text`, a value of a `kind` column, as `values` write it; `None` when
/// it stays as it is.
pub fn text(text: &str, kind: Kind, values: &Values) -> Option<String> {
    match kind {
        Kind::Number if values.decimal == Decimal::Comma => Some(text.replace('.', ",")),
        Kind::Date | Kind::Time | Kind::Moment if !values.dates_given() => {
            let moment = parse(text, kind)?;
            let date_pattern = values.date.patterns().map_or("%Y-%m-%d", |p| p.0);
            let time_pattern = values.time.patterns().map_or("%H:%M:%S%.f", |p| p.0);
            let date = moment.date.map(|d| d.format(date_pattern).to_string());
            let time = moment.time.map(|t| t.format(time_pattern).to_string());
            let mut out = [date, time]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" ");
            if !moment.offset.is_empty() {
                out.push(' ');
                out.push_str(moment.offset);
            }
            Some(out)
        }
        _ => None,
    }
}

/// The table's values as `values` write them.
pub fn apply(table: &mut ResultTable, values: &Values) {
    if values.as_given() {
        return;
    }
    let kinds: Vec<Kind> = table.columns.iter().map(kind).collect();
    for row in &mut table.rows {
        for (cell, kind) in row.iter_mut().zip(&kinds) {
            if let Some(value) = cell
                && let Some(formatted) = text(value, *kind, values)
            {
                *value = formatted;
            }
        }
    }
}

/// A date or time as an Excel cell takes it, and the cell's number format;
/// `None` when it stays text.
pub fn excel(
    text: &str,
    kind: Kind,
    values: &Values,
) -> Option<(rust_xlsxwriter::ExcelDateTime, String)> {
    use rust_xlsxwriter::ExcelDateTime;
    if !matches!(kind, Kind::Date | Kind::Time | Kind::Moment) || values.dates_given() {
        return None;
    }
    let moment = parse(text, kind)?;
    let seconds = |t: NaiveTime| f64::from(t.second()) + f64::from(t.nanosecond()) / 1e9;
    let date_format = values.date.patterns().map_or("yyyy-mm-dd", |p| p.1);
    let time_format = values.time.patterns().map_or("hh:mm:ss", |p| p.1);
    match (moment.date, moment.time) {
        (Some(d), time) => {
            let date =
                ExcelDateTime::from_ymd(d.year().try_into().ok()?, d.month() as u8, d.day() as u8)
                    .ok()?;
            match time {
                Some(t) => Some((
                    date.and_hms(t.hour() as u16, t.minute() as u8, seconds(t))
                        .ok()?,
                    format!("{date_format} {time_format}"),
                )),
                None => Some((date, date_format.to_owned())),
            }
        }
        (None, Some(t)) => Some((
            ExcelDateTime::from_hms(t.hour() as u16, t.minute() as u8, seconds(t)).ok()?,
            time_format.to_owned(),
        )),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(date: DateStyle, time: TimeStyle) -> Values {
        Values {
            date,
            time,
            decimal: Decimal::Point,
        }
    }

    #[test]
    fn dates_and_times_take_the_form_chosen() {
        let v = values(DateStyle::DayDots, TimeStyle::Twelve);
        assert_eq!(
            text("2026-09-30 20:05:00+00", Kind::Moment, &v).unwrap(),
            "30.09.2026 08:05:00 PM +00"
        );
        assert_eq!(text("2026-09-30", Kind::Date, &v).unwrap(), "30.09.2026");
        assert_eq!(text("07:04:05.5", Kind::Time, &v).unwrap(), "07:04:05 AM");
        // SQL Server's datetimeoffset, a fraction and a spaced offset.
        let v = values(DateStyle::Iso, TimeStyle::Fractions);
        assert_eq!(
            text("2026-09-30 20:00:00.1250000 +02:00", Kind::Moment, &v).unwrap(),
            "2026-09-30 20:00:00.125 +02:00"
        );
        // The date's form alone keeps the time with its fraction.
        let v = values(DateStyle::Slashes, TimeStyle::Given);
        assert_eq!(
            text("2026-09-30T20:00:00.5", Kind::Moment, &v).unwrap(),
            "2026/09/30 20:00:00.500"
        );
        assert_eq!(text("not a date", Kind::Moment, &v), None);
        assert_eq!(text("2026-09-30", Kind::Date, &Values::default()), None);
    }

    #[test]
    fn numbers_take_the_decimal_comma() {
        let v = Values {
            decimal: Decimal::Comma,
            ..Values::default()
        };
        assert_eq!(text("2850.5", Kind::Number, &v).unwrap(), "2850,5");
        assert_eq!(text("a.b", Kind::Other, &v), None);
    }

    #[test]
    fn excel_dates_are_dates() {
        let v = values(DateStyle::Iso, TimeStyle::Minutes);
        let (_, format) = excel("2026-09-30 20:05:00", Kind::Moment, &v).unwrap();
        assert_eq!(format, "yyyy-mm-dd hh:mm");
        assert!(excel("2026-09-30", Kind::Date, &Values::default()).is_none());
        assert!(excel("x", Kind::Date, &v).is_none());
    }
}
