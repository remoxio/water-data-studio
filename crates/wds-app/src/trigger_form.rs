//! Create and Alter of a table's triggers and rules: the name, and the
//! definition that follows it in CREATE. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{SyntaxCheck, TriggerDef};
use wds_catalog::{Dialect, Folder, Kind, Node, TablePart};

use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, input, picked};
use crate::tree_menu::Target;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// A trigger or rule (`kind`), or the table or folder that lists them.
pub struct TriggerTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    pub kind: Kind,
    pub schema: String,
    /// Empty under a schema's folder: the definition names the table.
    pub table: String,
    pub name: Option<String>,
}

impl TriggerTarget {
    pub fn of(target: Target, kind: Kind) -> Option<Self> {
        let dialect = target.dialect()?;
        let (part, listed_in) = match kind {
            Kind::Rule => (TablePart::Rules, Folder::Rules),
            _ => (TablePart::Triggers, Folder::Triggers),
        };
        let (db, schema, table, name) = match target.node {
            Node::Item {
                db,
                schema,
                table,
                kind: item,
                name,
                ..
            } if item == kind => (db, schema, table, Some(name)),
            Node::Object {
                db,
                schema,
                folder,
                name,
                table,
            } if folder == listed_in && !table.is_empty() => (db, schema, table, Some(name)),
            Node::TablePart {
                db,
                schema,
                table,
                part: listed,
            } if listed == part => (db, schema, table, None),
            Node::Folder { db, schema, folder } if folder == listed_in => {
                (db, schema, String::new(), None)
            }
            _ => return None,
        };
        Some(Self {
            server: target.server,
            dialect,
            db,
            kind,
            schema,
            table,
            name,
        })
    }

    fn noun(&self) -> &'static str {
        noun(self.kind)
    }
}

fn noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Rule => "rule",
        _ => "trigger",
    }
}

/// Whether `node` lists triggers or rules (`kind`) of `db`.
fn lists(node: &Node, db: &str, kind: Kind) -> bool {
    let (part, listed_in) = match kind {
        Kind::Rule => (TablePart::Rules, Folder::Rules),
        _ => (TablePart::Triggers, Folder::Triggers),
    };
    match node {
        Node::TablePart { db: d, part: p, .. } => d == db && *p == part,
        Node::Folder { db: d, folder, .. } => d == db && *folder == listed_in,
        _ => false,
    }
}

fn reload(
    servers: &WeakEntity<ServersPanel>,
    server: &str,
    db: &str,
    kind: Kind,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(server, |node| lists(node, db, kind), window, cx)
    });
}

/// Under a schema's folder, the schema can be picked: its list is read
/// first.
pub fn create(
    target: TriggerTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    if !target.dialect.has_schemas() || !target.table.is_empty() {
        let schemas = vec![target.schema.clone().into()];
        let servers = servers.downgrade();
        let form = cx.new(|cx| TriggerForm::new(target, None, schemas, servers, window, cx));
        work_area.update(cx, |area, cx| area.open(form, window, cx));
        return;
    }
    let queries = target.dialect.forms().table_lists(&target.schema)[..1].to_vec();
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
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
                        let title = format!("Create {}", capitalized(target.noun()));
                        return Message::error(title, err).show(window, cx);
                    }
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form =
                    cx.new(|cx| TriggerForm::new(target, None, schemas, servers, window, cx));
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn alter(
    target: TriggerTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, false, window, cx);
}

/// The trigger or rule as Alter shows it, read only.
pub fn properties(
    target: TriggerTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, true, window, cx);
}

/// Reads the definition, then opens the form.
fn open(
    target: TriggerTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    read_only: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let forms = target.dialect.forms();
    let queries = forms.trigger_reads(target.kind, &target.schema, &target.table, &name);
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    let title = if read_only {
        format!("{} Properties", capitalized(target.noun()))
    } else {
        format!("Alter {}", capitalized(target.noun()))
    };
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let quote = cx.global::<Options>().quote(target.dialect);
                let (kind, schema, table) = (target.kind, &target.schema, &target.table);
                let def = forms.trigger_def(kind, schema, table, &name, &rows, quote);
                let Some(def) = def else {
                    let text = format!("The {} {name} could not be read.", target.noun());
                    return Message::error(title, text).show(window, cx);
                };
                let schemas = vec![target.schema.clone().into()];
                let form = cx.new(|cx| {
                    let mut form =
                        TriggerForm::new(target, Some(def), schemas, servers, window, cx);
                    form.read_only = read_only;
                    form
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(
    target: TriggerTarget,
    servers: WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let title = format!("Drop {}", capitalized(target.noun()));
    let question = format!(
        "Are you sure you want to DROP the {} {name}?",
        target.noun()
    );
    Message::question(title, question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let TriggerTarget {
            server,
            dialect,
            db,
            kind,
            schema,
            table,
            ..
        } = target;
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect
            .forms()
            .drop_trigger(kind, &schema, &table, &name, quote);
        let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql)) else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => reload(&servers, &server, &db, kind, window, cx),
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}

fn capitalized(noun: &str) -> String {
    let mut chars = noun.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    PreviewSql,
}

pub struct TriggerForm {
    servers: WeakEntity<ServersPanel>,
    target: TriggerTarget,
    /// The loaded trigger or rule, for Alter.
    original: Option<TriggerDef>,
    /// What a new one's definition starts as.
    new_body: String,
    database_field: Entity<InputState>,
    /// Picked only for a new one under a schema's folder; else the table's.
    schema: Option<Choice>,
    name: Entity<InputState>,
    body: Entity<EditorState>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
    checking: bool,
}

impl TriggerForm {
    fn new(
        target: TriggerTarget,
        original: Option<TriggerDef>,
        schemas: Vec<SharedString>,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let quote = cx.global::<Options>().quote(target.dialect);
        let new_body = target.dialect.forms().new_trigger_body(
            target.kind,
            &target.schema,
            &target.table,
            quote,
        );
        let (name, body) = match &original {
            Some(def) => (input(&def.name, window, cx), def.body.clone()),
            None => {
                let placeholder = format!("Name of the new {}", target.noun());
                let name = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                (name, new_body.clone())
            }
        };
        Self {
            database_field: input(&target.db, window, cx),
            schema: target
                .dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            body: sql_editor(&body, target.dialect, window, cx),
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            target,
            original,
            new_body,
            read_only: false,
            page: Page::General,
            running: false,
            checking: false,
        }
    }

    fn schema_locked(&self) -> bool {
        self.original.is_some() || !self.target.table.is_empty()
    }

    fn picked_schema(&self, cx: &App) -> String {
        match &self.schema {
            Some(schema) if !self.schema_locked() => picked(schema, cx),
            _ => self.target.schema.clone(),
        }
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err(format!(
                "Required: {} name",
                capitalized(self.target.noun())
            ));
        }
        let body = self.body.read(cx).value().trim().to_owned();
        if body.is_empty() {
            return Err("Required: Definition".into());
        }
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        let kind = self.target.kind;
        let current = TriggerDef {
            schema: self.picked_schema(cx),
            table: self.target.table.clone(),
            name,
            body,
        };
        Ok(match &self.original {
            Some(original) => forms.alter_trigger(kind, original, &current, quote),
            None => vec![forms.create_trigger(kind, &current, quote)],
        })
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::PreviewSql {
            let sql = match self.statements(cx) {
                Err(missing) => format!("/* {missing} */"),
                Ok(statements) if statements.is_empty() => "/* No changes have been made */".into(),
                Ok(statements) => wds_catalog::script(
                    &statements,
                    &cx.global::<Options>().separator(self.target.dialect),
                ),
            };
            self.preview
                .update(cx, |preview, cx| preview.set_value(sql, window, cx));
        }
        cx.notify();
    }

    /// In one transaction, after the dialect's prelude.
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
        if let Some(prelude) = self.target.dialect.forms().prelude(&self.picked_schema(cx)) {
            statements.insert(0, prelude);
        }
        let (server, db) = (self.target.server.clone(), self.target.db.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.execute_all(&server, &db, statements)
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
                        let target = &this.target;
                        reload(
                            &this.servers,
                            &target.server,
                            &target.db,
                            target.kind,
                            window,
                            cx,
                        );
                        cx.emit(DocumentEvent::Done);
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    /// Runs the statements without making them, as the server can.
    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const TITLE: &str = "Check Syntax";
        let Some(how) = self.target.dialect.forms().syntax_check() else {
            return;
        };
        if self.checking {
            return;
        }
        let mut statements = match self.statements(cx) {
            Ok(statements) => statements,
            Err(missing) => return Message::warning(TITLE, missing).show(window, cx),
        };
        if statements.is_empty() {
            return Message::warning(TITLE, "No changes have been made.").show(window, cx);
        }
        if let Some(prelude) = self.target.dialect.forms().prelude(&self.picked_schema(cx)) {
            statements.insert(0, prelude);
        }
        let around = match how {
            SyntaxCheck::Around(before, after) => Some((before, after)),
            SyntaxCheck::RolledBack => None,
        };
        let (server, db) = (self.target.server.clone(), self.target.db.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.check_all(&server, &db, statements, around)
        }) else {
            return;
        };
        self.checking = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.checking = false;
                cx.notify();
                match result {
                    Ok(()) => Message::information(TITLE, "No errors were found.").show(window, cx),
                    Err(err) => Message::error(TITLE, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let checkable = !ro && self.target.dialect.forms().syntax_check().is_some();
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .when_some(self.schema.as_ref(), |form, schema| {
                form.child(field(
                    "Schema:",
                    Select::new(schema).disabled(self.schema_locked()),
                ))
            })
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .child(div().pt_2().text_sm().child("Definition"))
            .child(Editor::new(&self.body).readonly(ro).flex_1())
            .when(checkable, |form| {
                form.child(
                    h_flex().child(
                        Button::new("check-syntax")
                            .outline()
                            .label("Check Syntax")
                            .loading(self.checking)
                            .on_click(cx.listener(|this, _, window, cx| this.check(window, cx))),
                    ),
                )
            })
            .into_any_element()
    }
}

fn sql_editor(
    text: &str,
    dialect: Dialect,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let text = text.to_owned();
    cx.new(|cx| {
        let mut editor = EditorState::new(window, cx)
            .language("sql")
            .default_value(text);
        sql_highlighter::install(&mut editor, Some(dialect), cx);
        editor
    })
}

impl EventEmitter<DocumentEvent> for TriggerForm {}

impl Focusable for TriggerForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for TriggerForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        let kind = capitalized(self.target.noun());
        match &self.original {
            Some(def) if self.read_only => format!("Properties: {kind}: {}", def.name).into(),
            Some(def) => format!("Alter: {kind}: {}", def.name).into(),
            None => format!("Create: {kind}").into(),
        }
    }

    fn has_changes(&self, cx: &App) -> bool {
        if self.read_only {
            return false;
        }
        match &self.original {
            Some(_) => self
                .statements(cx)
                .map_or(true, |statements| !statements.is_empty()),
            None => {
                !self.name.read(cx).value().trim().is_empty()
                    || self.body.read(cx).value().trim() != self.new_body.trim()
            }
        }
    }
}

impl Render for TriggerForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = [Page::General, Page::PreviewSql];
        let icon = match self.target.kind {
            Kind::Rule => AppIcon::ScrollText,
            _ => AppIcon::Zap,
        };
        let page = match self.page {
            Page::General => self.render_general(cx),
            Page::PreviewSql => v_flex()
                .size_full()
                .gap_1()
                .child(div().text_sm().child("SQL Preview"))
                .child(Editor::new(&self.preview).readonly(true).flex_1())
                .into_any_element(),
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
                        TabBar::new("trigger-pages")
                            .underline()
                            .selected_index(usize::from(self.page == Page::PreviewSql))
                            .child(Tab::new().prefix(Icon::new(icon).small()).label("General"))
                            .when(!self.read_only, |bar| {
                                bar.child(
                                    Tab::new()
                                        .prefix(Icon::new(AppIcon::FileCode).small())
                                        .label("Preview SQL"),
                                )
                            })
                            .on_click(cx.listener(move |this, ix: &usize, window, cx| {
                                this.show_page(pages[*ix], window, cx)
                            })),
                    )
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(
                button_bar(cx)
                    .when(!self.read_only, |bar| {
                        bar.child(
                            Button::new("run")
                                .primary()
                                .icon(AppIcon::Check)
                                .label(action)
                                .loading(self.running)
                                .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                        )
                    })
                    .child(
                        Button::new("close")
                            .outline()
                            .label("Close")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::Close))),
                    ),
            )
    }
}
