//! Create and Alter of views and materialized views.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::*;
use wds_catalog::postgres::ddl::{self, quote_ident};
use wds_catalog::postgres::view::{ViewDef, alter_view};
use wds_catalog::table::Privilege;
use wds_catalog::{Folder, Node};

use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::permissions::GrantsEditor;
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
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::Eye,
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub struct ViewForm {
    servers: WeakEntity<ServersPanel>,
    server: String,
    database: String,
    materialized: bool,
    /// The loaded view, for Alter.
    original: Option<ViewDef>,
    database_field: Entity<InputState>,
    schema: Choice,
    name: Entity<InputState>,
    source: Entity<EditorState>,
    comment: Entity<EditorState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    page: Page,
    running: bool,
}

impl ViewForm {
    /// A new view in `schema`, one of `schemas`.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        servers: WeakEntity<ServersPanel>,
        server: String,
        database: String,
        schema: &str,
        schemas: Vec<SharedString>,
        materialized: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = if materialized {
            "<NEW_MATERIALIZED_VIEW_NAME>"
        } else {
            "<NEW_VIEW_NAME>"
        };
        Self {
            database_field: input(&database, window, cx),
            schema: choice(&schemas, schema, window, cx),
            name: cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)),
            source: sql_editor(SOURCE, window, cx),
            comment: cx.new(|cx| EditorState::new(window, cx)),
            permissions: None,
            preview: sql_editor("", window, cx),
            servers,
            server,
            database,
            materialized,
            original: None,
            page: Page::General,
            running: false,
        }
    }

    /// `original` to alter; `roles` are names with whether they log in.
    pub fn alter(
        servers: WeakEntity<ServersPanel>,
        server: String,
        database: String,
        original: ViewDef,
        roles: Vec<(SharedString, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grants = original.grants.clone();
        Self {
            database_field: input(&database, window, cx),
            schema: choice(&[], &original.schema, window, cx),
            name: input(&original.name, window, cx),
            source: sql_editor(&original.source, window, cx),
            comment: cx
                .new(|cx| EditorState::new(window, cx).default_value(original.comment.clone())),
            permissions: Some(
                cx.new(|cx| GrantsEditor::new(roles, &Privilege::VIEW, grants, false, window, cx)),
            ),
            preview: sql_editor("", window, cx),
            servers,
            server,
            database,
            materialized: original.materialized,
            original: Some(original),
            page: Page::General,
            running: false,
        }
    }

    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General, Page::Comments];
        if self.permissions.is_some() {
            pages.push(Page::Permissions);
        }
        pages.push(Page::PreviewSql);
        pages
    }

    fn kind(&self) -> &'static str {
        if self.materialized {
            "Materialized View"
        } else {
            "View"
        }
    }

    fn picked_schema(&self, cx: &App) -> String {
        self.schema
            .read(cx)
            .selected_value()
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Required: View name");
        }
        let source = self.source.read(cx).value().trim().to_owned();
        if source.is_empty() {
            return Err("Required: Source");
        }
        let comment = self.comment.read(cx).value().trim().to_owned();
        let quote = cx.global::<Options>().pg_quote();
        if let Some(original) = &self.original {
            let grants = self
                .permissions
                .as_ref()
                .map(|permissions| permissions.read(cx).grants().to_vec())
                .unwrap_or_default();
            let current = ViewDef {
                name,
                source,
                comment,
                grants,
                ..original.clone()
            };
            return Ok(alter_view(original, &current, quote));
        }
        let view = format!(
            "{}.{}",
            ddl::name(&self.picked_schema(cx), quote),
            ddl::name(&name, quote)
        );
        let kind = self.kind().to_uppercase();
        let mut statements = vec![format!("CREATE {kind} {view}\n{source}")];
        if !comment.is_empty() {
            statements.push(format!(
                "COMMENT ON {kind} {view} IS '{}'",
                comment.replace('\'', "''")
            ));
        }
        Ok(statements)
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::PreviewSql {
            let sql = match self.statements(cx) {
                Err(missing) => format!("/* {missing} */"),
                Ok(statements) if statements.is_empty() => "/* No changes have been made */".into(),
                Ok(statements) => {
                    wds_catalog::script(&statements, &cx.global::<Options>().pg_separator())
                }
            };
            self.preview
                .update(cx, |preview, cx| preview.set_value(sql, window, cx));
        }
        cx.notify();
    }

    /// In one transaction, with the view's schema first on the search path
    /// so the source can name its tables without the schema.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let title = self.title(cx);
        let mut statements = match self.statements(cx) {
            Ok(statements) => statements,
            Err(missing) => return Message::warning(title, missing).show(window, cx),
        };
        if statements.is_empty() {
            return Message::warning(title, "No changes have been made.").show(window, cx);
        }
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
        self.running = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = false;
                cx.notify();
                match result {
                    Ok(()) => {
                        let (server, database) = (this.server.clone(), this.database.clone());
                        let _ = this.servers.update(cx, |servers, cx| {
                            servers.reload_matching(
                                &server,
                                |node| lists_views(node, &database, &schema),
                                window,
                                cx,
                            )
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
            .child(field(
                "Schema:",
                Select::new(&self.schema).disabled(self.original.is_some()),
            ))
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

/// Whether `node` lists the views of `schema`, or what a view depends on.
pub fn lists_views(node: &Node, db: &str, schema: &str) -> bool {
    match node {
        Node::Folder {
            db: d,
            schema: s,
            folder: Folder::Views | Folder::MaterializedViews,
        } => d == db && s == schema,
        Node::ReferencedBy { db: d, .. } => d == db,
        _ => false,
    }
}

fn sql_editor(text: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let text = text.to_owned();
    cx.new(|cx| {
        let mut editor = EditorState::new(window, cx)
            .language("sql")
            .default_value(text);
        sql_highlighter::install(&mut editor, cx);
        editor
    })
}

impl EventEmitter<DocumentEvent> for ViewForm {}

impl Focusable for ViewForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for ViewForm {
    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(view) => format!("Alter: {}: {}", self.kind(), view.name).into(),
            None => format!("Create: {}", self.kind()).into(),
        }
    }

    fn has_changes(&self, cx: &App) -> bool {
        match &self.original {
            Some(_) => self
                .statements(cx)
                .map_or(true, |statements| !statements.is_empty()),
            None => {
                !self.name.read(cx).value().trim().is_empty()
                    || self.source.read(cx).value().trim() != SOURCE.trim()
                    || !self.comment.read(cx).value().trim().is_empty()
            }
        }
    }
}

impl Render for ViewForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(),
            Page::Comments => self.render_editor(
                if self.materialized {
                    "Materialized View Comments"
                } else {
                    "View Comments"
                },
                &self.comment,
            ),
            Page::Permissions => match &self.permissions {
                Some(permissions) => permissions.clone().into_any_element(),
                None => div().into_any_element(),
            },
            Page::PreviewSql => self.render_editor("SQL Preview", &self.preview),
        };
        let action = if self.original.is_some() {
            "Alter"
        } else {
            "Create"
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
                            .children(pages.iter().map(|page| {
                                Tab::new()
                                    .prefix(Icon::new(page.icon()).small())
                                    .label(page.label())
                            }))
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                let page = this.pages()[*ix];
                                this.show_page(page, window, cx)
                            })),
                    )
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(
                button_bar(cx)
                    .child(
                        Button::new("run")
                            .primary()
                            .label(action)
                            .loading(self.running)
                            .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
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
