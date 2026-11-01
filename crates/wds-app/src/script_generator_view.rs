//! The Schema Script Generator's tab: the script, the steps opened again
//! to change it, Generate Again, and Save As.

use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data_compare::Services;
use crate::grid::tool_button;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::script_generator::{self as setup, Generator, Progress, Settings};
use crate::servers::ServerId;
use crate::sql_highlighter;
use crate::work_area::{Document, DocumentEvent};

pub struct ScriptView {
    services: Services,
    settings: Settings,
    editor: Entity<EditorState>,
    /// While the script is generated again: how far it is.
    progress: Option<Progress>,
    /// The text last saved to a file.
    saved: Option<String>,
    focus: FocusHandle,
}

impl ScriptView {
    pub fn new(
        services: Services,
        settings: Settings,
        script: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, None, cx);
            editor.set_value(script.to_owned(), window, cx);
            editor
        });
        Self {
            services,
            settings,
            editor,
            progress: None,
            saved: None,
            focus: cx.focus_handle(),
        }
    }

    pub fn set_script(
        &mut self,
        settings: Settings,
        script: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = settings;
        self.saved = None;
        self.editor
            .update(cx, |editor, cx| editor.set_value(script, window, cx));
        cx.notify();
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        setup::open(
            self.services.clone(),
            self.settings.clone(),
            true,
            Some(setup::Tab::Script(cx.entity().downgrade())),
            window,
            cx,
        );
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.progress.is_some() {
            return;
        }
        self.progress = Some(Progress {
            doing: "Starting…".into(),
            percent: 0.,
        });
        cx.notify();
        let settings = self.settings.clone();
        let this = cx.entity().downgrade();
        let progress = move |progress: Progress, cx: &mut AsyncApp| {
            let _ = this.update(cx, |this, cx| {
                this.progress = Some(progress);
                cx.notify();
            });
        };
        let done = setup::generate(&self.services, settings.clone(), progress, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.progress = None;
                match result {
                    Ok(script) => this.set_script(settings, script, window, cx),
                    Err(err) => Message::error("Schema Script Generator", err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let script = self.editor.read(cx).value().to_string();
        let name = match &self.settings.schema {
            _ if self.settings.generator == Generator::Server => {
                self.services.name(&self.settings.server, cx)
            }
            Some(schema) => format!("{}.{schema}", self.settings.database),
            None => self.settings.database.clone(),
        };
        let server = self.settings.server.clone();
        let this = cx.entity().downgrade();
        let _ = self.services.workspace.update(cx, |workspace, cx| {
            let text = script.clone();
            workspace.save_script(&server, &name, script, window, cx, move |_, cx| {
                let _ = this.update(cx, |this, _| this.saved = Some(text));
            })
        });
    }

    /// The script in a Query Analyzer of its database, to run.
    fn open_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let script = self.editor.read(cx).value().to_string();
        let server = self.settings.server.clone();
        let database = match self.settings.generator {
            Generator::Server => self
                .services
                .registry
                .read(cx)
                .get(&server)
                .map(|reg| reg.database.clone())
                .unwrap_or_default(),
            Generator::Schema | Generator::Er | Generator::Data => self.settings.database.clone(),
        };
        let schema = self.settings.schema.clone();
        let _ = self.services.workspace.update(cx, |workspace, cx| {
            workspace.open_query(&server, database, schema, &script, window, cx)
        });
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.progress.is_some();
        h_flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                tool_button("edit", AppIcon::SlidersHorizontal, "Change")
                    .ghost()
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
            )
            .child(
                tool_button("generate", AppIcon::RefreshCw, "Generate Again")
                    .ghost()
                    .small()
                    .loading(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.generate(window, cx))),
            )
            .child(
                tool_button("save", AppIcon::Save, "Save As")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .child(
                tool_button("query", AppIcon::SquareTerminal, "Open in Query Analyzer")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| this.open_query(window, cx))),
            )
            .when_some(self.progress.clone(), |bar, progress| {
                bar.child(
                    h_flex()
                        .gap_2()
                        .ml_2()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(progress.doing)
                        .child(
                            Bar::new("generating")
                                .small()
                                .w(px(160.))
                                .value(progress.percent),
                        ),
                )
            })
    }
}

impl EventEmitter<DocumentEvent> for ScriptView {}

impl Focusable for ScriptView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for ScriptView {
    fn title(&self, cx: &App) -> SharedString {
        format!("Script: {}", self.settings.label(&self.services, cx)).into()
    }

    fn server(&self) -> Option<&ServerId> {
        Some(&self.settings.server)
    }

    fn has_changes(&self, cx: &App) -> bool {
        self.saved.as_deref() != Some(self.editor.read(cx).value().as_ref())
    }

    fn discard_text(&self) -> &'static str {
        "Closing the tab will discard the script."
    }
}

impl Render for ScriptView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(&self.editor).size_full()),
            )
    }
}
