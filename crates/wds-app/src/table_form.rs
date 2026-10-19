//! Create Table, Alter Table and Table Properties.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, IndexPath, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::Node;
use wds_catalog::postgres::ddl::quote_ident;
use wds_catalog::postgres::table::{alter_table, create_table};
use wds_catalog::table::{ColumnDef, ConstraintDef, ConstraintKind, Grant, Privilege, TableDef};

use crate::grid::{EditGrid, GridState, label, section, tool_button};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::permissions::{self, PRIVILEGE_WIDTH, Target, legend, privilege_cell};
use crate::property_grid::{Property, PropertyGrid, PropertyGridState};
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::sql_highlighter;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

const DEFAULT_TABLESPACE: &str = "<DEFAULT>";

/// Choices for the form's dropdowns, read from the server.
pub struct Lists {
    pub schemas: Vec<SharedString>,
    pub tablespaces: Vec<SharedString>,
    /// Role names, with whether they can log in.
    pub roles: Vec<(SharedString, bool)>,
    pub data_types: Vec<SharedString>,
    /// NOT NULL constraints have names (PostgreSQL 18+).
    pub named_not_null: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Constraints,
    Storage,
    Comments,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Constraints => "Constraints",
            Page::Storage => "Storage",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::Table,
            Page::Constraints => AppIcon::KeyRound,
            Page::Storage => AppIcon::HardDrive,
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub(crate) type Choice = Entity<SelectState<Vec<SharedString>>>;

struct ColumnRow {
    original: Option<String>,
    sequence: String,
    type_schema: String,
    name: Entity<InputState>,
    data_type: Choice,
    length: Entity<InputState>,
    nullable: bool,
    /// The name of the NOT NULL constraint.
    not_null: Entity<InputState>,
    default: Entity<InputState>,
    precision: Entity<InputState>,
    scale: Entity<InputState>,
    array_dimensions: Entity<InputState>,
    comment: Entity<InputState>,
}

struct KeyRow {
    column: Entity<InputState>,
    referenced: Entity<InputState>,
}

struct ConstraintRow {
    original: Option<String>,
    name: Entity<InputState>,
    kind: Choice,
    /// Exclusion constraints cannot be edited; they keep their definition.
    fixed: Option<ConstraintKind>,
    ref_schema: Entity<InputState>,
    ref_table: Entity<InputState>,
    check: Entity<InputState>,
    keys: Vec<KeyRow>,
    tablespace: Choice,
    comment: Entity<InputState>,
    definition: String,
}

/// A row of the Constraints page.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    /// The NOT NULL constraint of a column, by its index.
    NotNull(usize),
    Constraint(usize),
}

pub struct TableForm {
    servers: WeakEntity<ServersPanel>,
    work_area: WeakEntity<WorkArea>,
    server: String,
    database: String,
    /// The loaded table, for Alter.
    original: Option<TableDef>,
    /// Table Properties: the loaded table, read only.
    read_only: bool,
    lists: Lists,
    page: Page,
    database_field: Entity<InputState>,
    schema: Choice,
    name: Entity<InputState>,
    columns: Vec<ColumnRow>,
    columns_grid: Entity<GridState>,
    column_properties: Entity<PropertyGridState>,
    constraints: Vec<ConstraintRow>,
    /// Its rows are [`Self::slots`].
    constraints_grid: Entity<GridState>,
    keys_grid: Entity<GridState>,
    constraint_properties: Entity<PropertyGridState>,
    storage: Entity<PropertyGridState>,
    owner: Choice,
    tablespace: Choice,
    storage_parameters: Entity<InputState>,
    temporary: bool,
    comment: Entity<EditorState>,
    grants: Vec<Grant>,
    /// Users (roles that log in), else groups.
    grantee_users: bool,
    grantee_type: Choice,
    grantee_search: Entity<InputState>,
    grantees_grid: Entity<GridState>,
    preview: Entity<EditorState>,
    running: bool,
    _subscriptions: Vec<Subscription>,
}

impl TableForm {
    /// `original` is the table to alter or show, or `None` to create one in
    /// `schema`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        servers: WeakEntity<ServersPanel>,
        work_area: WeakEntity<WorkArea>,
        server: String,
        database: String,
        schema: String,
        original: Option<TableDef>,
        lists: Lists,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_else(|| TableDef {
            schema,
            ..Default::default()
        });
        let database_field = input(&database, window, cx);
        let schema = choice(&lists.schemas, &def.schema, window, cx);
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(def.name.clone())
                .placeholder("<NEW_TABLE_NAME>")
        });
        let owner_names: Vec<SharedString> = lists.roles.iter().map(|(n, _)| n.clone()).collect();
        let owner = choice(&owner_names, &def.owner, window, cx);
        // A loaded table names its tablespace, the default one too.
        let mut tablespaces = Vec::new();
        if original.is_none() {
            tablespaces.push(SharedString::from(DEFAULT_TABLESPACE));
        }
        tablespaces.extend(lists.tablespaces.iter().cloned());
        let tablespace = choice(
            &tablespaces,
            if def.tablespace.is_empty() {
                DEFAULT_TABLESPACE
            } else {
                &def.tablespace
            },
            window,
            cx,
        );
        let storage_parameters = input(&def.storage_parameters, window, cx);
        let comment = cx.new(|cx| EditorState::new(window, cx).default_value(def.comment.clone()));
        let grantee_type = choice(&["Users".into(), "Groups".into()], "Users", window, cx);
        let grantee_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, cx);
            editor
        });
        let first_row = |rows: bool| {
            if rows {
                GridState::with_selection(0, 0)
            } else {
                GridState::default()
            }
        };
        let columns_grid = cx.new(|_| first_row(!def.columns.is_empty()));
        let constraints_grid = cx.new(|_| {
            first_row(!def.constraints.is_empty() || def.columns.iter().any(|c| !c.nullable))
        });
        let mut this = Self {
            servers,
            work_area,
            server,
            database,
            original,
            read_only,
            lists,
            page: Page::General,
            database_field,
            schema,
            name,
            columns: Vec::new(),
            columns_grid,
            column_properties: cx.new(|_| PropertyGridState::new(false)),
            constraints: Vec::new(),
            constraints_grid,
            keys_grid: cx.new(|_| GridState::default()),
            constraint_properties: cx.new(|_| PropertyGridState::new(false)),
            storage: cx.new(|_| PropertyGridState::new(true)),
            owner,
            tablespace,
            storage_parameters,
            temporary: def.temporary,
            comment,
            grants: def.grants.clone(),
            grantee_users: true,
            grantee_type,
            grantee_search,
            grantees_grid: cx.new(|_| GridState::default()),
            preview,
            running: false,
            _subscriptions: Vec::new(),
        };
        for column in &def.columns {
            this.add_column(column, window, cx);
        }
        for constraint in &def.constraints {
            this.add_constraint(constraint, window, cx);
        }
        let subscriptions = [
            cx.subscribe(
                &this.grantee_type,
                |this, select, _: &SelectEvent<_>, cx| {
                    this.grantee_users =
                        select.read(cx).selected_value().map(|v| v.as_ref()) != Some("Groups");
                    this.grantees_grid.update(cx, |grid, cx| grid.clear(cx));
                    cx.notify();
                },
            ),
            cx.subscribe(&this.grantee_search, |this, _, _: &InputEvent, cx| {
                this.grantees_grid.update(cx, |grid, cx| grid.clear(cx));
                cx.notify();
            }),
        ];
        this._subscriptions.extend(subscriptions);
        this
    }

    fn is_create(&self) -> bool {
        self.original.is_none()
    }

    fn add_column(&mut self, def: &ColumnDef, window: &mut Window, cx: &mut Context<Self>) {
        let row = ColumnRow {
            original: def.original.clone(),
            sequence: def.sequence.clone(),
            type_schema: def.type_schema.clone(),
            name: input(&def.name, window, cx),
            data_type: choice(&self.lists.data_types, &def.data_type, window, cx),
            length: input(&def.length, window, cx),
            nullable: def.nullable,
            not_null: input(&def.not_null_name, window, cx),
            default: input(&def.default, window, cx),
            precision: input(&def.precision, window, cx),
            scale: input(&def.scale, window, cx),
            array_dimensions: input(&def.array_dimensions, window, cx),
            comment: input(&def.comment, window, cx),
        };
        self.columns.push(row);
    }

    /// A new column: varchar(25), nullable.
    fn new_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blank = ColumnDef {
            data_type: "character varying".into(),
            length: "25".into(),
            nullable: true,
            ..Default::default()
        };
        self.add_column(&blank, window, cx);
        focus(&self.columns[self.columns.len() - 1].name, window, cx);
        cx.notify();
    }

    fn add_constraint(&mut self, def: &ConstraintDef, window: &mut Window, cx: &mut Context<Self>) {
        let kinds: Vec<SharedString> = ConstraintKind::EDITABLE
            .iter()
            .map(|kind| kind.label().into())
            .collect();
        let name = input(&def.name, window, cx);
        let mut tablespaces = vec![SharedString::from(DEFAULT_TABLESPACE)];
        tablespaces.extend(self.lists.tablespaces.iter().cloned());
        let keys: Vec<KeyRow> = def
            .columns
            .iter()
            .enumerate()
            .map(|(ix, column)| {
                let referenced = def.ref_columns.get(ix).map_or("", String::as_str);
                key_row(column, referenced, window, cx)
            })
            .collect();
        let check = if def.kind == ConstraintKind::Exclusion {
            &def.definition
        } else {
            &def.check
        };
        self.constraints.push(ConstraintRow {
            original: def.original.clone(),
            name,
            kind: choice(&kinds, def.kind.label(), window, cx),
            fixed: (def.kind == ConstraintKind::Exclusion).then_some(def.kind),
            ref_schema: input(&def.ref_schema, window, cx),
            ref_table: input(&def.ref_table, window, cx),
            check: input(check, window, cx),
            keys,
            tablespace: choice(
                &tablespaces,
                if def.tablespace.is_empty() {
                    DEFAULT_TABLESPACE
                } else {
                    &def.tablespace
                },
                window,
                cx,
            ),
            comment: input(&def.comment, window, cx),
            definition: def.definition.clone(),
        });
    }

    fn new_constraint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_constraint(&ConstraintDef::default(), window, cx);
        focus(
            &self.constraints[self.constraints.len() - 1].name,
            window,
            cx,
        );
        cx.notify();
    }

    /// The Constraints page's rows: the NOT NULL constraints, when they have
    /// names, then the others.
    fn slots(&self, cx: &App) -> Vec<Slot> {
        let not_null = self
            .columns
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                self.lists.named_not_null
                    && !row.nullable
                    && !row.name.read(cx).value().trim().is_empty()
            })
            .map(|(ix, _)| Slot::NotNull(ix));
        not_null
            .chain((0..self.constraints.len()).map(Slot::Constraint))
            .collect()
    }

    fn selected_slot(&self, cx: &App) -> Option<Slot> {
        let row = self.constraints_grid.read(cx).selected_row()?;
        self.slots(cx).get(row).copied()
    }

    fn remove_slot(&mut self, row: usize, cx: &mut Context<Self>) {
        match self.slots(cx).get(row) {
            Some(Slot::NotNull(column)) => self.columns[*column].nullable = true,
            Some(Slot::Constraint(ix)) => {
                self.constraints.remove(*ix);
            }
            None => {}
        }
        cx.notify();
    }

    /// The selected constraint, when its columns can be edited.
    fn editable_constraint(&self, cx: &App) -> Option<usize> {
        match self.selected_slot(cx)? {
            Slot::Constraint(ix) if self.constraints[ix].fixed.is_none() => Some(ix),
            _ => None,
        }
    }

    fn new_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.editable_constraint(cx) else {
            return;
        };
        let key = key_row("", "", window, cx);
        focus(&key.column, window, cx);
        self.constraints[ix].keys.push(key);
        cx.notify();
    }

    /// The column of the selected key row.
    fn selected_key(&self, cx: &App) -> Option<SharedString> {
        let row = self.keys_grid.read(cx).selected_row()?;
        let key = self.constraints[self.editable_constraint(cx)?]
            .keys
            .get(row)?;
        Some(key.column.read(cx).value().clone())
    }

    fn remove_key(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(ix) = self.editable_constraint(cx)
            && row < self.constraints[ix].keys.len()
        {
            self.constraints[ix].keys.remove(row);
        }
        cx.notify();
    }

    /// The grantees the Permissions page lists.
    fn grantees(&self, cx: &App) -> Vec<SharedString> {
        let search = self.grantee_search.read(cx).value().to_lowercase();
        self.lists
            .roles
            .iter()
            .filter(|(_, login)| *login == self.grantee_users)
            .filter(|(name, _)| search.is_empty() || name.to_lowercase().contains(&search))
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// The definition the form shows now.
    fn current(&self, cx: &App) -> TableDef {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let picked = |state: &Choice| {
            state
                .read(cx)
                .selected_value()
                .map(|value| value.to_string())
                .unwrap_or_default()
        };
        let columns = self
            .columns
            .iter()
            .filter(|row| !text(&row.name).is_empty())
            .map(|row| ColumnDef {
                original: row.original.clone(),
                name: text(&row.name),
                data_type: picked(&row.data_type),
                sequence: row.sequence.clone(),
                type_schema: row.type_schema.clone(),
                length: text(&row.length),
                precision: text(&row.precision),
                scale: text(&row.scale),
                array_dimensions: text(&row.array_dimensions),
                nullable: row.nullable,
                not_null_name: if self.lists.named_not_null && !row.nullable {
                    text(&row.not_null)
                } else {
                    String::new()
                },
                default: text(&row.default),
                comment: text(&row.comment),
            })
            .collect();
        let constraints = self
            .constraints
            .iter()
            .filter(|row| !text(&row.name).is_empty() || row.original.is_some())
            .map(|row| {
                let kind = row.fixed.unwrap_or_else(|| {
                    let label = picked(&row.kind);
                    ConstraintKind::EDITABLE
                        .into_iter()
                        .find(|kind| kind.label() == label)
                        .unwrap_or_default()
                });
                let keys: Vec<&KeyRow> = row
                    .keys
                    .iter()
                    .filter(|key| !text(&key.column).is_empty())
                    .collect();
                let tablespace = picked(&row.tablespace);
                ConstraintDef {
                    original: row.original.clone(),
                    name: text(&row.name),
                    kind,
                    columns: keys.iter().map(|key| text(&key.column)).collect(),
                    ref_schema: text(&row.ref_schema),
                    ref_table: text(&row.ref_table),
                    ref_columns: keys
                        .iter()
                        .map(|key| text(&key.referenced))
                        .filter(|column| !column.is_empty())
                        .collect(),
                    check: if row.fixed.is_some() {
                        String::new()
                    } else {
                        text(&row.check)
                    },
                    tablespace: if tablespace == DEFAULT_TABLESPACE {
                        String::new()
                    } else {
                        tablespace
                    },
                    comment: text(&row.comment),
                    definition: row.definition.clone(),
                }
            })
            .collect();
        let tablespace = picked(&self.tablespace);
        TableDef {
            schema: picked(&self.schema),
            name: text(&self.name),
            columns,
            constraints,
            owner: picked(&self.owner),
            tablespace: if tablespace == DEFAULT_TABLESPACE {
                String::new()
            } else {
                tablespace
            },
            storage_parameters: text(&self.storage_parameters),
            temporary: self.temporary,
            comment: self.comment.read(cx).value().trim().to_owned(),
            grants: self.grants.clone(),
        }
    }

    /// The statements Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let def = self.current(cx);
        if def.name.is_empty() {
            return Err("Required: Table name");
        }
        let quote = cx.global::<Options>().pg_quote();
        Ok(match &self.original {
            Some(original) => alter_table(original, &def, quote),
            None => create_table(&def, quote),
        })
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::Constraints {
            // The name the server gives an unnamed one.
            let table = self.name.read(cx).value().trim().to_owned();
            for row in &self.columns {
                let column = row.name.read(cx).value().trim().to_owned();
                row.not_null.update(cx, |input, cx| {
                    input.set_placeholder(format!("{table}_{column}_not_null"), window, cx)
                });
            }
        }
        if page == Page::PreviewSql {
            let quote = cx.global::<Options>().pg_quote();
            let separator = cx.global::<Options>().pg_separator();
            let sql = match self.statements(cx) {
                // What the table is.
                _ if self.read_only => {
                    let original = self.original.as_ref().expect("properties of a table");
                    wds_catalog::script(&create_table(original, quote), &separator)
                }
                Err(missing) => format!("/* {missing} */"),
                Ok(statements) if statements.is_empty() => "/* No changes have been made */".into(),
                Ok(statements) => wds_catalog::script(&statements, &separator),
            };
            self.preview
                .update(cx, |preview, cx| preview.set_value(sql, window, cx));
        }
        cx.notify();
    }

    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![
            Page::General,
            Page::Constraints,
            Page::Storage,
            Page::Comments,
        ];
        if !self.is_create() {
            pages.push(Page::Permissions);
        }
        pages.push(Page::PreviewSql);
        pages
    }

    /// Runs the statements in one transaction; on success the tab closes and
    /// the tree lists the table again.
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
        // The statements name the schema's own types without the schema.
        let schema = quote_ident(&self.current(cx).schema);
        let mut statements = statements;
        statements.insert(0, format!("SET LOCAL search_path TO {schema}, public"));
        let (server, database) = (self.server.clone(), self.database.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.execute_all(&server, &database, statements)
        }) else {
            return;
        };
        let folder = Node::Folder {
            db: self.database.clone(),
            schema: self.current(cx).schema,
            folder: wds_catalog::Folder::Tables,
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

    fn cycle_privilege(&mut self, grantee: &str, privilege: Privilege, cx: &mut Context<Self>) {
        let ix = match self
            .grants
            .iter()
            .position(|grant| grant.grantee == grantee)
        {
            Some(ix) => ix,
            None => {
                self.grants.push(Grant {
                    grantee: grantee.to_owned(),
                    ..Default::default()
                });
                self.grants.len() - 1
            }
        };
        permissions::cycle(&mut self.grants[ix].privileges, privilege);
        self.grants.retain(|grant| !grant.privileges.is_empty());
        cx.notify();
    }

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let rows = self.columns.iter().enumerate().map(|(ix, row)| {
            vec![
                Input::new(&row.name)
                    .appearance(false)
                    .small()
                    .disabled(ro)
                    .into_any_element(),
                Select::new(&row.data_type)
                    .appearance(false)
                    .small()
                    .disabled(ro)
                    .into_any_element(),
                Input::new(&row.length)
                    .appearance(false)
                    .small()
                    .disabled(ro)
                    .into_any_element(),
                h_flex()
                    .size_full()
                    .justify_center()
                    .child(
                        Checkbox::new(("nullable", ix))
                            .checked(row.nullable)
                            .disabled(ro)
                            .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                this.columns[ix].nullable = *checked;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            ]
        });
        let columns = EditGrid::new("columns", &self.columns_grid)
            .column("Column Name", 200.)
            .column("Data Type", 220.)
            .column("Length", 80.)
            .column("Allow Nulls", 90.)
            .rows(rows)
            .editable(!ro)
            .on_add(
                "Add column",
                cx.listener(|this, _, window, cx| this.new_column(window, cx)),
            )
            .on_remove(
                "Remove column",
                cx.listener(|this, row: &usize, _, cx| {
                    this.columns.remove(*row);
                    cx.notify();
                }),
            );
        let selected = self
            .columns_grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.columns.get(row));
        let columns = columns.remove_question(match selected {
            Some(row) => format!("Remove the column \"{}\"?", row.name.read(cx).value()),
            None => String::new(),
        });
        let editor = |state: Option<&Entity<InputState>>| match state {
            Some(state) => Input::new(state)
                .appearance(false)
                .small()
                .disabled(ro)
                .into_any_element(),
            None => div().into_any_element(),
        };
        let properties = PropertyGrid::new("column-properties", &self.column_properties).group(
            "General",
            [
                Property::new(
                    "Default Value",
                    "The value of the column in new rows that do not set it: an SQL \
                     expression, or the GENERATED clause of identity and generated columns.",
                    editor(selected.map(|row| &row.default)),
                ),
                Property::new(
                    "Precision",
                    "The number of digits of numeric types, or of fractional seconds of \
                     time types.",
                    editor(selected.map(|row| &row.precision)),
                ),
                Property::new(
                    "Scale",
                    "The number of digits after the decimal point of numeric types.",
                    editor(selected.map(|row| &row.scale)),
                ),
                Property::new(
                    "Array Dimension",
                    "Empty for a single value, 1 for an array, 2 for an array of arrays.",
                    editor(selected.map(|row| &row.array_dimensions)),
                ),
                Property::new(
                    "Comments",
                    "The column's comment.",
                    editor(selected.map(|row| &row.comment)),
                ),
            ],
        );
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .child(field(
                "Schema:",
                Select::new(&self.schema).disabled(!self.is_create()),
            ))
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .child(columns.flex_1())
            .child(section("Column", cx))
            .child(properties.flex_none().h(px(230.)))
            .into_any_element()
    }

    fn render_constraints(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let slots = self.slots(cx);
        let rows = slots.iter().map(|slot| match *slot {
            Slot::NotNull(column) => vec![
                Input::new(&self.columns[column].not_null)
                    .appearance(false)
                    .small()
                    .disabled(ro)
                    .into_any_element(),
                label("Not Null").into_any_element(),
                div().into_any_element(),
                div().into_any_element(),
                div().into_any_element(),
            ],
            Slot::Constraint(ix) => {
                let constraint = &self.constraints[ix];
                vec![
                    Input::new(&constraint.name)
                        .appearance(false)
                        .small()
                        .disabled(ro)
                        .into_any_element(),
                    match constraint.fixed {
                        Some(kind) => label(kind.label()).into_any_element(),
                        None => Select::new(&constraint.kind)
                            .appearance(false)
                            .small()
                            .disabled(ro)
                            .into_any_element(),
                    },
                    Input::new(&constraint.ref_schema)
                        .appearance(false)
                        .small()
                        .disabled(ro)
                        .into_any_element(),
                    Input::new(&constraint.ref_table)
                        .appearance(false)
                        .small()
                        .disabled(ro)
                        .into_any_element(),
                    Input::new(&constraint.check)
                        .appearance(false)
                        .small()
                        .disabled(ro || constraint.fixed.is_some())
                        .into_any_element(),
                ]
            }
        });
        let constraints = EditGrid::new("constraints", &self.constraints_grid)
            .column("Name", 220.)
            .column("Type", 140.)
            .column("Ref Schema", 120.)
            .column("Ref Table", 140.)
            .column("Check Condition", 260.)
            .rows(rows)
            .editable(!ro)
            .on_add(
                "Add constraint",
                cx.listener(|this, _, window, cx| this.new_constraint(window, cx)),
            )
            .on_remove(
                "Remove constraint",
                cx.listener(|this, row: &usize, _, cx| this.remove_slot(*row, cx)),
            )
            .remove_question(match self.selected_slot(cx) {
                Some(Slot::NotNull(column)) => format!(
                    "Remove the NOT NULL constraint of the column \"{}\"? The column will \
                     allow nulls.",
                    self.columns[column].name.read(cx).value()
                ),
                Some(Slot::Constraint(ix)) => format!(
                    "Remove the constraint \"{}\"?",
                    self.constraints[ix].name.read(cx).value()
                ),
                None => String::new(),
            });

        let (key_rows, tablespace, comment): (Vec<Vec<AnyElement>>, AnyElement, AnyElement) =
            match self.selected_slot(cx) {
                Some(Slot::NotNull(column)) => (
                    vec![vec![
                        h_flex()
                            .gap_1()
                            .pl_2()
                            .text_sm()
                            .child(Icon::new(AppIcon::Columns3).small())
                            .child(self.columns[column].name.read(cx).value().clone())
                            .into_any_element(),
                        div().into_any_element(),
                    ]],
                    div().into_any_element(),
                    div().into_any_element(),
                ),
                Some(Slot::Constraint(ix)) => {
                    let constraint = &self.constraints[ix];
                    (
                        constraint
                            .keys
                            .iter()
                            .map(|key| {
                                vec![
                                    Input::new(&key.column)
                                        .appearance(false)
                                        .small()
                                        .disabled(ro)
                                        .into_any_element(),
                                    Input::new(&key.referenced)
                                        .appearance(false)
                                        .small()
                                        .disabled(ro)
                                        .into_any_element(),
                                ]
                            })
                            .collect(),
                        Select::new(&constraint.tablespace)
                            .appearance(false)
                            .small()
                            .disabled(ro)
                            .into_any_element(),
                        Input::new(&constraint.comment)
                            .appearance(false)
                            .small()
                            .disabled(ro)
                            .into_any_element(),
                    )
                }
                None => (
                    Vec::new(),
                    div().into_any_element(),
                    div().into_any_element(),
                ),
            };
        let keys = EditGrid::new("keys", &self.keys_grid)
            .column("Table Columns", 220.)
            .column("Referenced Columns", 220.)
            .rows(key_rows)
            .editable(!ro && self.editable_constraint(cx).is_some())
            .on_add(
                "Add column",
                cx.listener(|this, _, window, cx| this.new_key(window, cx)),
            )
            .on_remove(
                "Remove column",
                cx.listener(|this, row: &usize, _, cx| this.remove_key(*row, cx)),
            )
            .remove_question(self.selected_key(cx).map_or(String::new(), |key| {
                format!("Remove the column \"{key}\" from the constraint?")
            }));
        let details = PropertyGrid::new("constraint-properties", &self.constraint_properties)
            .group(
                "General",
                [
                    Property::new(
                        "Tablespace",
                        "Where the index of a primary key or unique constraint is stored.",
                        tablespace,
                    ),
                    Property::new("Comment", "The constraint's comment.", comment),
                ],
            );
        v_flex()
            .size_full()
            .gap_2()
            .child(section("Constraint on Table", cx))
            .child(constraints.flex_1())
            .child(section("Constraint Definition", cx))
            .child(keys.flex_none().h(px(170.)))
            .child(section("Constraint Details", cx))
            .child(details.flex_none().h(px(140.)))
            .into_any_element()
    }

    fn render_storage(&self, cx: &mut Context<Self>) -> AnyElement {
        PropertyGrid::new("storage", &self.storage)
            .group(
                "General",
                [
                    Property::new(
                        "Owner",
                        "The role that owns the table.",
                        Select::new(&self.owner)
                            .appearance(false)
                            .small()
                            .disabled(self.read_only),
                    ),
                    Property::new(
                        "Tablespace",
                        "Where the table's data is stored.",
                        Select::new(&self.tablespace)
                            .appearance(false)
                            .small()
                            .disabled(self.read_only),
                    ),
                    Property::new(
                        "Storage Parameters",
                        "Options of the table's storage, separated by commas, such as \
                         fillfactor=70.",
                        Input::new(&self.storage_parameters)
                            .appearance(false)
                            .small()
                            .disabled(self.read_only),
                    ),
                ],
            )
            .group(
                "Options",
                [Property::new(
                    "Temporary",
                    "The table is dropped at the end of the session. Set when the table \
                     is created.",
                    Checkbox::new("temporary")
                        .checked(self.temporary)
                        .disabled(!self.is_create())
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            this.temporary = *checked;
                            cx.notify();
                        })),
                )],
            )
            .size_full()
            .into_any_element()
    }

    fn render_comments(&self) -> AnyElement {
        v_flex()
            .size_full()
            .gap_1()
            .child(div().text_sm().child("Table Comments"))
            .child(Editor::new(&self.comment).readonly(self.read_only).flex_1())
            .into_any_element()
    }

    fn render_permissions(&self, cx: &mut Context<Self>) -> AnyElement {
        let original = self
            .original
            .as_ref()
            .map(|def| def.grants.as_slice())
            .unwrap_or_default();
        let icon = if self.grantee_users {
            AppIcon::User
        } else {
            AppIcon::Users
        };
        let rows = self.grantees(cx).into_iter().map(|grantee| {
            let state = |grants: &[Grant], privilege| {
                grants
                    .iter()
                    .find(|grant| grant.grantee == grantee.as_ref())
                    .and_then(|grant| grant.privileges.get(&privilege).copied())
            };
            let mut cells = vec![
                Icon::new(icon).small().into_any_element(),
                label(grantee.clone()).into_any_element(),
            ];
            for privilege in Privilege::ALL {
                let grantee = grantee.clone();
                cells.push(
                    privilege_cell(
                        SharedString::from(format!("{grantee}-{}", privilege.keyword())),
                        state(&self.grants, privilege),
                        state(original, privilege),
                        cx,
                    )
                    .when(!self.read_only, |cell| {
                        cell.on_click(cx.listener(move |this, _, _, cx| {
                            this.cycle_privilege(&grantee, privilege, cx)
                        }))
                    })
                    .into_any_element(),
                );
            }
            cells
        });
        let mut grid = EditGrid::new("grantees", &self.grantees_grid)
            .column("", 28.)
            .column(if self.grantee_users { "User" } else { "Group" }, 180.);
        for privilege in Privilege::ALL {
            grid = grid.column(privilege.label(), PRIVILEGE_WIDTH);
        }
        let grid = grid.rows(rows).tool(
            tool_button("column-permissions", AppIcon::Columns3, "Columns...")
                .tooltip("The selected grantee's permissions on each column")
                .disabled(self.read_only || self.grantees_grid.read(cx).selected_row().is_none())
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_column_permissions(window, cx)),
                ),
        );
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child("Permissions for Grantee Type:")
                    .child(
                        div()
                            .w(px(140.))
                            .child(Select::new(&self.grantee_type).small()),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .w(px(220.))
                            .child(Input::new(&self.grantee_search).small()),
                    ),
            )
            .child(grid.flex_1())
            .child(h_flex().child(div().flex_1()).child(legend(cx)))
            .into_any_element()
    }

    /// The selected grantee's privileges on the table's columns, in a new tab.
    fn open_column_permissions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let grantee = self
            .grantees_grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.grantees(cx).get(row).cloned());
        let (Some(original), Some(grantee)) = (&self.original, grantee) else {
            return;
        };
        let target = Target {
            server: self.server.clone(),
            database: self.database.clone(),
            schema: original.schema.clone(),
            table: original.name.clone(),
            columns: original.columns.iter().map(|c| c.name.clone()).collect(),
            grantee: grantee.to_string(),
            user: self.grantee_users,
        };
        permissions::open(
            self.servers.clone(),
            self.work_area.clone(),
            target,
            window,
            cx,
        );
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

impl EventEmitter<DocumentEvent> for TableForm {}

impl Focusable for TableForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for TableForm {
    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Table: {}", def.name).into(),
            Some(def) => format!("Alter: Table: {}", def.name).into(),
            None => "Create: Table".into(),
        }
    }

    fn has_changes(&self, cx: &App) -> bool {
        if self.read_only {
            return false;
        }
        let def = self.current(cx);
        match &self.original {
            Some(original) => *original != def,
            None => !def.name.is_empty() || !def.columns.is_empty(),
        }
    }
}

impl Render for TableForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(cx),
            Page::Constraints => self.render_constraints(cx),
            Page::Storage => self.render_storage(cx),
            Page::Comments => self.render_comments(),
            Page::Permissions => self.render_permissions(cx),
            Page::PreviewSql => self.render_preview(),
        };
        let action = if self.is_create() { "Create" } else { "Alter" };
        let read_only = self.read_only;
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_3()
                    .child(
                        TabBar::new("table-pages")
                            .underline()
                            .selected_index(selected)
                            .children(pages.iter().map(|page| {
                                Tab::new()
                                    .prefix(Icon::new(page.icon()).small())
                                    .label(page.label())
                            }))
                            .on_click(cx.listener(move |this, ix: &usize, window, cx| {
                                let page = this.pages()[*ix];
                                this.show_page(page, window, cx);
                            })),
                    )
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(
                button_bar(cx)
                    .when(!read_only, |bar| {
                        bar.child(
                            Button::new("run")
                                .primary()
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

pub(crate) fn input(value: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let value = value.to_owned();
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}

/// A dropdown with `current` selected, added when missing.
pub(crate) fn choice(
    items: &[SharedString],
    current: &str,
    window: &mut Window,
    cx: &mut App,
) -> Choice {
    let mut items = items.to_vec();
    if !current.is_empty() && !items.iter().any(|item| item.as_ref() == current) {
        items.push(current.to_owned().into());
    }
    let selected = items.iter().position(|item| item.as_ref() == current);
    cx.new(|cx| SelectState::new(items, selected.map(IndexPath::new), window, cx))
}

fn key_row(column: &str, referenced: &str, window: &mut Window, cx: &mut App) -> KeyRow {
    KeyRow {
        column: input(column, window, cx),
        referenced: input(referenced, window, cx),
    }
}

fn focus(input: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    input.update(cx, |input, cx| input.focus(window, cx));
}
