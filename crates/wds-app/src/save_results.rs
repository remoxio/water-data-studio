//! Save Results: results' rows as a file: CSV, an Excel workbook, JSON, XML
//! or text, each with options of its own.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ActiveTheme, Disableable, IndexPath, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{footer, line_over, ok_cancel};

use crate::export::{self, Format, Settings};
use crate::format_options::{self, FormatOptions};
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::result_grid::ResultGrid;
use crate::table_form::input;

const WIDTH: f32 = 640.;
const BODY_HEIGHT: f32 = 590.;
/// Where Options keeps the dialog's choices.
const KEPT: &str = "save_results";
const PREVIEW_ROWS: usize = 100;
const TABS: [&str; 2] = ["Options", "Preview"];

/// The results to save, and what the dialog tells of them.
pub struct Saved {
    pub grids: Vec<Entity<TableState<ResultGrid>>>,
    pub label: String,
    /// The Text tab as it shows them all; none for a single grid.
    pub page: Option<String>,
    /// A grid's place among several: its file is named for it.
    pub number: Option<usize>,
}

/// Opens with the choices last saved with.
pub fn open(saved: Saved, window: &mut Window, cx: &mut App) {
    let build = move |main, window: &mut Window, cx: &mut App| {
        cx.new(|cx| SaveResults::new(saved, main, window, cx))
    };
    let size = size(px(WIDTH), px(BODY_HEIGHT + 60.));
    dialog_window::show("Save Results".into(), size, window, cx, build, |_, _, _| {
        false
    });
}

struct SaveResults {
    saved: Saved,
    tab: usize,
    file: Entity<InputState>,
    /// The file the file chooser gave; it asked about replacing it.
    chosen: Option<PathBuf>,
    options: FormatOptions,
    /// The last folder saved to.
    folder: Option<PathBuf>,
    preview: Entity<EditorState>,
    /// How many of the rows the preview shows, when not all.
    preview_note: Option<String>,
    _subscriptions: Vec<Subscription>,
    main: Option<Main>,
    saving: bool,
}

fn default_name(saved: &Saved, format: Format) -> String {
    let extension = format.extension_for(saved.grids.len());
    match (saved.number, saved.grids.len()) {
        (Some(n), _) => format!("result-{n}.{extension}"),
        (None, 1) => format!("result.{extension}"),
        (None, _) => format!("results.{extension}"),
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
    fn new(saved: Saved, main: Option<Main>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings: Settings = cx
            .global::<Options>()
            .kept(KEPT)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let mut settings = settings;
        if !Format::SAVED.contains(&settings.format) {
            settings.format = Format::Csv;
        }
        let path = folder(&settings).join(default_name(&saved, settings.format));
        let folder = settings.folder.clone();
        let options = FormatOptions::new(settings, Format::SAVED, window, cx);
        let subscriptions = vec![cx.subscribe_in(
            &options.format,
            window,
            |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                this.format_changed(window, cx)
            },
        )];
        Self {
            saved,
            tab: 0,
            file: input(&path.display().to_string(), window, cx),
            chosen: None,
            options,
            folder,
            preview: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("text")
                    .line_number(false)
                    .folding(false)
            }),
            preview_note: None,
            _subscriptions: subscriptions,
            main,
            saving: false,
        }
    }

    fn grids<'a>(&self, cx: &'a App) -> Vec<&'a ResultGrid> {
        self.saved
            .grids
            .iter()
            .map(|grid| grid.read(cx).delegate())
            .collect()
    }

    fn settings(&self, cx: &App) -> Settings {
        Settings {
            folder: self.folder.clone(),
            ..self.options.read(cx)
        }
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
            true => folder(&self.settings(cx)).join(path),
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
        let format = self.options.format(cx);
        let path = PathBuf::from(self.file.read(cx).value().trim());
        if Format::of_path(&path).is_some() {
            let extension = format.extension_for(self.saved.grids.len());
            self.set_file(&path.with_extension(extension), window, cx);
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
            .unwrap_or_else(|| default_name(&self.saved, settings.format));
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
                    let ix = Format::SAVED.iter().position(|f| *f == format);
                    this.options.format.update(cx, |select, cx| {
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
        let settings = self.settings(cx);
        // A copy of the rows, written off the UI thread: big results take long.
        let tables: Vec<_> = self
            .grids(cx)
            .iter()
            .map(|grid| grid.shown_table(usize::MAX))
            .collect();
        let (page, job) = (self.saved.page.clone(), (settings.clone(), path.clone()));
        let saving = cx.background_spawn(async move {
            let grids: Vec<ResultGrid> = tables.into_iter().map(ResultGrid::new).collect();
            let grids: Vec<&ResultGrid> = grids.iter().collect();
            export::save(&grids, page.as_deref(), &job.0, &job.1)
        });
        self.saving = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved = saving.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                cx.notify();
                this.saved(saved, settings, path, window, cx)
            });
        })
        .detach();
    }

    fn saved(
        &mut self,
        saved: Result<bool, String>,
        mut settings: Settings,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match saved {
            Ok(lost) => {
                settings.folder = path.parent().map(Path::to_path_buf);
                keep(&settings, cx);
                dialog_window::close(window, cx);
                let text = format!("Saved to {}", path.display());
                let lost = lost.then(|| {
                    format!(
                        "Some characters have no place in {}; they were saved as ?.",
                        settings.encoding
                    )
                });
                dialog_window::answer(self.main, window, cx, move |window, cx| {
                    window.push_notification(Notification::info(text), cx);
                    if let Some(text) = lost {
                        window.push_notification(Notification::warning(text), cx);
                    }
                });
            }
            Err(err) => {
                let text = format!("{} could not be saved: {err}", path.display());
                Message::error("Save Results", text).show(window, cx);
            }
        }
    }

    fn show_tab(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == 1 {
            let settings = self.settings(cx);
            let most = self
                .grids(cx)
                .iter()
                .map(|grid| grid.counts().0)
                .max()
                .unwrap_or_default();
            let several = self.saved.grids.len() > 1;
            self.preview_note =
                (most > PREVIEW_ROWS && settings.format != Format::Excel).then(|| match several {
                    true => format!("The first {PREVIEW_ROWS} rows of each result"),
                    false => format!("The first {PREVIEW_ROWS} of {most} rows"),
                });
            let page = self.saved.page.as_deref();
            let text = export::text(&self.grids(cx), page, &settings, PREVIEW_ROWS)
                .map(|text| text.replace("\r\n", "\n"))
                .unwrap_or_else(|| "An Excel workbook has no text to show.".into());
            self.preview
                .update(cx, |preview, cx| preview.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn render_options(&self, format: Format, cx: &mut Context<Self>) -> Div {
        let zipped = format.zipped(self.saved.grids.len());
        v_flex()
            .gap_2()
            .child(section("Save To", cx))
            .child(field(
                "Results:",
                div().text_sm().child(self.saved.label.clone()),
            ))
            .child(field("Format:", Select::new(&self.options.format)))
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
            .child(self.options.render_encoding(format))
            .when(zipped, |options| {
                options.child(field(
                    "",
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Several results go in a zip, a CSV file each."),
                ))
            })
            .child(section(format_options::title(format), cx))
            .child(
                self.options
                    .render(format, false, cx, |this: &mut Self| &mut this.options),
            )
    }
}

impl Render for SaveResults {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let format = self.options.format(cx);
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
                line_over(footer(cx), px(12.), cx).children(ok_cancel(
                    Button::new("save")
                        .primary()
                        .label("Save to File")
                        .disabled(self.saving)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    Button::new("cancel")
                        .outline()
                        .label("Cancel")
                        .on_click(|_, window, cx| dialog_window::close(window, cx)),
                )),
            )
    }
}
