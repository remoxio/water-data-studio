//! Create and Alter of a schema's own types: an enum with its values, a
//! composite type with its attributes, or a range of a subtype
//! (PostgreSQL); an alias of a system type, or a table type with its
//! columns and constraints (SQL Server). The comment, and Alter's
//! permissions. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{TypeDef, TypeKind, TypePart};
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
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

const ENUM: &str = "Enum";
const COMPOSITE: &str = "Composite";
const RANGE: &str = "Range";
/// A type made in C, or a multirange: its kind cannot be edited.
const OTHER: &str = "Other";
const ALIAS: &str = "Alias";
const TABLE: &str = "Table";

fn kind_label(kind: TypeKind) -> &'static str {
    match kind {
        TypeKind::Enum => ENUM,
        TypeKind::Composite => COMPOSITE,
        TypeKind::Range => RANGE,
        TypeKind::Other => OTHER,
        TypeKind::Alias => ALIAS,
        TypeKind::Table => TABLE,
    }
}

/// A type, or the folder that lists them.
pub struct DatatypeTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    pub schema: String,
    pub name: Option<String>,
}

impl DatatypeTarget {
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect().filter(|d| d.forms().has_datatypes())?;
        let (db, schema, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder: Folder::Datatypes,
                name,
                ..
            } => (db, schema, Some(name)),
            Node::Folder {
                db,
                schema,
                folder: Folder::Datatypes,
            } => (db, schema, None),
            _ => return None,
        };
        Some(Self {
            server: target.server,
            dialect,
            db,
            schema,
            name,
        })
    }
}

fn reload(
    target: &DatatypeTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let db = target.db.clone();
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            |node| {
                matches!(node, Node::Folder { db: d, folder: Folder::Datatypes, .. } if *d == db)
            },
            window,
            cx,
        )
    });
}

/// Reads the schemas, then opens the form.
pub fn create(
    target: DatatypeTarget,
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
                    Err(err) => return Message::error("Create Datatype", err).show(window, cx),
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form = cx.new(|cx| {
                    DatatypeForm::new(target, None, schemas, Vec::new(), servers, window, cx)
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

/// Reads the type, its grants and the roles, then opens the form.
pub fn alter(
    target: DatatypeTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, false, window, cx);
}

/// The datatype as Alter shows it, read only.
pub fn properties(
    target: DatatypeTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, true, window, cx);
}

fn open(
    target: DatatypeTarget,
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
    let mut queries = forms.datatype_reads(&target.schema, &name);
    let reads = queries.len();
    queries.push(forms.table_lists(&target.schema).swap_remove(2));
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let title = if read_only {
                    "Datatype Properties"
                } else {
                    "Alter Datatype"
                };
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let Some(def) = forms.datatype_def(&target.schema, &name, &rows[..reads]) else {
                    let text = format!("The type {}.{name} no longer exists.", target.schema);
                    return Message::error(title, text).show(window, cx);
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
                        DatatypeForm::new(target, Some(def), schemas, roles, servers, window, cx);
                    if read_only { form.shown_only(cx) } else { form }
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(
    target: DatatypeTarget,
    servers: WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let question = format!(
        "Are you sure you want to DROP the type {}.{name}?",
        target.schema
    );
    Message::question("Drop Datatype", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(target.dialect);
        let sql = target
            .dialect
            .forms()
            .drop_datatype(&target.schema, &name, quote);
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
    Values,
    Attributes,
    Columns,
    Constraints,
    Comments,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Values => "Values",
            Page::Attributes => "Attributes",
            Page::Columns => "Columns",
            Page::Constraints => "Constraints",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::FileCode,
            Page::Values | Page::Attributes | Page::Columns | Page::Constraints => {
                AppIcon::ListTree
            }
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

/// An enum's value, or a composite type's attribute, being edited.
struct PartRow {
    original: Option<String>,
    name: Entity<InputState>,
    data_type: Entity<InputState>,
    collation: Entity<InputState>,
}

pub struct DatatypeForm {
    servers: WeakEntity<ServersPanel>,
    target: DatatypeTarget,
    /// The loaded type, for Alter.
    original: Option<TypeDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    kind: Choice,
    subtype: Entity<InputState>,
    nullable: bool,
    parts: Vec<PartRow>,
    parts_grid: Entity<GridState>,
    constraints: Vec<Entity<InputState>>,
    constraints_grid: Entity<GridState>,
    comment: Entity<EditorState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
    _kind: Subscription,
}

fn part_row(part: &TypePart, window: &mut Window, cx: &mut App) -> PartRow {
    PartRow {
        original: part.original.clone(),
        name: input(&part.name, window, cx),
        data_type: input(&part.data_type, window, cx),
        collation: input(&part.collation, window, cx),
    }
}

impl DatatypeForm {
    /// `roles` are names with whether they log in, for Alter's permissions.
    fn new(
        target: DatatypeTarget,
        original: Option<TypeDef>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_default();
        let name = match &original {
            Some(def) => input(&def.name, window, cx),
            None => cx.new(|cx| InputState::new(window, cx).placeholder("Name of the new type")),
        };
        let made = target.dialect.forms().datatype_kinds();
        let kind = match &original {
            Some(def) => kind_label(def.kind),
            None => made.first().map_or(ENUM, |k| kind_label(*k)),
        };
        let kinds: Vec<SharedString> = made.iter().map(|k| kind_label(*k).into()).collect();
        let kind = choice(&kinds, kind, window, cx);
        let kind_changed = cx.subscribe(&kind, |this, _, _: &SelectEvent<_>, cx| {
            this.page = Page::General;
            cx.notify();
        });
        let parts = def
            .parts
            .iter()
            .map(|part| part_row(part, window, cx))
            .collect();
        let permissions = original.as_ref().map(|def| {
            let grants = def.grants.clone();
            let privileges = target.dialect.forms().privileges(Folder::Datatypes);
            cx.new(|cx| GrantsEditor::new(roles, privileges, grants, false, window, cx))
        });
        let comment = def.comment.clone();
        Self {
            database_field: input(&target.db, window, cx),
            schema: target
                .dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            kind,
            subtype: input(&def.subtype, window, cx),
            nullable: def.nullable,
            parts,
            parts_grid: cx.new(GridState::new),
            constraints: def
                .constraints
                .iter()
                .map(|c| input(c, window, cx))
                .collect(),
            constraints_grid: cx.new(GridState::new),
            comment: cx.new(|cx| EditorState::new(window, cx).default_value(comment)),
            permissions,
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            target,
            original,
            read_only: false,
            page: Page::General,
            running: false,
            _kind: kind_changed,
        }
    }

    fn kind(&self, cx: &App) -> TypeKind {
        match picked(&self.kind, cx).as_str() {
            COMPOSITE => TypeKind::Composite,
            RANGE => TypeKind::Range,
            OTHER => TypeKind::Other,
            ALIAS => TypeKind::Alias,
            TABLE => TypeKind::Table,
            _ => TypeKind::Enum,
        }
    }

    fn shown_only(mut self, cx: &mut Context<Self>) -> Self {
        self.read_only = true;
        if let Some(permissions) = &self.permissions {
            permissions.update(cx, |permissions, _| permissions.set_read_only());
        }
        self
    }

    fn pages(&self, cx: &App) -> Vec<Page> {
        let mut pages = vec![Page::General];
        match self.kind(cx) {
            TypeKind::Enum => pages.push(Page::Values),
            TypeKind::Composite => pages.push(Page::Attributes),
            TypeKind::Table => pages.extend([Page::Columns, Page::Constraints]),
            _ => {}
        }
        let forms = self.target.dialect.forms();
        if forms.has_comments() && !forms.table_features().extended_properties {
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

    /// The type as the form has it; `Err` when it is incomplete.
    fn current(&self, cx: &App) -> Result<TypeDef, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let name = text(&self.name);
        if name.is_empty() {
            return Err("Required: Type name".into());
        }
        let kind = self.kind(cx);
        let parts: Vec<TypePart> = self
            .parts
            .iter()
            .map(|row| TypePart {
                original: row.original.clone(),
                name: text(&row.name),
                data_type: text(&row.data_type),
                collation: text(&row.collation),
            })
            .filter(|part| !part.name.is_empty())
            .collect();
        match kind {
            TypeKind::Enum if parts.is_empty() && self.original.is_none() => {
                return Err("Required: at least one value".into());
            }
            TypeKind::Composite if parts.is_empty() => {
                return Err("Required: at least one attribute".into());
            }
            TypeKind::Table if parts.is_empty() => {
                return Err("Required: at least one column".into());
            }
            TypeKind::Alias if text(&self.subtype).is_empty() => {
                return Err("Required: Base Type".into());
            }
            TypeKind::Composite | TypeKind::Table => {
                if let Some(part) = parts.iter().find(|p| p.data_type.is_empty()) {
                    return Err(format!("Required: the type of {}", part.name));
                }
            }
            TypeKind::Range if text(&self.subtype).is_empty() => {
                return Err("Required: Subtype".into());
            }
            _ => {}
        }
        let grants = self
            .permissions
            .as_ref()
            .map(|permissions| permissions.read(cx).grants().to_vec())
            .unwrap_or_default();
        Ok(TypeDef {
            schema: self.picked_schema(cx),
            name,
            kind,
            parts,
            subtype: text(&self.subtype),
            nullable: self.nullable,
            constraints: self
                .constraints
                .iter()
                .map(text)
                .filter(|c| !c.is_empty())
                .collect(),
            comment: self.comment.read(cx).value().trim().to_owned(),
            grants,
        })
    }

    /// What Create or Alter runs; `Err` says what is missing or cannot be.
    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        match &self.original {
            Some(original) => forms.alter_datatype(original, &current, quote),
            None => Ok(forms.create_datatype(&current, quote)),
        }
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

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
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
            .child(field(
                "Name:",
                Input::new(&self.name).disabled(self.read_only),
            ))
            .child(field("Kind:", Select::new(&self.kind).disabled(altering)))
            .when(self.kind(cx) == TypeKind::Range, |form| {
                // A range keeps its subtype.
                form.child(field(
                    "Subtype:",
                    Input::new(&self.subtype).disabled(altering),
                ))
            })
            .when(self.kind(cx) == TypeKind::Alias, |form| {
                form.child(field("Base Type:", Input::new(&self.subtype).disabled(ro)))
                    .child(
                        div().pt_1().child(
                            Checkbox::new("datatype-nullable")
                                .label("Allow Nulls")
                                .checked(self.nullable)
                                .disabled(ro)
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    this.nullable = *checked;
                                    cx.notify();
                                })),
                        ),
                    )
            })
            .into_any_element()
    }

    fn render_parts(&self, cx: &mut Context<Self>) -> AnyElement {
        let table = self.kind(cx) == TypeKind::Table;
        let composite = table || self.kind(cx) == TypeKind::Composite;
        let ro = self.read_only;
        let rows = self.parts.iter().map(|row| {
            let mut cells = vec![Cell::input(&row.name, ro, cx)];
            if composite {
                cells.push(Cell::input(&row.data_type, ro, cx));
                cells.push(Cell::input(&row.collation, ro, cx));
            }
            cells
        });
        let noun = match (table, composite) {
            (true, _) => "column",
            (_, true) => "attribute",
            _ => "value",
        };
        let selected = self
            .parts_grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.parts.get(row));
        let question = match selected {
            Some(row) => format!("Remove the {noun} \"{}\"?", row.name.read(cx).value()),
            None => String::new(),
        };
        let grid = EditGrid::new("datatype-parts", &self.parts_grid);
        let grid = if composite {
            grid.column("Name", 200.)
                .column("Type", 220.)
                .column("Collation", 160.)
        } else {
            grid.column("Value", 280.)
        };
        let grid = grid.rows(rows).editable(!ro);
        if ro {
            return grid.size_full().into_any_element();
        }
        grid.on_add(
            match noun {
                "column" => "Add column",
                "attribute" => "Add attribute",
                _ => "Add value",
            },
            cx.listener(|this, _, window, cx| {
                let part = TypePart::default();
                // After the selected one, else last.
                let at = this
                    .parts_grid
                    .read(cx)
                    .selected_row()
                    .map_or(this.parts.len(), |row| row + 1)
                    .min(this.parts.len());
                this.parts.insert(at, part_row(&part, window, cx));
                cx.notify();
            }),
        )
        .on_remove(
            match noun {
                "column" => "Remove column",
                "attribute" => "Remove attribute",
                _ => "Remove value",
            },
            cx.listener(|this, row: &usize, window, cx| {
                let Some(part) = this.parts.get(*row) else {
                    return;
                };
                if this.kind(cx) == TypeKind::Enum && part.original.is_some() {
                    let text = "PostgreSQL cannot remove a value from an enum type.";
                    return Message::warning("Remove value", text).show(window, cx);
                }
                this.parts.remove(*row);
                cx.notify();
            }),
        )
        .remove_question(question)
        .size_full()
        .into_any_element()
    }

    /// A table type's constraints, each as CREATE TYPE writes it.
    fn render_constraints(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let rows = self
            .constraints
            .iter()
            .map(|c| vec![Cell::input(c, ro, cx)]);
        let selected = self
            .constraints_grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.constraints.get(row));
        let question = match selected {
            Some(c) => format!("Remove the constraint \"{}\"?", c.read(cx).value()),
            None => String::new(),
        };
        let grid = EditGrid::new("datatype-constraints", &self.constraints_grid)
            .column("Constraint", 520.)
            .rows(rows)
            .editable(!ro);
        if ro {
            return grid.size_full().into_any_element();
        }
        grid.on_add(
            "Add constraint",
            cx.listener(|this, _, window, cx| {
                let row =
                    cx.new(|cx| InputState::new(window, cx).placeholder("PRIMARY KEY (column)"));
                this.constraints.push(row);
                cx.notify();
            }),
        )
        .on_remove(
            "Remove constraint",
            cx.listener(|this, row: &usize, _, cx| {
                if *row < this.constraints.len() {
                    this.constraints.remove(*row);
                }
                cx.notify();
            }),
        )
        .remove_question(question)
        .size_full()
        .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for DatatypeForm {}

impl Focusable for DatatypeForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for DatatypeForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Datatype: {}", def.name).into(),
            Some(def) => format!("Alter: Datatype: {}", def.name).into(),
            None => "Create: Datatype".into(),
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
                    || !self.parts.is_empty()
                    || !self.subtype.read(cx).value().trim().is_empty()
            }
        }
    }
}

impl Render for DatatypeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages(cx);
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let editor = |title: &'static str, editor: &Entity<EditorState>, read_only: bool| {
            v_flex()
                .size_full()
                .gap_1()
                .child(div().text_sm().child(title))
                .child(Editor::new(editor).readonly(read_only).flex_1())
                .into_any_element()
        };
        let page = match pages[selected] {
            Page::General => self.render_general(cx),
            Page::Values | Page::Attributes | Page::Columns => self.render_parts(cx),
            Page::Constraints => self.render_constraints(cx),
            Page::Comments => editor("Datatype Comments", &self.comment, self.read_only),
            Page::Permissions => match &self.permissions {
                Some(permissions) => permissions.clone().into_any_element(),
                None => div().into_any_element(),
            },
            Page::PreviewSql => editor("SQL Preview", &self.preview, true),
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
                        TabBar::new("datatype-pages")
                            .underline()
                            .selected_index(selected)
                            .children(pages.iter().map(|page| {
                                Tab::new()
                                    .prefix(Icon::new(page.icon()).small())
                                    .label(page.label())
                            }))
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                let page = this.pages(cx)[*ix];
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
