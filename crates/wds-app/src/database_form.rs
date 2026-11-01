//! Create Database.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::NewDatabase;
use wds_catalog::{Dialect, Node, Row};

use crate::connections::Connections;
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice};
use crate::tree_menu::Target as TreeTarget;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

const DEFAULT: &str = "<DEFAULT>";
const GENERAL: usize = 0;
const PREVIEW_SQL: usize = 1;

pub struct DatabaseForm {
    servers: WeakEntity<Connections>,
    dialect: Dialect,
    server: ServerId,
    /// The database the statement runs in.
    connect_to: String,
    name: Entity<InputState>,
    tablespace: Choice,
    template: Choice,
    charset: Choice,
    collation: Choice,
    /// (collation, character set) of every collation.
    collations: Vec<(SharedString, SharedString)>,
    /// What a database gets when no character set is chosen.
    server_charset: SharedString,
    preview: Entity<EditorState>,
    page: usize,
    creating: bool,
    _charset_changes: Subscription,
}

impl DatabaseForm {
    /// `lists` are the dialect's [`database_lists`] rows.
    ///
    /// [`database_lists`]: wds_catalog::forms::Forms::database_lists
    pub fn new(
        servers: WeakEntity<Connections>,
        dialect: Dialect,
        server: ServerId,
        connect_to: String,
        lists: Vec<Vec<Row>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let features = dialect.forms().database_features();
        let mut lists = lists.into_iter();
        let mut next = |wanted: bool| {
            if wanted {
                lists.next().unwrap_or_default()
            } else {
                Vec::new()
            }
        };
        let tablespaces = next(features.tablespace.is_some());
        let databases = next(features.template);
        let charsets = next(features.charset);
        let collations = next(features.charset)
            .into_iter()
            .map(|row| (text(&row, 0), text(&row, 1)))
            .collect();
        let server_charset = next(features.charset)
            .first()
            .map(|row| text(row, 0))
            .unwrap_or_default();
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(dialect), cx);
            editor
        });
        let charset = choice(&with_default(names(&charsets)), DEFAULT, window, cx);
        let charset_changes = cx.subscribe_in(
            &charset,
            window,
            |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                this.fill_collations(window, cx);
                cx.notify();
            },
        );
        let mut this = Self {
            servers,
            dialect,
            server,
            connect_to,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("<NEW_DATABASE_NAME>")),
            tablespace: choice(&with_default(names(&tablespaces)), DEFAULT, window, cx),
            template: choice(&names(&databases), "template0", window, cx),
            charset,
            collation: choice(&[], DEFAULT, window, cx),
            collations,
            server_charset,
            preview,
            page: GENERAL,
            creating: false,
            _charset_changes: charset_changes,
        };
        this.fill_collations(window, cx);
        this
    }

    /// The chosen character set's collations, or the server's.
    fn fill_collations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let charset = match Self::chosen(&self.charset, cx) {
            chosen if chosen.is_empty() => self.server_charset.to_string(),
            chosen => chosen,
        };
        let collations = self
            .collations
            .iter()
            .filter(|(_, of)| of.as_ref() == charset)
            .map(|(name, _)| name.clone());
        let items = with_default(collations.collect());
        self.collation = choice(&items, DEFAULT, window, cx);
    }

    /// What is picked; empty for the default.
    fn chosen(state: &Choice, cx: &App) -> String {
        match Self::picked(state, cx) {
            picked if picked == DEFAULT => String::new(),
            picked => picked,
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
        let collation = Self::chosen(&self.collation, cx);
        let mut charset = Self::chosen(&self.charset, cx);
        // MariaDB names some collations without their character set.
        if charset.is_empty() && !collation.is_empty() {
            charset = self.server_charset.to_string();
        }
        let database = NewDatabase {
            name,
            template: Self::picked(&self.template, cx),
            tablespace: Self::chosen(&self.tablespace, cx),
            charset,
            collation,
        };
        let quote = cx.global::<Options>().quote(self.dialect);
        Ok(self.dialect.forms().create_database(&database, quote))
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
                            servers.reload(&server, &Node::Databases, cx)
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
            .when(features.charset, |form| {
                form.child(field("Character set:", Select::new(&self.charset)))
                    .child(field("Collation:", Select::new(&self.collation)))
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

fn text(row: &Row, ix: usize) -> SharedString {
    row.get(ix).cloned().flatten().unwrap_or_default().into()
}

fn names(rows: &[Row]) -> Vec<SharedString> {
    rows.iter().map(|row| text(row, 0)).collect()
}

fn with_default(items: Vec<SharedString>) -> Vec<SharedString> {
    std::iter::once(DEFAULT.into()).chain(items).collect()
}

impl EventEmitter<DocumentEvent> for DatabaseForm {}

impl Focusable for DatabaseForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for DatabaseForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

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

/// Reads the dropdowns' choices, then opens the form.
pub fn create(
    target: TreeTarget,
    servers: &Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(reg) = servers.read(cx).registration(&target.server).cloned() else {
        return;
    };
    let Some(dialect) = target.dialect() else {
        return;
    };
    let queries = dialect.forms().database_lists();
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&reg.id, &reg.database, queries)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => {
                        return Message::error("Create: Database", err).show(window, cx);
                    }
                };
                let form = cx.new(|cx| {
                    DatabaseForm::new(servers, dialect, reg.id, reg.database, rows, window, cx)
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(target: TreeTarget, servers: &Entity<Connections>, window: &mut Window, cx: &mut App) {
    let Some(dialect) = target.dialect() else {
        return;
    };
    let (server, Node::Database { db }) = (target.server, target.node) else {
        return;
    };
    let Some(reg) = servers.read(cx).registration(&server).cloned() else {
        return;
    };
    let connect_to = dialect.forms().other_database(&reg.database, &db);
    let servers = servers.downgrade();
    let mut question = format!("Are you sure you want to DROP the database {db}?");
    if dialect == Dialect::SqlServer && target.state.as_deref() == Some("Offline") {
        question.push_str(
            "\n\nIt is offline: SQL Server keeps the files of an offline database it drops. Bring it online first to delete them too.",
        );
    }
    Message::question("Drop Database", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(dialect);
        let Ok(closed) = servers.update(cx, |servers, _| servers.close_database(&server, &db))
        else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                closed.await;
                let sql = dialect.forms().drop_database(&db, quote);
                let Ok(done) = cx.update(|_, cx| {
                    servers.update(cx, |servers, _| servers.execute(&server, &connect_to, sql))
                }) else {
                    return;
                };
                let Ok(done) = done else {
                    return;
                };
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => {
                        let _ = servers.update(cx, |servers, cx| {
                            servers.reload(&server, &Node::Databases, cx)
                        });
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}
