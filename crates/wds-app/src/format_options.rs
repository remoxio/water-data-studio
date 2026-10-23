//! The choices of how rows are written to a file, as Save Results and
//! Export Data ask for them: the format, encoding and line breaks, and each
//! format's own options.

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::export::{
    Delimiter, ENCODINGS, Format, JsonRows, LineBreak, Listed, QuoteMark, Settings, XmlValues,
};
use crate::register_dialog::field;
use crate::table_form::{Choice, choice, input, picked};

/// What one INSERT can take.
const ROWS_PER_INSERT: [&str; 4] = ["1", "10", "100", "1000"];

pub fn listed<T: Listed>(items: &[T], current: T, window: &mut Window, cx: &mut App) -> Choice {
    let labels: Vec<SharedString> = items.iter().map(|item| item.label().into()).collect();
    choice(&labels, current.label(), window, cx)
}

pub fn chosen<T: Listed>(state: &Choice, otherwise: T, cx: &App) -> T {
    T::of_label(&picked(state, cx)).unwrap_or(otherwise)
}

pub struct FormatOptions {
    pub format: Choice,
    pub encoding: Choice,
    pub line_break: Choice,
    delimiter: Choice,
    quote: Choice,
    csv_null: Entity<InputState>,
    sheet: Entity<InputState>,
    excel_null: Entity<InputState>,
    json_rows: Choice,
    root: Entity<InputState>,
    row: Entity<InputState>,
    xml_values: Choice,
    rows_per_insert: Choice,
    /// What the checkboxes set; the rest is read from the controls.
    pub settings: Settings,
}

impl FormatOptions {
    /// The controls for `settings`, offering `formats`.
    pub fn new(settings: Settings, formats: &[Format], window: &mut Window, cx: &mut App) -> Self {
        let encodings: Vec<SharedString> = ENCODINGS.iter().map(|name| (*name).into()).collect();
        let rows: Vec<SharedString> = ROWS_PER_INSERT.iter().map(|n| (*n).into()).collect();
        let per_insert = settings.sql.rows_per_insert.to_string();
        Self {
            format: listed(formats, settings.format, window, cx),
            encoding: choice(&encodings, &settings.encoding, window, cx),
            line_break: listed(LineBreak::ALL, settings.line_break, window, cx),
            delimiter: listed(Delimiter::ALL, settings.csv.delimiter, window, cx),
            quote: listed(QuoteMark::ALL, settings.csv.quote, window, cx),
            csv_null: input(&settings.csv.null, window, cx),
            sheet: input(&settings.excel.sheet, window, cx),
            excel_null: input(&settings.excel.null, window, cx),
            json_rows: listed(JsonRows::ALL, settings.json.rows, window, cx),
            root: input(&settings.xml.root, window, cx),
            row: input(&settings.xml.row, window, cx),
            xml_values: listed(XmlValues::ALL, settings.xml.values, window, cx),
            rows_per_insert: choice(&rows, &per_insert, window, cx),
            settings,
        }
    }

    pub fn format(&self, cx: &App) -> Format {
        chosen(&self.format, Format::Csv, cx)
    }

    /// The settings as the controls have them.
    pub fn read(&self, cx: &App) -> Settings {
        let text = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let mut settings = self.settings.clone();
        settings.format = self.format(cx);
        settings.encoding = picked(&self.encoding, cx);
        settings.line_break = chosen(&self.line_break, LineBreak::default(), cx);
        settings.csv.delimiter = chosen(&self.delimiter, Delimiter::Comma, cx);
        settings.csv.quote = chosen(&self.quote, QuoteMark::Double, cx);
        settings.csv.null = text(&self.csv_null);
        settings.excel.sheet = text(&self.sheet).trim().to_owned();
        settings.excel.null = text(&self.excel_null);
        settings.json.rows = chosen(&self.json_rows, JsonRows::Objects, cx);
        settings.xml.root = text(&self.root);
        settings.xml.row = text(&self.row);
        settings.xml.values = chosen(&self.xml_values, XmlValues::Attributed, cx);
        settings.sql.rows_per_insert = picked(&self.rows_per_insert, cx).parse().unwrap_or(1);
        settings
    }

    pub fn render_encoding(&self, format: Format) -> impl IntoElement {
        let binary = format == Format::Excel;
        v_flex()
            .gap_2()
            .child(field(
                "Encoding:",
                Select::new(&self.encoding).disabled(binary),
            ))
            .child(field(
                "Line breaks:",
                Select::new(&self.line_break).disabled(binary),
            ))
    }

    /// The format's own options; `tables` leaves out a sheet's name, which
    /// is the table's. `of` finds the options in the view `V` they are in.
    pub fn render<V: 'static>(
        &self,
        format: Format,
        tables: bool,
        cx: &mut Context<V>,
        of: fn(&mut V) -> &mut Self,
    ) -> Div {
        let check =
            |id: &'static str, label: &'static str, checked: bool, set: fn(&mut Settings, bool)| {
                field(
                    "",
                    Checkbox::new(id)
                        .label(label)
                        .checked(checked)
                        .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                            set(&mut of(view).settings, *checked);
                            cx.notify();
                        })),
                )
            };
        let s = &self.settings;
        let options = v_flex().gap_2();
        match format {
            Format::Csv => options
                .child(field("Delimiter:", Select::new(&self.delimiter)))
                .child(field("Quote:", Select::new(&self.quote)))
                .child(field("NULL as:", Input::new(&self.csv_null)))
                .child(check(
                    "csv-names",
                    "Column names as the first row",
                    s.csv.column_names,
                    |s, on| s.csv.column_names = on,
                ))
                .child(check(
                    "csv-numbers",
                    "Row numbers as the first column",
                    s.csv.row_numbers,
                    |s, on| s.csv.row_numbers = on,
                )),
            Format::Excel => options
                .when(!tables, |options| {
                    options.child(field("Sheet name:", Input::new(&self.sheet)))
                })
                .child(field("NULL as:", Input::new(&self.excel_null)))
                .child(check(
                    "excel-names",
                    "Column names as the first row",
                    s.excel.column_names,
                    |s, on| s.excel.column_names = on,
                ))
                .child(check(
                    "excel-numbers",
                    "Row numbers as the first column",
                    s.excel.row_numbers,
                    |s, on| s.excel.row_numbers = on,
                ))
                .child(check(
                    "excel-fit",
                    "Columns as wide as their values",
                    s.excel.fit_columns,
                    |s, on| s.excel.fit_columns = on,
                )),
            Format::Json => options
                .child(field("Rows as:", Select::new(&self.json_rows)))
                .child(check("json-indent", "Indented", s.json.indent, |s, on| {
                    s.json.indent = on
                })),
            Format::Xml => options
                .child(field("Root element:", Input::new(&self.root)))
                .child(field("Row element:", Input::new(&self.row)))
                .child(field("Values as:", Select::new(&self.xml_values)))
                .child(check("xml-indent", "Indented", s.xml.indent, |s, on| {
                    s.xml.indent = on
                }))
                .child(check(
                    "xml-nulls",
                    "Leave NULL values out",
                    s.xml.leave_out_nulls,
                    |s, on| s.xml.leave_out_nulls = on,
                )),
            Format::Text => options.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(match tables {
                        true => "The rows as the Text tab shows them.",
                        false => "The results as the Text tab shows them.",
                    }),
            ),
            Format::Sql => options
                .child(field(
                    "Rows per INSERT:",
                    Select::new(&self.rows_per_insert),
                ))
                .child(check(
                    "sql-create",
                    "CREATE TABLE first; foreign keys and triggers after the rows",
                    s.sql.create,
                    |s, on| s.sql.create = on,
                ))
                .child(check(
                    "sql-qualify",
                    "Names with their schema",
                    s.sql.qualify,
                    |s, on| s.sql.qualify = on,
                ))
                .child(field(
                    "",
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Names are quoted, and statements end, as File › Options › \
                             Scripts set them. Oracle takes a row per INSERT.",
                        ),
                )),
        }
    }
}

/// The title of a format's options.
pub fn title(format: Format) -> &'static str {
    match format {
        Format::Csv => "CSV Options",
        Format::Excel => "Excel Options",
        Format::Json => "JSON Options",
        Format::Xml => "XML Options",
        Format::Text => "Text",
        Format::Sql => "SQL Options",
    }
}
