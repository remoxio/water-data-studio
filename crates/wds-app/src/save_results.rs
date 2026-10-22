//! Save Results: a result's rows as a file, or onto the clipboard, as CSV,
//! an Excel workbook, JSON or XML, each with options of its own.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::export::{
    self, Delimiter, ENCODINGS, Format, JsonRows, LineBreak, Listed, QuoteMark, Settings, XmlValues,
};
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::result_grid::ResultGrid;
use crate::table_form::{Choice, choice, input, picked};

const WIDTH: f32 = 640.;
const BODY_HEIGHT: f32 = 590.;
/// Where Options keeps the dialog's choices.
const KEPT: &str = "save_results";
const PREVIEW_ROWS: usize = 100;
const TABS: [&str; 2] = ["Options", "Preview"];

/// A result to save: its label and its grid.
pub type Shown = (String, Entity<TableState<ResultGrid>>);

/// Opens on result `selected`, as last saved.
pub fn open(results: Vec<Shown>, selected: usize, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| SaveResults::new(results, selected, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title("Save Results")
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

struct SaveResults {
    results: Vec<Shown>,
    result: Choice,
    tab: usize,
    format: Choice,
    file: Entity<InputState>,
    /// The file the file chooser gave; it asked about replacing it.
    chosen: Option<PathBuf>,
    encoding: Choice,
    line_break: Choice,
    delimiter: Choice,
    quote: Choice,
    csv_null: Entity<InputState>,
    sheet: Entity<InputState>,
    excel_null: Entity<InputState>,
    json_rows: Choice,
    root: Entity<InputState>,
    row: Entity<InputState>,
    xml_values: Choice,
    /// What the checkboxes set; the rest is read from the controls.
    settings: Settings,
    preview: Entity<EditorState>,
    /// How many of the rows the preview shows, when not all.
    preview_note: Option<String>,
    _subscriptions: Vec<Subscription>,
}

fn listed<T: Listed>(current: T, window: &mut Window, cx: &mut App) -> Choice {
    let labels: Vec<SharedString> = T::ALL.iter().map(|item| item.label().into()).collect();
    choice(&labels, current.label(), window, cx)
}

fn chosen<T: Listed>(state: &Choice, otherwise: T, cx: &App) -> T {
    T::of_label(&picked(state, cx)).unwrap_or(otherwise)
}

fn default_name(ix: usize, count: usize, format: Format) -> String {
    match count {
        1 => format!("result.{}", format.extension()),
        _ => format!("result-{}.{}", ix + 1, format.extension()),
    }
}

/// The last folder saved to, else home.
fn folder(settings: &Settings) -> PathBuf {
    settings
        .folder
        .clone()
        .filter(|folder| folder.is_dir())
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn keep(settings: &Settings, cx: &mut App) {
    let Ok(value) = serde_json::to_value(settings) else {
        return;
    };
    cx.update_global::<Options, _>(|options, _| {
        options.keep(KEPT, value);
        let _ = options.save();
    });
}

impl SaveResults {
    fn new(
        results: Vec<Shown>,
        selected: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings: Settings = cx
            .global::<Options>()
            .kept(KEPT)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let selected = selected.min(results.len().saturating_sub(1));
        let labels: Vec<SharedString> = results
            .iter()
            .map(|(label, _)| label.clone().into())
            .collect();
        let current = labels.get(selected).cloned().unwrap_or_default();
        let result = choice(&labels, &current, window, cx);
        let path = folder(&settings).join(default_name(selected, results.len(), settings.format));
        let encodings: Vec<SharedString> = ENCODINGS.iter().map(|name| (*name).into()).collect();
        let format = listed(settings.format, window, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &format,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.format_changed(window, cx)
                },
            ),
            cx.subscribe_in(
                &result,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.result_changed(window, cx)
                },
            ),
        ];
        Self {
            result,
            tab: 0,
            format,
            file: input(&path.display().to_string(), window, cx),
            chosen: None,
            encoding: choice(&encodings, &settings.encoding, window, cx),
            line_break: listed(settings.line_break, window, cx),
            delimiter: listed(settings.csv.delimiter, window, cx),
            quote: listed(settings.csv.quote, window, cx),
            csv_null: input(&settings.csv.null, window, cx),
            sheet: input(&settings.excel.sheet, window, cx),
            excel_null: input(&settings.excel.null, window, cx),
            json_rows: listed(settings.json.rows, window, cx),
            root: input(&settings.xml.root, window, cx),
            row: input(&settings.xml.row, window, cx),
            xml_values: listed(settings.xml.values, window, cx),
            preview: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("text")
                    .line_number(false)
                    .folding(false)
            }),
            preview_note: None,
            results,
            settings,
            _subscriptions: subscriptions,
        }
    }

    fn selected(&self, cx: &App) -> usize {
        self.result
            .read(cx)
            .selected_index(cx)
            .map_or(0, |ix| ix.row)
    }

    fn grid(&self, cx: &App) -> Entity<TableState<ResultGrid>> {
        let ix = self.selected(cx).min(self.results.len() - 1);
        self.results[ix].1.clone()
    }

    fn settings(&self, cx: &App) -> Settings {
        let text = |state: &Entity<InputState>| state.read(cx).value().to_string();
        let mut settings = self.settings.clone();
        settings.format = chosen(&self.format, Format::Csv, cx);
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
        settings
    }

    /// The file to save to; a relative one goes in the last folder.
    fn path(&self, cx: &App) -> Option<PathBuf> {
        let text = self.file.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return None;
        }
        let path = match (text.strip_prefix("~/"), dirs::home_dir()) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(text),
        };
        Some(match path.is_relative() {
            true => folder(&self.settings).join(path),
            false => path,
        })
    }

    fn set_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = path.display().to_string();
        self.file
            .update(cx, |file, cx| file.set_value(text, window, cx));
    }

    /// A file named for its format takes the new one's extension.
    fn format_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let format = chosen(&self.format, Format::Csv, cx);
        let path = PathBuf::from(self.file.read(cx).value().trim());
        if Format::of_path(&path).is_some() {
            self.set_file(&path.with_extension(format.extension()), window, cx);
        }
        cx.notify();
    }

    /// A file named for its result is named for the new one.
    fn result_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = PathBuf::from(self.file.read(cx).value().trim());
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        let named = stem == "result"
            || stem
                .strip_prefix("result-")
                .is_some_and(|n| n.parse::<usize>().is_ok());
        if named {
            let format = chosen(&self.format, Format::Csv, cx);
            let name = default_name(self.selected(cx), self.results.len(), format);
            self.set_file(&path.with_file_name(name), window, cx);
        }
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        let path = self.path(cx);
        let folder = path
            .as_deref()
            .and_then(Path::parent)
            .filter(|parent| parent.is_dir())
            .map_or_else(|| folder(&settings), Path::to_path_buf);
        let name = path
            .as_deref()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                default_name(self.selected(cx), self.results.len(), settings.format)
            });
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(err)) => {
                    let text = format!("The file chooser did not open: {err}");
                    let _ = this.update_in(cx, |_, window, cx| {
                        Message::error("Save Results", text).show(window, cx)
                    });
                    return;
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_file(&path, window, cx);
                if let Some(format) = Format::of_path(&path) {
                    let ix = Format::ALL.iter().position(|f| *f == format);
                    this.format.update(cx, |select, cx| {
                        select.set_selected_index(ix.map(IndexPath::new), window, cx)
                    });
                }
                this.chosen = Some(path);
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path(cx) else {
            Message::warning("Save Results", "Name the file to save to.").show(window, cx);
            return;
        };
        if path.is_dir() {
            let text = format!("{} is a folder.", path.display());
            Message::warning("Save Results", text).show(window, cx);
            return;
        }
        if path.exists() && self.chosen.as_ref() != Some(&path) {
            let this = cx.entity().downgrade();
            let text = format!("{} already exists. Replace it?", path.display());
            Message::question("Save Results", text)
                .buttons(&["Replace", "Cancel"], 1)
                .ask(window, cx, move |answer, window, cx| {
                    if answer == Some(0) {
                        let _ = this.update(cx, |this, cx| this.write(path, window, cx));
                    }
                });
            return;
        }
        self.write(path, window, cx);
    }

    fn write(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let mut settings = self.settings(cx);
        let grid = self.grid(cx);
        match export::save(grid.read(cx).delegate(), &settings, &path) {
            Ok(lost) => {
                settings.folder = path.parent().map(Path::to_path_buf);
                keep(&settings, cx);
                window.close_dialog(cx);
                let text = format!("Saved to {}", path.display());
                window.push_notification(Notification::info(text), cx);
                if lost {
                    let text = format!(
                        "Some characters have no place in {}; they were saved as ?.",
                        settings.encoding
                    );
                    window.push_notification(Notification::warning(text), cx);
                }
            }
            Err(err) => {
                let text = format!("{} could not be saved: {err}", path.display());
                Message::error("Save Results", text).show(window, cx);
            }
        }
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        let grid = self.grid(cx);
        let Some(text) = export::text(grid.read(cx).delegate(), &settings, usize::MAX) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        keep(&settings, cx);
        window.close_dialog(cx);
        window.push_notification(Notification::info("The results are on the clipboard."), cx);
    }

    fn show_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == 1 {
            let settings = self.settings(cx);
            let grid = self.grid(cx);
            let (rows, _) = grid.read(cx).delegate().counts();
            self.preview_note = (rows > PREVIEW_ROWS && settings.format != Format::Excel)
                .then(|| format!("The first {PREVIEW_ROWS} of {rows} rows"));
            let text = export::text(grid.read(cx).delegate(), &settings, PREVIEW_ROWS)
                .map(|text| text.replace("\r\n", "\n"))
                .unwrap_or_else(|| "An Excel workbook has no text to show.".into());
            self.preview
                .update(cx, |preview, cx| preview.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn render_format(&self, format: Format, cx: &mut Context<Self>) -> Div {
        let check =
            |id: &'static str, label: &'static str, checked: bool, set: fn(&mut Settings, bool)| {
                field(
                    "",
                    Checkbox::new(id)
                        .label(label)
                        .checked(checked)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            set(&mut this.settings, *checked);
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
                .child(field("Sheet name:", Input::new(&self.sheet)))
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
        }
    }

    fn render_options(&self, format: Format, cx: &mut Context<Self>) -> Div {
        let excel = format == Format::Excel;
        let title = match format {
            Format::Csv => "CSV Options",
            Format::Excel => "Excel Options",
            Format::Json => "JSON Options",
            Format::Xml => "XML Options",
        };
        v_flex()
            .gap_2()
            .child(section("Save To", cx))
            .when(self.results.len() > 1, |options| {
                options.child(field("Result:", Select::new(&self.result)))
            })
            .child(field("Format:", Select::new(&self.format)))
            .child(field(
                "File:",
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.file)))
                    .child(
                        Button::new("browse")
                            .outline()
                            .label("Browse…")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            ))
            .child(field(
                "Encoding:",
                Select::new(&self.encoding).disabled(excel),
            ))
            .child(field(
                "Line breaks:",
                Select::new(&self.line_break).disabled(excel),
            ))
            .child(section(title, cx))
            .child(self.render_format(format, cx))
    }
}

impl Render for SaveResults {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let format = chosen(&self.format, Format::Csv, cx);
        let page = match self.tab {
            0 => self.render_options(format, cx).into_any_element(),
            _ => v_flex()
                .flex_1()
                .min_h_0()
                .gap_1()
                .when_some(self.preview_note.clone(), |page, note| {
                    page.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(note),
                    )
                })
                .child(Editor::new(&self.preview).readonly(true).flex_1())
                .into_any_element(),
        };
        let border = cx.theme().border;
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(
                TabBar::new("save-results-tabs")
                    .underline()
                    .selected_index(self.tab)
                    .children(TABS.map(|label| Tab::new().label(label)))
                    .on_click(
                        cx.listener(|this, ix: &usize, window, cx| this.show_tab(*ix, window, cx)),
                    ),
            )
            .child(page)
            .when(self.tab == 0, |body| body.child(div().flex_1()))
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(div().flex_1())
                    .child(
                        Button::new("save")
                            .primary()
                            .label("Save to File")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("copy")
                            .outline()
                            .label("Copy to Clipboard")
                            .disabled(format == Format::Excel)
                            .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx))),
                    )
                    .child(
                        Button::new("cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
