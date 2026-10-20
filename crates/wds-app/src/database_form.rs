//! Create Database.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::{Dialect, Node};

use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice};
use crate::work_area::{Document, DocumentEvent, button_bar};

const DEFAULT_TABLESPACE: &str = "<DEFAULT>";
const GENERAL: usize = 0;
const PREVIEW_SQL: usize = 1;

pub struct DatabaseForm {
    servers: WeakEntity<ServersPanel>,
    dialect: Dialect,
    server: String,
    /// The database the statement runs in.
    connect_to: String,
    name: Entity<InputState>,
    tablespace: Choice,
    template: Choice,
    preview: Entity<EditorState>,
    page: usize,
    creating: bool,
}

impl DatabaseForm {
    /// `tablespaces` and `databases` are the dropdowns' choices.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        servers: WeakEntity<ServersPanel>,
        dialect: Dialect,
        server: String,
        connect_to: String,
        tablespaces: Vec<SharedString>,
        databases: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut tablespace_items = vec![SharedString::from(DEFAULT_TABLESPACE)];
        tablespace_items.extend(tablespaces);
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(dialect), cx);
            editor
        });
        Self {
            servers,
            dialect,
            server,
            connect_to,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("<NEW_DATABASE_NAME>")),
            tablespace: choice(&tablespace_items, DEFAULT_TABLESPACE, window, cx),
            template: choice(&databases, "template0", window, cx),
            preview,
            page: GENERAL,
            creating: false,
        }
    }

    fn picked(state: &Choice, cx: &App) -> String {
        state
            .read(cx)
            .selected_value()
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    fn statement(&self, cx: &App) -> Result<String, &'static str> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Required: Database name");
        }
        let tablespace = Self::picked(&self.tablespace, cx);
        let tablespace = if tablespace == DEFAULT_TABLESPACE {
            ""
        } else {
            &tablespace
        };
        let template = Self::picked(&self.template, cx);
        let quote = cx.global::<Options>().quote(self.dialect);
        Ok(self
            .dialect
            .forms()
            .create_database(&name, &template, tablespace, quote))
    }

    fn show_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == PREVIEW_SQL {
            let sql = match self.statement(cx) {
                Ok(sql) => {
                    let separator = cx.global::<Options>().separator(self.dialect);
                    wds_catalog::script(&[sql], &separator)
                }
                Err(missing) => format!("/* {missing} */"),
            };
            self.preview
                .update(cx, |preview, cx| preview.set_value(sql, window, cx));
        }
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let sql = match self.statement(cx) {
            Ok(sql) => sql,
            Err(missing) => return Message::warning("Create: Database", missing).show(window, cx),
        };
        let (server, connect_to) = (self.server.clone(), self.connect_to.clone());
        let Ok(done) = self
            .servers
            .update(cx, |servers, _| servers.execute(&server, &connect_to, sql))
        else {
            return;
        };
        self.creating = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.creating = false;
                cx.notify();
                match result {
                    Ok(()) => {
                        let server = this.server.clone();
                        let _ = this.servers.update(cx, |servers, cx| {
                            servers.reload(&server, &Node::Databases, window, cx)
                        });
                        cx.emit(DocumentEvent::Done);
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn render_general(&self) -> AnyElement {
        let features = self.dialect.forms().database_features();
        v_flex()
            .size_full()
            .gap_2()
            .child(field("Name:", Input::new(&self.name)))
            .when_some(features.tablespace, |form, label| {
                form.child(field(format!("{label}:"), Select::new(&self.tablespace)))
            })
            .when(features.template, |form| {
                form.child(field("Template:", Select::new(&self.template)))
            })
            .into_any_element()
    }

    fn render_preview(&self) -> AnyElement {
        v_flex()
            .size_full()
            .gap_1()
            .child(div().text_sm().child("SQL Preview"))
            .child(Editor::new(&self.preview).readonly(true).flex_1())
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for DatabaseForm {}

impl Focusable for DatabaseForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for DatabaseForm {
    fn title(&self, _: &App) -> SharedString {
        "Create: Database".into()
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.name.read(cx).value().trim().is_empty()
    }
}

impl Render for DatabaseForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            PREVIEW_SQL => self.render_preview(),
            _ => self.render_general(),
        };
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_3()
                    .child(
                        TabBar::new("database-pages")
                            .underline()
                            .selected_index(self.page)
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::Database).small())
                                    .label("General"),
                            )
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::FileCode).small())
                                    .label("Preview SQL"),
                            )
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                this.show_page(*ix, window, cx)
                            })),
                    )
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(
                button_bar(cx)
                    .child(
                        Button::new("create")
                            .primary()
                            .label("Create")
                            .loading(self.creating)
                            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    )
                    .child(
                        Button::new("close")
                            .outline()
                            .label("Close")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::Close))),
                    ),
            )
    }
}
