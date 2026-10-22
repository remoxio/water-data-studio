//! Create and Alter of stored procedures and functions: the name and what
//! follows it, extended properties, and Alter's permissions. Drop asks
//! first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{RoutineDef, SyntaxCheck};
use wds_catalog::{Dialect, Folder, Node};

use crate::grid::{Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::permissions::GrantsEditor;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::table_form::{Choice, choice, input, picked};
use crate::tree_menu::Target;
use crate::view_form::{property_row, sql_editor};
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// A procedure or function, or the folder that lists them.
#[derive(Clone)]
pub struct RoutineTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    /// Procedures or Functions.
    pub folder: Folder,
    /// Where the tree lists it: System Functions too.
    listed_in: Folder,
    pub schema: String,
    pub name: Option<String>,
}

impl RoutineTarget {
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect()?;
        let system = dialect.forms().alters_system_functions();
        let bodies = |folder| dialect.forms().has_body(folder);
        let (db, schema, listed_in, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder: folder @ (Folder::Procedures | Folder::Functions),
                name,
                ..
            } => (db, schema, folder, Some(name)),
            Node::Object {
                db,
                schema,
                folder: folder @ (Folder::Packages | Folder::Datatypes),
                name,
                ..
            } if bodies(folder) => (db, schema, folder, Some(name)),
            Node::Object {
                db,
                schema,
                folder: Folder::SystemFunctions,
                name,
                ..
            } if system => (db, schema, Folder::SystemFunctions, Some(name)),
            Node::Folder {
                db,
                schema,
                folder: folder @ (Folder::Procedures | Folder::Functions),
            } => (db, schema, folder, None),
            Node::Folder {
                db,
                schema,
                folder: folder @ (Folder::Packages | Folder::Datatypes),
            } if bodies(folder) => (db, schema, folder, None),
            _ => return None,
        };
        let folder = match listed_in {
            Folder::Procedures | Folder::Packages | Folder::Datatypes => listed_in,
            _ => Folder::Functions,
        };
        Some(Self {
            server: target.server,
            dialect,
            db,
            folder,
            listed_in,
            schema,
            name,
        })
    }

    /// "Procedure" or "Function".
    fn noun(&self) -> &'static str {
        self.folder.singular()
    }
}

/// Whether `node` lists the procedures or functions (`folder`) of `db`.
fn lists(node: &Node, db: &str, folder: Folder) -> bool {
    matches!(node, Node::Folder { db: d, folder: f, .. } if d == db && *f == folder)
}

fn reload(
    target: &RoutineTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let (db, folder) = (target.db.clone(), target.listed_in);
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(&target.server, |node| lists(node, &db, folder), window, cx)
    });
}

/// Reads the schemas, then opens the form.
pub fn create(
    target: RoutineTarget,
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
                let form = cx.new(|cx| {
                    RoutineForm::new(target, None, schemas, Vec::new(), servers, window, cx)
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn alter(
    target: RoutineTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, false, window, cx);
}

/// The procedure or function as Alter shows it, read only.
pub fn properties(
    target: RoutineTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, true, window, cx);
}

/// Reads the procedure or function, its grants and the roles, then opens
/// the form.
fn open(
    target: RoutineTarget,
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
    let mut queries = forms.routine_reads(&target.schema, &name);
    let reads = queries.len();
    queries.push(forms.table_lists(&target.schema).swap_remove(2));
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    let title = if read_only {
        format!("{} Properties", target.noun())
    } else {
        format!("Alter {}", target.noun())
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
                let def =
                    forms.routine_def(target.folder, &target.schema, &name, &rows[..reads], quote);
                let def = match def {
                    Ok(def) => def,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let text = |row: &wds_catalog::Row, ix: usize| {
                    row.get(ix).cloned().flatten().unwrap_or_default()
                };
                let roles = rows[reads]
                    .iter()
                    .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                    .collect();
                let schemas = vec![target.schema.clone().into()];
                let form = cx.new(|cx| {
                    let form =
                        RoutineForm::new(target, Some(def), schemas, roles, servers, window, cx);
                    if read_only {
                        form.shown_only(window, cx)
                    } else {
                        form
                    }
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(
    target: RoutineTarget,
    servers: WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let title = format!("Drop {}", target.noun());
    let question = format!(
        "Are you sure you want to DROP the {} {}.{name}?",
        target.noun().to_lowercase(),
        target.schema
    );
    Message::question(title, question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(target.dialect);
        let sql = target
            .dialect
            .forms()
            .drop_routine(target.folder, &target.schema, &name, quote);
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
    Body,
    ExtendedProperties,
    Comments,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Body => "Body",
            Page::ExtendedProperties => "Extended Properties",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General | Page::Body => AppIcon::FileCode,
            Page::ExtendedProperties => AppIcon::ListTree,
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub struct RoutineForm {
    servers: WeakEntity<ServersPanel>,
    target: RoutineTarget,
    /// The loaded one, for Alter.
    original: Option<RoutineDef>,
    /// What a new one's source starts as.
    new_source: String,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    source: Entity<EditorState>,
    /// A package's body.
    body: Entity<EditorState>,
    /// (name, value) of the extended properties, where the server has them.
    properties: Vec<(Entity<InputState>, Entity<InputState>)>,
    properties_grid: Entity<GridState>,
    /// Alter's comment, where the server has no extended properties.
    comment: Entity<EditorState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
    checking: bool,
}

impl RoutineForm {
    /// `roles` are names with whether they log in, for Alter's permissions.
    fn new(
        target: RoutineTarget,
        original: Option<RoutineDef>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dialect = target.dialect;
        let new_source = dialect
            .forms()
            .new_routine_source(target.folder)
            .unwrap_or_default()
            .to_owned();
        let (name, source, body) = match &original {
            Some(def) => (
                input(&def.name, window, cx),
                def.source.clone(),
                def.body.clone(),
            ),
            None => {
                let placeholder = format!("Name of the new {}", target.noun().to_lowercase());
                let name = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                let body = dialect.forms().new_body(target.folder).to_owned();
                (name, new_source.clone(), body)
            }
        };
        let properties = original
            .iter()
            .flat_map(|def| &def.extended_properties)
            .map(|(name, value)| property_row(name, value, window, cx))
            .collect();
        let comment = original
            .as_ref()
            .map(|def| def.comment.clone())
            .unwrap_or_default();
        let permissions = original.as_ref().map(|def| {
            let (privileges, grants) = (def.privileges, def.grants.clone());
            cx.new(|cx| GrantsEditor::new(roles, privileges, grants, false, window, cx))
        });
        Self {
            database_field: input(&target.db, window, cx),
            schema: dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            source: sql_editor(&source, dialect, window, cx),
            body: sql_editor(&body, dialect, window, cx),
            properties,
            properties_grid: cx.new(GridState::new),
            comment: cx.new(|cx| EditorState::new(window, cx).default_value(comment)),
            permissions,
            preview: sql_editor("", dialect, window, cx),
            servers,
            target,
            original,
            new_source,
            read_only: false,
            page: Page::General,
            running: false,
            checking: false,
        }
    }

    /// Properties show what made it: CREATE, where Alter's source is ALTER.
    fn shown_only(mut self, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.read_only = true;
        if let Some(permissions) = &self.permissions {
            permissions.update(cx, |permissions, _| permissions.set_read_only());
        }
        let source = self.source.read(cx).value().to_string();
        let opens_with_create = source.trim_start().to_uppercase().starts_with("CREATE");
        let created = ["PROCEDURE ", "FUNCTION "]
            .iter()
            .filter(|_| !opens_with_create)
            .find_map(|kind| {
                let altered = format!("ALTER {kind}");
                source.find(&altered).map(|at| {
                    format!(
                        "{}CREATE {kind}{}",
                        &source[..at],
                        &source[at + altered.len()..]
                    )
                })
            });
        if let Some(created) = created {
            self.source
                .update(cx, |editor, cx| editor.set_value(created, window, cx));
        }
        self
    }

    /// A package's or type's: a specification and a body.
    fn has_body(&self) -> bool {
        self.target.dialect.forms().has_body(self.target.folder)
    }

    fn body_label(&self) -> &'static str {
        if self.target.folder == Folder::Datatypes {
            "Type Body"
        } else {
            "Package Body"
        }
    }

    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General];
        if self.has_body() {
            pages.push(Page::Body);
        }
        if self
            .target
            .dialect
            .forms()
            .table_features()
            .extended_properties
        {
            pages.push(Page::ExtendedProperties);
        } else if self.original.is_some() && self.target.dialect.forms().routine_comments() {
            pages.push(Page::Comments);
        }
        if self.permissions.is_some() {
            pages.push(Page::Permissions);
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

    fn property_values(&self, cx: &App) -> Vec<(String, String)> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        self.properties
            .iter()
            .map(|(name, value)| (text(name), text(value)))
            .filter(|(name, _)| !name.is_empty())
            .collect()
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let noun = self.target.noun();
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err(format!("Required: {noun} name"));
        }
        let source = self.source.read(cx).value().trim_end().to_owned();
        if source.trim().is_empty() {
            return Err(format!("Required: {noun}"));
        }
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        let kind = forms.routine_kind(self.target.folder);
        let properties = self.property_values(cx);
        if let Some(original) = &self.original {
            let grants = self
                .permissions
                .as_ref()
                .map(|permissions| permissions.read(cx).grants().to_vec())
                .unwrap_or_default();
            let current = RoutineDef {
                name,
                source,
                body: self.body.read(cx).value().trim_end().to_owned(),
                comment: self.comment.read(cx).value().trim().to_owned(),
                grants,
                extended_properties: properties,
                ..original.clone()
            };
            let mut statements = forms.alter_routine(original, &current, quote);
            statements.extend(forms.extended_property_changes(
                kind,
                &original.schema,
                &current.name,
                &original.extended_properties,
                &current.extended_properties,
            ));
            return Ok(statements);
        }
        let schema = self.picked_schema(cx);
        let mut statements = if self.has_body() {
            let body = self.body.read(cx).value().to_string();
            forms.create_with_body(self.target.folder, &schema, &name, &source, &body, quote)
        } else {
            forms.create_routine(self.target.folder, &schema, &name, &source, quote)
        };
        statements.extend(forms.extended_property_changes(kind, &schema, &name, &[], &properties));
        Ok(statements)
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
                        reload(&this.target, &this.servers, window, cx);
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
        // Unchanged, what is in the editor is checked.
        if statements.is_empty() {
            statements.push(self.source.read(cx).value().trim().to_owned());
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
                    Select::new(schema).disabled(self.original.is_some()),
                ))
            })
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .child(div().pt_2().text_sm().child(if self.has_body() {
                "Specification"
            } else {
                self.target.noun()
            }))
            .child(Editor::new(&self.source).readonly(ro).flex_1())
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

    fn render_properties(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let rows = self
            .properties
            .iter()
            .map(|(name, value)| vec![Cell::input(name, ro, cx), Cell::input(value, ro, cx)]);
        let selected = self
            .properties_grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.properties.get(row));
        let question = match selected {
            Some((name, _)) => format!("Remove the property \"{}\"?", name.read(cx).value()),
            None => String::new(),
        };
        let grid = EditGrid::new("routine-properties", &self.properties_grid)
            .column("Name", 220.)
            .column("Value", 420.)
            .rows(rows)
            .editable(!ro);
        if ro {
            return grid.size_full().into_any_element();
        }
        grid.on_add(
            "Add property",
            cx.listener(|this, _, window, cx| {
                this.properties.push(property_row("", "", window, cx));
                cx.notify();
            }),
        )
        .on_remove(
            "Remove property",
            cx.listener(|this, row: &usize, _, cx| {
                if *row < this.properties.len() {
                    this.properties.remove(*row);
                }
                cx.notify();
            }),
        )
        .remove_question(question)
        .size_full()
        .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for RoutineForm {}

impl Focusable for RoutineForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for RoutineForm {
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
            None => {
                !self.name.read(cx).value().trim().is_empty()
                    || self.source.read(cx).value().trim() != self.new_source.trim()
                    || !self.property_values(cx).is_empty()
            }
        }
    }
}

impl Render for RoutineForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(cx),
            Page::Body => v_flex()
                .size_full()
                .gap_1()
                .child(div().text_sm().child(self.body_label()))
                .child(Editor::new(&self.body).readonly(self.read_only).flex_1())
                .into_any_element(),
            Page::ExtendedProperties => self.render_properties(cx),
            Page::Comments => v_flex()
                .size_full()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .child(format!("{} Comments", self.target.noun())),
                )
                .child(Editor::new(&self.comment).readonly(self.read_only).flex_1())
                .into_any_element(),
            Page::Permissions => match &self.permissions {
                Some(permissions) => permissions.clone().into_any_element(),
                None => div().into_any_element(),
            },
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
                        TabBar::new("routine-pages")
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
