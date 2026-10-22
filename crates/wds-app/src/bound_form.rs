//! Create and Alter of SQL Server's defaults and rules, the kind bound to
//! types and columns: a default's value or a rule's condition, and what it
//! is bound to, which Alter binds again. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::BoundDef;
use wds_catalog::{Dialect, Folder, Node};

use crate::grid::{Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::table_form::{Choice, choice, input, picked};
use crate::tree_menu::Target;
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// A default or rule, or the folder that lists them.
pub struct BoundTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    /// Defaults or Rules.
    pub folder: Folder,
    pub schema: String,
    pub name: Option<String>,
}

impl BoundTarget {
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect().filter(|d| d.forms().has_bound())?;
        let (db, schema, folder, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder: folder @ (Folder::Defaults | Folder::Rules),
                name,
                ..
            } => (db, schema, folder, Some(name)),
            Node::Folder {
                db,
                schema,
                folder: folder @ (Folder::Defaults | Folder::Rules),
            } => (db, schema, folder, None),
            _ => return None,
        };
        Some(Self {
            server: target.server,
            dialect,
            db,
            folder,
            schema,
            name,
        })
    }

    /// "Default" or "Rule".
    fn noun(&self) -> &'static str {
        self.folder.singular()
    }
}

fn reload(
    target: &BoundTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let (db, folder) = (target.db.clone(), target.folder);
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            |node| matches!(node, Node::Folder { db: d, folder: f, .. } if *d == db && *f == folder),
            window,
            cx,
        )
    });
}

/// Reads the schemas, then opens the form.
pub fn create(
    target: BoundTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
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
                        let title = format!("Create {}", target.noun());
                        return Message::error(title, err).show(window, cx);
                    }
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form = cx.new(|cx| BoundForm::new(target, None, schemas, servers, window, cx));
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn alter(
    target: BoundTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, false, window, cx);
}

/// As Alter shows it, read only.
pub fn properties(
    target: BoundTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, true, window, cx);
}

fn open(
    target: BoundTarget,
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
    let queries = forms.bound_reads(target.folder, &target.schema, &name);
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let noun = target.noun();
                let title = if read_only {
                    format!("{noun} Properties")
                } else {
                    format!("Alter {noun}")
                };
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let Some(def) = forms.bound_def(target.folder, &target.schema, &name, &rows) else {
                    let text = format!(
                        "The {} {}.{name} no longer exists.",
                        noun.to_lowercase(),
                        target.schema
                    );
                    return Message::error(title, text).show(window, cx);
                };
                let schemas = vec![target.schema.clone().into()];
                let form = cx.new(|cx| {
                    let form = BoundForm::new(target, Some(def), schemas, servers, window, cx);
                    if read_only { form.shown_only() } else { form }
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(
    target: BoundTarget,
    servers: WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let noun = target.noun();
    let question = format!(
        "Are you sure you want to DROP the {} {}.{name}?",
        noun.to_lowercase(),
        target.schema
    );
    let title = format!("Drop {noun}");
    Message::question(title, question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(target.dialect);
        let sql = target
            .dialect
            .forms()
            .drop_bound(target.folder, &target.schema, &name, quote);
        let (server, db) = (target.server.clone(), target.db.clone());
        let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql)) else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => reload(&target, &servers, window, cx),
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    BoundTo,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::BoundTo => "Bound To",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General | Page::PreviewSql => AppIcon::FileCode,
            Page::BoundTo => AppIcon::ListTree,
        }
    }
}

pub struct BoundForm {
    servers: WeakEntity<ServersPanel>,
    target: BoundTarget,
    /// The loaded default or rule, for Alter.
    original: Option<BoundDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    source: Entity<EditorState>,
    bound_grid: Entity<GridState>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl BoundForm {
    fn new(
        target: BoundTarget,
        original: Option<BoundDef>,
        schemas: Vec<SharedString>,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_else(|| BoundDef {
            source: if target.folder == Folder::Rules {
                "@value > 0".into()
            } else {
                "0".into()
            },
            ..BoundDef::default()
        });
        let name = match &original {
            Some(def) => input(&def.name, window, cx),
            None => {
                let hint = format!("Name of the new {}", target.noun().to_lowercase());
                cx.new(|cx| InputState::new(window, cx).placeholder(hint))
            }
        };
        Self {
            database_field: input(&target.db, window, cx),
            schema: target
                .dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            source: sql_editor(&def.source, target.dialect, window, cx),
            bound_grid: cx.new(GridState::new),
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            target,
            original,
            read_only: false,
            page: Page::General,
            running: false,
        }
    }

    fn shown_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General];
        if self.original.is_some() {
            pages.push(Page::BoundTo);
        }
        if !self.read_only {
            pages.push(Page::PreviewSql);
        }
        pages
    }

    fn picked_schema(&self, cx: &App) -> String {
        match &self.schema {
            Some(schema) if self.original.is_none() => picked(schema, cx),
            _ => self.target.schema.clone(),
        }
    }

    fn current(&self, cx: &App) -> Result<BoundDef, String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err(format!("Required: {} name", self.target.noun()));
        }
        let source = self.source.read(cx).value().trim().to_owned();
        if source.is_empty() {
            return Err(format!("Required: {}", self.source_label()));
        }
        let original = self.original.clone().unwrap_or_default();
        Ok(BoundDef {
            schema: self.picked_schema(cx),
            name,
            source,
            ..original
        })
    }

    /// What it says: a default's value, a rule's condition.
    fn source_label(&self) -> &'static str {
        if self.target.folder == Folder::Rules {
            "Condition"
        } else {
            "Value"
        }
    }

    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        let folder = self.target.folder;
        Ok(match &self.original {
            Some(original) => forms.alter_bound(folder, original, &current, quote),
            None => forms.create_bound(folder, &current, quote),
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

    /// In one transaction: a failed step leaves it bound as it was.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let title = self.title(cx);
        let statements = match self.statements(cx) {
            Ok(statements) => statements,
            Err(missing) => return Message::warning(title, missing).show(window, cx),
        };
        if statements.is_empty() {
            return Message::warning(title, "No changes have been made.").show(window, cx);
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
                        reload(&this.target, &this.servers, window, cx);
                        cx.emit(DocumentEvent::Done);
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn render_general(&self) -> AnyElement {
        let altering = self.original.is_some();
        let ro = self.read_only;
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .when_some(self.schema.as_ref(), |form, schema| {
                form.child(field("Schema:", Select::new(schema).disabled(altering)))
            })
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .child(div().pt_2().text_sm().child(self.source_label()))
            .child(Editor::new(&self.source).readonly(ro).flex_1())
            .into_any_element()
    }

    fn render_bound(&self) -> AnyElement {
        let original = self.original.clone().unwrap_or_default();
        let types = original
            .types
            .iter()
            .map(|(schema, name)| vec![Cell::text("Type"), Cell::text(format!("{schema}.{name}"))]);
        let columns = original.columns.iter().map(|(schema, table, column)| {
            vec![
                Cell::text("Column"),
                Cell::text(format!("{schema}.{table}.{column}")),
            ]
        });
        EditGrid::new("bound-to", &self.bound_grid)
            .column("Kind", 120.)
            .column("Name", 420.)
            .rows(types.chain(columns))
            .editable(false)
            .size_full()
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for BoundForm {}

impl Focusable for BoundForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for BoundForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        let noun = self.target.noun();
        match &self.original {
            Some(def) if self.read_only => format!("Properties: {noun}: {}", def.name).into(),
            Some(def) => format!("Alter: {noun}: {}", def.name).into(),
            None => format!("Create: {noun}").into(),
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
            None => !self.name.read(cx).value().trim().is_empty(),
        }
    }
}

impl Render for BoundForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(),
            Page::BoundTo => self.render_bound(),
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
                        TabBar::new("bound-pages")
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
