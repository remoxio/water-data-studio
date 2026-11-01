//! Create Schema and Schema Properties.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::*;
use wds_catalog::{Dialect, Quote};

use crate::connections::Connections;
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::sql_highlighter;
use crate::work_area::{Document, DocumentEvent, button_bar};

const GENERAL: usize = 0;
const PREVIEW_SQL: usize = 1;

const NAME_REQUIRED: &str = "/* Required: Schema name */";

pub struct CreateForm {
    servers: WeakEntity<Connections>,
    dialect: Dialect,
    server: ServerId,
    database: String,
    database_field: Entity<InputState>,
    name: Entity<InputState>,
    preview: Entity<EditorState>,
    page: usize,
    creating: bool,
    _name_changes: Subscription,
}

impl CreateForm {
    pub fn new(
        servers: WeakEntity<Connections>,
        dialect: Dialect,
        server: ServerId,
        database: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let database_field = read_only(&database, window, cx);
        let name = cx.new(|cx| InputState::new(window, cx));
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("sql")
                .default_value(NAME_REQUIRED);
            sql_highlighter::install(&mut editor, Some(dialect), cx);
            editor
        });
        let name_changes = cx.subscribe_in(&name, window, |this, _, event, window, cx| {
            if let InputEvent::Change = event {
                this.update_preview(window, cx);
            }
        });
        Self {
            servers,
            dialect,
            server,
            database,
            database_field,
            name,
            preview,
            page: GENERAL,
            creating: false,
            _name_changes: name_changes,
        }
    }

    fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    fn statement(&self, cx: &App) -> Option<String> {
        let name = self.name(cx);
        (!name.trim().is_empty()).then(|| self.dialect.forms().create_schema(&name, Quote::Always))
    }

    fn update_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sql = self
            .statement(cx)
            .unwrap_or_else(|| NAME_REQUIRED.to_owned());
        self.preview
            .update(cx, |preview, cx| preview.set_value(sql, window, cx));
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating {
            return;
        }
        let Some(sql) = self.statement(cx) else {
            return Message::warning("Create: Schema", "Enter the name of the schema.")
                .show(window, cx);
        };
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.execute(&self.server, &self.database, sql)
        }) else {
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
                        let schemas = this.dialect.schemas_node(&this.database);
                        let server = this.server.clone();
                        let _ = this
                            .servers
                            .update(cx, |servers, cx| servers.reload(&server, &schemas, cx));
                        cx.emit(DocumentEvent::Done);
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn render_general(&self) -> impl IntoElement {
        v_flex()
            .id("general")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .child(field("Name:", Input::new(&self.name)))
    }

    fn render_preview(&self) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_1()
            .child(div().text_sm().child("SQL Preview"))
            .child(Editor::new(&self.preview).readonly(true).flex_1())
    }
}

impl EventEmitter<DocumentEvent> for CreateForm {}

impl Focusable for CreateForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for CreateForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn title(&self, _: &App) -> SharedString {
        "Create: Schema".into()
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.name(cx).is_empty()
    }
}

impl Render for CreateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            PREVIEW_SQL => self.render_preview().into_any_element(),
            _ => self.render_general().into_any_element(),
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
                        TabBar::new("create-schema-pages")
                            .underline()
                            .selected_index(self.page)
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::Layers).small())
                                    .label("General"),
                            )
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::FileCode).small())
                                    .label("Preview SQL"),
                            )
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.page = *ix;
                                cx.notify();
                            })),
                    )
                    .child(page),
            )
            .child(
                button_bar(cx)
                    .child(
                        Button::new("create")
                            .primary()
                            .icon(AppIcon::Check)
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

pub struct PropertiesForm {
    focus: FocusHandle,
    server: ServerId,
    schema: String,
    database: Entity<InputState>,
    name: Entity<InputState>,
}

impl PropertiesForm {
    pub fn new(
        server: ServerId,
        database: &str,
        schema: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            server,
            schema: schema.to_owned(),
            database: read_only(database, window, cx),
            name: read_only(schema, window, cx),
        }
    }
}

impl EventEmitter<DocumentEvent> for PropertiesForm {}

impl Focusable for PropertiesForm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for PropertiesForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn title(&self, _: &App) -> SharedString {
        format!("Properties: Schema: {}", self.schema).into()
    }
}

impl Render for PropertiesForm {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .p_2()
            .gap_3()
            .child(
                TabBar::new("schema-properties-pages")
                    .underline()
                    .selected_index(GENERAL)
                    .child(
                        Tab::new()
                            .prefix(Icon::new(AppIcon::Layers).small())
                            .label("General"),
                    ),
            )
            .child(field(
                "Database:",
                Input::new(&self.database).disabled(true),
            ))
            .child(field("Name:", Input::new(&self.name).disabled(true)))
    }
}

fn read_only(value: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let value = value.to_owned();
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}

pub fn drop_schema(
    (server, db, schema): (ServerId, String, String),
    servers: &Entity<Connections>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(dialect) =
        crate::servers::dialect(servers.read(cx).server_type(&server).unwrap_or_default())
    else {
        return;
    };
    let servers = servers.downgrade();
    let question = format!("Are you sure you want to DROP the schema {schema}?");
    Message::question("Drop Schema", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect.forms().drop_schema(&schema, quote);
        let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql)) else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => {
                        let schemas = dialect.schemas_node(&db);
                        let _ =
                            servers.update(cx, |servers, cx| servers.reload(&server, &schemas, cx));
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}
