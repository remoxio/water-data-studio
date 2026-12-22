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
use wds_catalog::forms::{Forms, TypeDef, TypeKind, TypePart};
use wds_catalog::scripts::Reads;
use wds_catalog::{Folder, Row};

use crate::connections::Connections;
use crate::grid::{Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::object_form::{self, ObjectForm, ObjectTarget};
use crate::options::Options;
use crate::permissions::GrantsEditor;
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::table_form::{Choice, choice, input, picked};
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, button_bar};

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
    servers: WeakEntity<Connections>,
    target: ObjectTarget,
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

impl ObjectForm for DatatypeForm {
    type Def = TypeDef;
    const FOLDERS: &'static [Folder] = &[Folder::Datatypes];
    const ROLES: bool = true;

    fn has(forms: &dyn Forms) -> bool {
        forms.has_datatypes()
    }

    fn reads(target: &ObjectTarget, name: &str) -> Reads {
        target.dialect.forms().datatype_reads(&target.schema, name)
    }

    fn def(target: &ObjectTarget, name: &str, rows: &[Vec<Row>]) -> Option<TypeDef> {
        target
            .dialect
            .forms()
            .datatype_def(&target.schema, name, rows)
    }

    fn drop(target: ObjectTarget, servers: Entity<Connections>, window: &mut Window, cx: &mut App) {
        object_form::drop(
            target,
            servers.downgrade(),
            |t, name, quote| t.dialect.forms().drop_datatype(&t.schema, name, quote),
            window,
            cx,
        );
    }

    /// `roles` are names with whether they log in, for Alter's permissions.
    fn new(
        target: ObjectTarget,
        original: Option<TypeDef>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<Connections>,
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

    fn shown_only(mut self, cx: &mut Context<Self>) -> Self {
        self.read_only = true;
        if let Some(permissions) = &self.permissions {
            permissions.update(cx, |permissions, _| permissions.set_read_only());
        }
        self
    }
}

impl DatatypeForm {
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
                        object_form::reload(&this.target, &this.servers, cx);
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
    fn server(&self) -> Option<&ServerId> {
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
