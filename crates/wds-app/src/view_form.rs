//! Create View.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::*;
use wds_catalog::postgres::ddl::{self, quote_ident};
use wds_catalog::{Folder, Node};

use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, input};
use crate::work_area::{Document, DocumentEvent, button_bar};

/// What a new view's source starts with.
const SOURCE: &str = "AS\nSELECT * FROM ";

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Comments,
    PreviewSql,
}

impl Page {
    const ALL: [Page; 3] = [Page::General, Page::Comments, Page::PreviewSql];

    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Comments => "Comments",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::Eye,
            Page::Comments => AppIcon::ScrollText,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub struct CreateViewForm {
    servers: WeakEntity<ServersPanel>,
    server: String,
    database: String,
    database_field: Entity<InputState>,
    schema: Choice,
    name: Entity<InputState>,
    source: Entity<EditorState>,
    comment: Entity<EditorState>,
    preview: Entity<EditorState>,
    page: Page,
    creating: bool,
}

impl CreateViewForm {
    /// A view in `schema`, one of `schemas`.
    pub fn new(
        servers: WeakEntity<ServersPanel>,
        server: String,
        database: String,
        schema: &str,
        schemas: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sql_editor = |text: &str, window: &mut Window, cx: &mut Context<Self>| {
            let text = text.to_owned();
            cx.new(|cx| {
                let mut editor = EditorState::new(window, cx)
                    .language("sql")
                    .default_value(text);
                sql_highlighter::install(&mut editor, cx);
                editor
            })
        };
        Self {
            database_field: input(&database, window, cx),
            schema: choice(&schemas, schema, window, cx),
            name: cx.new(|cx| InputState::new(window, cx).placeholder("<NEW_VIEW_NAME>")),
            source: sql_editor(SOURCE, window, cx),
            comment: cx.new(|cx| EditorState::new(window, cx)),
            preview: sql_editor("", window, cx),
            servers,
            server,
            database,
            page: Page::General,
            creating: false,
        }
    }

    fn picked_schema(&self, cx: &App) -> String {
        self.schema
            .read(cx)
            .selected_value()
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    /// CREATE VIEW and its comment; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Required: View name");
        }
        let source = self.source.read(cx).value().trim().to_owned();
        if source.is_empty() {
            return Err("Required: Source");
        }
        let quote = cx.global::<Options>().pg_quote();
        let view = format!(
            "{}.{}",
            ddl::name(&self.picked_schema(cx), quote),
            ddl::name(&name, quote)
        );
        let mut statements = vec![format!("CREATE VIEW {view}\n{source}")];
        let comment = self.comment.read(cx).value().trim().to_owned();
        if !comment.is_empty() {
            statements.push(format!(
                "COMMENT ON VIEW {view} IS '{}'",
                comment.replace('\'', "''")
            ));
        }
        Ok(statements)
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::PreviewSql {
            let sql = match self.statements(cx) {
                Ok(statements) => {
                    wds_catalog::script(&statements, &cx.global::<Options>().pg_separator())
                }
                Err(missing) => format!("/* {missing} */"),
            };
            self.preview
                .update(cx, |preview, cx| preview.set_value(sql, window, cx));
        }
        cx.notify();
    }

    /// In one transaction, with the view's schema first on the search path
    /// so the source can name its tables without the schema.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let mut statements = match self.statements(cx) {
            Ok(statements) => statements,
            Err(missing) => return Message::warning("Create: View", missing).show(window, cx),
        };
        let schema = self.picked_schema(cx);
        statements.insert(
            0,
            format!("SET LOCAL search_path TO {}, public", quote_ident(&schema)),
        );
        let (server, database) = (self.server.clone(), self.database.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.execute_all(&server, &database, statements)
        }) else {
            return;
        };
        let folder = Node::Folder {
            db: self.database.clone(),
            schema,
            folder: Folder::Views,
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
                            servers.reload(&server, &folder, window, cx)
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
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .child(field("Schema:", Select::new(&self.schema)))
            .child(field("Name:", Input::new(&self.name)))
            .child(div().pt_2().text_sm().child("Source"))
            .child(Editor::new(&self.source).flex_1())
            .into_any_element()
    }

    fn render_editor(&self, title: &'static str, editor: &Entity<EditorState>) -> AnyElement {
        v_flex()
            .size_full()
            .gap_1()
            .child(div().text_sm().child(title))
            .child(
                Editor::new(editor)
                    .readonly(self.page == Page::PreviewSql)
                    .flex_1(),
            )
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for CreateViewForm {}

impl Focusable for CreateViewForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for CreateViewForm {
    fn title(&self, _: &App) -> SharedString {
        "Create: View".into()
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.name.read(cx).value().trim().is_empty()
            || self.source.read(cx).value().trim() != SOURCE.trim()
            || !self.comment.read(cx).value().trim().is_empty()
    }
}

impl Render for CreateViewForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = Page::ALL
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(),
            Page::Comments => self.render_editor("View Comments", &self.comment),
            Page::PreviewSql => self.render_editor("SQL Preview", &self.preview),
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
                        TabBar::new("view-pages")
                            .underline()
                            .selected_index(selected)
                            .children(Page::ALL.iter().map(|page| {
                                Tab::new()
                                    .prefix(Icon::new(page.icon()).small())
                                    .label(page.label())
                            }))
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                this.show_page(Page::ALL[*ix], window, cx)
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
