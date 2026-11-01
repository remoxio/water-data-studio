//! Create Table, Alter Table and Table Properties.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, IndexPath, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::TableFeatures;
use wds_catalog::table::{ColumnDef, ConstraintDef, ConstraintKind, Identity, TableDef};
use wds_catalog::{Dialect, Folder};
use wds_catalog::{Kind, Node, Row};

use crate::connections::Connections;
use crate::grid::{self, Cell, EditGrid, GridState, section};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::object_options::{self, ObjectOptions};
use crate::options::Options;
use crate::permissions::{self, GrantsEditor, Target};
use crate::property_grid::{Property, PropertyGrid, PropertyGridState};
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::servers_panel::item_icon;
use crate::sql_highlighter;
use crate::tree_menu::Target as TreeTarget;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};
use crate::{collation_dialog, properties_dialog, storage_dialog};

const DEFAULT_TABLESPACE: &str = "<DEFAULT>";
const INITIALLY: [&str; 2] = ["IMMEDIATE", "DEFERRED"];

/// Choices for the form's dropdowns, read from the server.
pub struct Lists {
    pub schemas: Vec<SharedString>,
    pub tablespaces: Vec<SharedString>,
    /// Role names, with whether they can log in.
    pub roles: Vec<(SharedString, bool)>,
    pub data_types: Vec<SharedString>,
    /// NOT NULL constraints have names (PostgreSQL 18+).
    pub named_not_null: bool,
    /// `schema.rule` of the database's rules and bound defaults (SQL
    /// Server).
    pub rules: Vec<SharedString>,
    pub bound_defaults: Vec<SharedString>,
}

/// Opens a dialog for the column at the index.
type ColumnDialog = fn(&mut TableForm, usize, &mut Window, &mut Context<TableForm>);

/// A column bound to no rule or default of its own.
const NONE_BOUND: &str = "<None>";

/// `<None>` and the rules or defaults a column can be bound to.
fn bound_choice(
    items: &[SharedString],
    current: &str,
    window: &mut Window,
    cx: &mut App,
) -> Choice {
    let items: Vec<SharedString> = std::iter::once(NONE_BOUND.into())
        .chain(items.iter().cloned())
        .collect();
    let current = if current.is_empty() {
        NONE_BOUND
    } else {
        current
    };
    choice(&items, current, window, cx)
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Constraints,
    Storage,
    Dependencies,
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
            Page::Dependencies => "Dependencies",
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
            Page::Dependencies => AppIcon::Network,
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
    was_not_null: bool,
    /// The name of the NOT NULL constraint.
    not_null: Entity<InputState>,
    default: Entity<InputState>,
    default_name: String,
    /// What follows the default, kept as loaded.
    options: String,
    precision: Entity<InputState>,
    scale: Entity<InputState>,
    array_dimensions: Entity<InputState>,
    comment: Entity<InputState>,
    collation: Entity<InputState>,
    identity: bool,
    seed: Entity<InputState>,
    increment: Entity<InputState>,
    not_for_replication: bool,
    row_guid: bool,
    rule: Choice,
    bound_default: Choice,
    extended_properties: Vec<(String, String)>,
}

struct KeyRow {
    column: Entity<InputState>,
    referenced: Entity<InputState>,
}

struct ConstraintRow {
    /// Read only; Alter only drops it or changes its comment.
    loaded: Option<ConstraintDef>,
    name: Entity<InputState>,
    kind: Choice,
    ref_schema: Entity<InputState>,
    ref_table: Entity<InputState>,
    check: Entity<InputState>,
    keys: Vec<KeyRow>,
    tablespace: Choice,
    comment: Entity<InputState>,
    on_delete: Choice,
    on_update: Choice,
    match_type: Choice,
    deferrable: bool,
    initially: Choice,
    /// Clustered or not, for keys.
    index_type: Choice,
}

/// A row of the Constraints page.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    /// The NOT NULL constraint of a column, by its index.
    NotNull(usize),
    Constraint(usize),
}

pub struct TableForm {
    servers: WeakEntity<Connections>,
    work_area: WeakEntity<WorkArea>,
    dialect: Dialect,
    features: TableFeatures,
    server: ServerId,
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
    /// The dialect's own, on the Storage page.
    options: ObjectOptions,
    comment: Entity<EditorState>,
    permissions: Entity<GrantsEditor>,
    /// Table Properties: (kind, schema, name) of what depends on the table.
    dependencies: Vec<(Kind, String, String)>,
    dependencies_grid: Entity<GridState>,
    preview: Entity<EditorState>,
    running: bool,
}

impl TableForm {
    /// `original` is the table to alter or show, or `None` to create one in
    /// `schema`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        servers: WeakEntity<Connections>,
        work_area: WeakEntity<WorkArea>,
        dialect: Dialect,
        server: ServerId,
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
        let options = ObjectOptions::new(
            dialect.forms().table_options(),
            &def.options,
            &lists.tablespaces,
            window,
            cx,
        );
        let comment = cx.new(|cx| EditorState::new(window, cx).default_value(def.comment.clone()));
        let roles = lists.roles.clone();
        let grants = def.grants.clone();
        let permissions = cx.new(|cx| {
            let privileges = dialect.forms().privileges(Folder::Tables);
            GrantsEditor::new(roles, privileges, grants, read_only, window, cx)
        });
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(dialect), cx);
            editor
        });
        let first_row = |rows: bool, cx: &mut Context<GridState>| {
            if rows {
                GridState::with_selection(0, 0, cx)
            } else {
                GridState::new(cx)
            }
        };
        let columns_grid = cx.new(|cx| first_row(!def.columns.is_empty(), cx));
        let constraints_grid = cx.new(|cx| {
            first_row(
                !def.constraints.is_empty() || def.columns.iter().any(|c| !c.nullable),
                cx,
            )
        });
        let mut this = Self {
            servers,
            work_area,
            dialect,
            features: dialect.forms().table_features(),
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
            keys_grid: cx.new(GridState::new),
            constraint_properties: cx.new(|_| PropertyGridState::new(false)),
            storage: cx.new(|_| PropertyGridState::new(true)),
            owner,
            tablespace,
            storage_parameters,
            temporary: def.temporary,
            options,
            comment,
            permissions,
            dependencies: Vec::new(),
            dependencies_grid: cx.new(GridState::new),
            preview,
            running: false,
        };
        for column in &def.columns {
            this.add_column(column, window, cx);
        }
        for constraint in &def.constraints {
            this.add_constraint(constraint, window, cx);
        }
        // A new table has no columns to grant on yet.
        if this.original.is_some() {
            let form = cx.entity().downgrade();
            this.permissions.update(cx, |permissions, _| {
                permissions.on_columns(move |grantee, user, window, cx| {
                    let _ = form.update(cx, |this, cx| {
                        this.open_column_permissions(grantee, user, window, cx)
                    });
                })
            });
        }
        this
    }

    /// The objects that depend on the table, from REFERENCED_BY's rows.
    pub fn with_dependencies(mut self, rows: &[Row]) -> Self {
        let text = |row: &Row, ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
        self.dependencies = rows
            .iter()
            .map(|row| (Kind::parse(&text(row, 0)), text(row, 2), text(row, 3)))
            .collect();
        self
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
            was_not_null: def.original.is_some() && !def.nullable,
            not_null: input(&def.not_null_name, window, cx),
            default: input(&def.default, window, cx),
            default_name: def.default_name.clone(),
            options: def.options.clone(),
            precision: input(&def.precision, window, cx),
            scale: input(&def.scale, window, cx),
            array_dimensions: input(&def.array_dimensions, window, cx),
            comment: input(&def.comment, window, cx),
            collation: input(&def.collation, window, cx),
            identity: def.identity.is_some(),
            seed: identity_input(def.identity.as_ref().map(|i| &i.seed), window, cx),
            increment: identity_input(def.identity.as_ref().map(|i| &i.increment), window, cx),
            not_for_replication: def.identity.as_ref().is_some_and(|i| i.not_for_replication),
            row_guid: def.row_guid,
            rule: bound_choice(&self.lists.rules, &def.rule, window, cx),
            bound_default: bound_choice(&self.lists.bound_defaults, &def.bound_default, window, cx),
            extended_properties: def.extended_properties.clone(),
        };
        self.columns.push(row);
    }

    /// A new column: varchar(25), nullable.
    fn new_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let blank = ColumnDef {
            data_type: self.features.new_column_type.into(),
            length: "25".into(),
            nullable: true,
            ..Default::default()
        };
        self.add_column(&blank, window, cx);
        focus(&self.columns[self.columns.len() - 1].name, window, cx);
        cx.notify();
    }

    fn add_constraint(&mut self, def: &ConstraintDef, window: &mut Window, cx: &mut Context<Self>) {
        let features = &self.features;
        let kinds: Vec<SharedString> = features
            .constraint_kinds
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
        let check = if matches!(
            def.kind,
            ConstraintKind::Exclusion | ConstraintKind::Connection
        ) {
            &def.definition
        } else {
            &def.check
        };
        let mut pick = |items: &[&str], value: &str| {
            let items: Vec<SharedString> = items.iter().map(|&item| item.into()).collect();
            let value = match items.first() {
                Some(first) if value.is_empty() => first.as_ref(),
                _ => value,
            };
            choice(&items, value, window, cx)
        };
        let on_delete = pick(features.actions, &def.on_delete);
        let on_update = pick(features.actions, &def.on_update);
        let match_type = pick(features.match_types, &def.match_type);
        let initially = pick(&INITIALLY, INITIALLY[def.initially_deferred as usize]);
        let index_types: Vec<&str> = std::iter::once(DEFAULT_TABLESPACE)
            .chain(features.key_index_types.iter().copied())
            .collect();
        let index_type = pick(&index_types, &def.index_type);
        self.constraints.push(ConstraintRow {
            loaded: def.original.is_some().then(|| def.clone()),
            name,
            kind: choice(&kinds, def.kind.label(), window, cx),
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
            on_delete,
            on_update,
            match_type,
            deferrable: def.deferrable,
            initially,
            index_type,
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

    fn editable_constraint(&self, cx: &App) -> Option<usize> {
        match self.selected_slot(cx)? {
            Slot::Constraint(ix) if self.constraints[ix].loaded.is_none() => Some(ix),
            _ => None,
        }
    }

    fn constraint_kind(row: &ConstraintRow, cx: &App) -> ConstraintKind {
        if let Some(loaded) = &row.loaded {
            return loaded.kind;
        }
        let label = picked(&row.kind, cx);
        ConstraintKind::EDITABLE
            .into_iter()
            .find(|kind| kind.label() == label)
            .unwrap_or_default()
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

    /// The definition the form shows now.
    fn current(&self, cx: &App) -> TableDef {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let picked = |state: &Choice| picked(state, cx);
        let forms = self.dialect.forms();
        // What the type does not take is left out.
        let taken = |applies: bool, state: &Entity<InputState>| {
            if applies { text(state) } else { String::new() }
        };
        let columns = self
            .columns
            .iter()
            .filter(|row| !text(&row.name).is_empty())
            .map(|row| {
                let data_type = picked(&row.data_type);
                let takes = forms.type_modifiers(&data_type);
                (row, data_type, takes)
            })
            .map(|(row, data_type, takes)| ColumnDef {
                original: row.original.clone(),
                name: text(&row.name),
                data_type,
                sequence: row.sequence.clone(),
                type_schema: row.type_schema.clone(),
                length: taken(takes.length, &row.length),
                precision: taken(takes.precision, &row.precision),
                scale: taken(takes.scale, &row.scale),
                array_dimensions: text(&row.array_dimensions),
                nullable: row.nullable,
                not_null_name: if self.lists.named_not_null && !row.nullable {
                    text(&row.not_null)
                } else {
                    String::new()
                },
                default: text(&row.default),
                default_name: row.default_name.clone(),
                options: row.options.clone(),
                comment: text(&row.comment),
                collation: taken(takes.collation, &row.collation),
                identity: (takes.identity && row.identity).then(|| Identity {
                    seed: text(&row.seed),
                    increment: text(&row.increment),
                    not_for_replication: row.not_for_replication,
                }),
                row_guid: takes.row_guid && row.row_guid,
                rule: match picked(&row.rule) {
                    rule if rule == NONE_BOUND || !self.features.rules => String::new(),
                    rule => rule,
                },
                bound_default: match picked(&row.bound_default) {
                    default if default == NONE_BOUND || !self.features.rules => String::new(),
                    default => default,
                },
                extended_properties: row.extended_properties.clone(),
            })
            .collect();
        let constraints = self
            .constraints
            .iter()
            .filter(|row| !text(&row.name).is_empty() || row.loaded.is_some())
            .map(|row| {
                if let Some(loaded) = &row.loaded {
                    return ConstraintDef {
                        comment: text(&row.comment),
                        ..loaded.clone()
                    };
                }
                let kind = Self::constraint_kind(row, cx);
                let foreign = kind == ConstraintKind::ForeignKey;
                // The default (first) choice is left out of the SQL.
                let option = |state: &Choice, default: Option<&&str>| {
                    let value = picked(state);
                    match default {
                        Some(default) if foreign && value != *default => value,
                        _ => String::new(),
                    }
                };
                let deferrable =
                    self.features.deferrable && row.deferrable && kind != ConstraintKind::Check;
                let keys: Vec<&KeyRow> = row
                    .keys
                    .iter()
                    .filter(|key| !text(&key.column).is_empty())
                    .collect();
                let tablespace = picked(&row.tablespace);
                ConstraintDef {
                    original: None,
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
                    check: text(&row.check),
                    tablespace: if tablespace == DEFAULT_TABLESPACE {
                        String::new()
                    } else {
                        tablespace
                    },
                    comment: text(&row.comment),
                    definition: String::new(),
                    on_delete: option(&row.on_delete, self.features.actions.first()),
                    on_update: option(&row.on_update, self.features.actions.first()),
                    match_type: option(&row.match_type, self.features.match_types.first()),
                    deferrable,
                    initially_deferred: deferrable && picked(&row.initially) == INITIALLY[1],
                    index_type: match picked(&row.index_type) {
                        default if default == DEFAULT_TABLESPACE => String::new(),
                        index_type => index_type,
                    },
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
            grants: self.permissions.read(cx).grants().to_vec(),
            elements: self
                .original
                .as_ref()
                .map(|def| def.elements.clone())
                .unwrap_or_default(),
            suffix: self
                .original
                .as_ref()
                .map(|def| def.suffix.clone())
                .unwrap_or_default(),
            lob_tablespace: self
                .original
                .as_ref()
                .map(|def| def.lob_tablespace.clone())
                .unwrap_or_default(),
            dependents: self
                .original
                .as_ref()
                .map(|def| def.dependents.clone())
                .unwrap_or_default(),
            options: self.options.values(cx),
        }
    }

    /// The statements Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let def = self.current(cx);
        if def.name.is_empty() {
            return Err("Required: Table name");
        }
        let quote = cx.global::<Options>().quote(self.dialect);
        let forms = self.dialect.forms();
        Ok(match &self.original {
            Some(original) => forms.alter_table(original, &def, quote),
            None => forms.create_table(&def, quote),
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
            let separator = cx.global::<Options>().separator(self.dialect);
            let sql = match self.statements(cx) {
                Err(missing) => format!("/* {missing} */"),
                Ok(statements) if statements.is_empty() => "/* No changes have been made */".into(),
                Ok(statements) => wds_catalog::script(&statements, &separator),
            };
            self.preview
                .update(cx, |preview, cx| preview.set_value(sql, window, cx));
        }
        cx.notify();
    }

    /// Table Properties shows the dependent objects and changes nothing.
    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General, Page::Constraints, Page::Storage];
        if self.read_only {
            pages.push(Page::Dependencies);
        }
        let forms = self.dialect.forms();
        if forms.has_comments() {
            pages.push(Page::Comments);
        }
        if !self.read_only {
            if !forms.privileges(Folder::Tables).is_empty() {
                pages.push(Page::Permissions);
            }
            pages.push(Page::PreviewSql);
        }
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
        let mut statements = statements;
        let schema = self.current(cx).schema;
        if let Some(prelude) = self.dialect.forms().prelude(&schema) {
            statements.insert(0, prelude);
        }
        let (server, database) = (self.server.clone(), self.database.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.execute_all(&server, &database, statements)
        }) else {
            return;
        };
        let db = self.database.clone();
        // SQL Server's Tables folder lists every schema.
        let lists_tables = move |node: &Node| matches!(node, Node::Folder { db: d, folder: wds_catalog::Folder::Tables, .. } if *d == db);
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
                            servers.reload_matching(&server, lists_tables, cx)
                        });
                        cx.emit(DocumentEvent::Done);
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let forms = self.dialect.forms();
        let takes = |row: &ColumnRow| forms.type_modifiers(&picked(&row.data_type, cx));
        let rows = self.columns.iter().enumerate().map(|(ix, row)| {
            vec![
                Cell::input(&row.name, ro, cx),
                Cell::select(&row.data_type, ro, cx),
                if takes(row).length {
                    Cell::input(&row.length, ro, cx)
                } else {
                    Cell::empty()
                },
                Cell::check(
                    ("nullable", ix),
                    row.nullable,
                    ro,
                    cx.listener(move |this, checked: &bool, _, cx| {
                        this.columns[ix].nullable = *checked;
                        cx.notify();
                    }),
                ),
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
        let selected_takes = selected.map(takes).unwrap_or_default();
        let selected_ix = self
            .columns_grid
            .read(cx)
            .selected_row()
            .filter(|ix| *ix < self.columns.len());
        // An IDENTITY is made with its column: a loaded one stays as it is.
        let identity_fixed = selected.is_some_and(|row| row.original.is_some());
        let identity_on = selected.is_some_and(|row| row.identity);
        // A column has a default constraint or a bound default, not both.
        let bound_default =
            selected.is_some_and(|row| picked(&row.bound_default, cx) != NONE_BOUND);
        let default_open = !identity_on && !bound_default;
        let value = |state: Option<&Entity<InputState>>, applies: bool, read_only: bool| match state
            .filter(|_| applies)
        {
            Some(state) => grid::input(state, ro || read_only, cx),
            None => div().into_any_element(),
        };
        let check = |id: &'static str,
                     applies: bool,
                     checked: fn(&ColumnRow) -> bool,
                     set: fn(&mut ColumnRow, bool),
                     read_only: bool| {
            match (selected_ix, selected) {
                (Some(ix), Some(row)) if applies => grid::check(
                    (id, ix),
                    checked(row),
                    ro || read_only,
                    cx.listener(move |this, checked: &bool, _, cx| {
                        set(&mut this.columns[ix], *checked);
                        cx.notify();
                    }),
                )
                .into_any_element(),
                _ => div().into_any_element(),
            }
        };
        let dimmed = |applies: bool| selected.is_some() && !applies;
        let features = &self.features;
        let mut general = Vec::new();
        // A value with a button that opens its dialog.
        let picker = |value: AnyElement,
                      id: &'static str,
                      tooltip: &'static str,
                      open: Option<ColumnDialog>| {
            match (selected_ix, open) {
                // Clear of the panel's scrollbar.
                (Some(ix), Some(open)) if !ro => h_flex()
                    .w_full()
                    .gap_1()
                    .pr_3()
                    .child(div().flex_1().min_w_0().child(value))
                    .child(
                        Button::new((id, ix))
                            .icon(AppIcon::Dots)
                            .xsmall()
                            .outline()
                            .tooltip(tooltip)
                            .on_click(
                                cx.listener(move |this, _, window, cx| open(this, ix, window, cx)),
                            ),
                    )
                    .into_any_element(),
                _ => value,
            }
        };
        if features.column_collation {
            let applies = selected_takes.collation;
            general.push(
                Property::new(
                    "Collation",
                    "The collation of a character column; empty for the database's.",
                    picker(
                        value(selected.map(|row| &row.collation), applies, false),
                        "pick-collation",
                        "Pick from the server's collations",
                        applies.then_some(Self::pick_collation),
                    ),
                )
                .disabled(dimmed(applies)),
            );
        }
        general.push(
            Property::new(
                "Default Value",
                "The value of the column in new rows that do not set it: an SQL \
                 expression, or the GENERATED clause of identity and generated columns.",
                value(selected.map(|row| &row.default), default_open, false),
            )
            .disabled(selected.is_some() && !default_open),
        );
        if features.rules {
            general.push(
                Property::new(
                    "Bound Default",
                    "A default made with CREATE DEFAULT and bound to the column itself; a \
                     default bound to the column's type applies without one.",
                    match selected {
                        Some(row) if !identity_on => grid::select(&row.bound_default, ro, cx),
                        _ => div().into_any_element(),
                    },
                )
                .disabled(identity_on),
            );
        }
        general.push(
            Property::new(
                "Precision",
                "The number of digits of numeric types, or of fractional seconds of \
                 time types.",
                value(
                    selected.map(|row| &row.precision),
                    selected_takes.precision,
                    false,
                ),
            )
            .disabled(dimmed(selected_takes.precision)),
        );
        general.push(
            Property::new(
                "Scale",
                "The number of digits after the decimal point of numeric types.",
                value(selected.map(|row| &row.scale), selected_takes.scale, false),
            )
            .disabled(dimmed(selected_takes.scale)),
        );
        if features.identity {
            let applies = selected_takes.identity;
            general.push(
                Property::new(
                    "Identity",
                    "The server numbers new rows in this column. Only a new column \
                     can be made one.",
                    check(
                        "identity",
                        applies,
                        |row| row.identity,
                        |row, on| row.identity = on,
                        identity_fixed,
                    ),
                )
                .disabled(dimmed(applies)),
            );
            general.push(
                Property::new(
                    "Identity Seed",
                    "The number of the first row; 1 when empty.",
                    value(selected.map(|row| &row.seed), identity_on, identity_fixed),
                )
                .disabled(dimmed(identity_on)),
            );
            general.push(
                Property::new(
                    "Identity Increment",
                    "What each new row adds to the last number; 1 when empty.",
                    value(
                        selected.map(|row| &row.increment),
                        identity_on,
                        identity_fixed,
                    ),
                )
                .disabled(dimmed(identity_on)),
            );
            general.push(
                Property::new(
                    "Not For Replication",
                    "Rows that replication adds keep their own numbers.",
                    check(
                        "not-for-replication",
                        identity_on,
                        |row| row.not_for_replication,
                        |row, on| row.not_for_replication = on,
                        false,
                    ),
                )
                .disabled(dimmed(identity_on)),
            );
        }
        if features.row_guid {
            let applies = selected_takes.row_guid;
            general.push(
                Property::new(
                    "Row GUID Column",
                    "The table's ROWGUIDCOL: the uniqueidentifier column that \
                     identifies its rows, as merge replication and FILESTREAM need.",
                    check(
                        "row-guid",
                        applies,
                        |row| row.row_guid,
                        |row, on| row.row_guid = on,
                        false,
                    ),
                )
                .disabled(dimmed(applies)),
            );
        }
        if features.rules {
            general.push(Property::new(
                "Rule Name",
                "A rule bound to the column itself, which its values must pass; a rule \
                 bound to the column's type applies without one.",
                match selected {
                    Some(row) => grid::select(&row.rule, ro, cx),
                    None => div().into_any_element(),
                },
            ));
        }
        if features.extended_properties {
            let summary = selected
                .map(|row| {
                    let names: Vec<&str> = row
                        .extended_properties
                        .iter()
                        .map(|(name, _)| name.as_str())
                        .collect();
                    grid::label(names.join(", ")).into_any_element()
                })
                .unwrap_or_else(|| div().into_any_element());
            general.push(Property::new(
                "Extended Properties",
                "The column's named values besides its comment, which is the \
                 MS_Description property.",
                picker(
                    summary,
                    "edit-properties",
                    "Edit the extended properties",
                    Some(Self::edit_extended_properties),
                ),
            ));
        }
        if self.dialect.forms().has_comments() {
            general.push(Property::new(
                "Comments",
                "The column's comment.",
                value(selected.map(|row| &row.comment), true, false),
            ));
        }
        if features.arrays {
            general.push(Property::new(
                "Array Dimension",
                "Empty for a single value, 1 for an array, 2 for an array of arrays.",
                value(selected.map(|row| &row.array_dimensions), true, false),
            ));
        }
        let properties = PropertyGrid::new("column-properties", &self.column_properties)
            .group("General", general);
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .when(self.dialect.has_schemas(), |form| {
                form.child(field(
                    "Schema:",
                    Select::new(&self.schema).disabled(!self.is_create()),
                ))
            })
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .child(columns.flex_1())
            .child(section("Column", cx))
            .child(properties.flex_none().h(px(340.)))
            .into_any_element()
    }

    fn render_constraints(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let slots = self.slots(cx);
        let rows = slots.iter().map(|slot| match *slot {
            Slot::NotNull(column) => {
                let row = &self.columns[column];
                vec![
                    Cell::input(&row.not_null, ro || row.was_not_null, cx),
                    Cell::text("Not Null"),
                    Cell::empty(),
                    Cell::empty(),
                    Cell::empty(),
                ]
            }
            Slot::Constraint(ix) => {
                let constraint = &self.constraints[ix];
                let fixed = ro || constraint.loaded.is_some();
                vec![
                    Cell::input(&constraint.name, fixed, cx),
                    match &constraint.loaded {
                        Some(loaded) => Cell::text(loaded.kind.label()),
                        None => Cell::select(&constraint.kind, ro, cx),
                    },
                    Cell::input(&constraint.ref_schema, fixed, cx),
                    Cell::input(&constraint.ref_table, fixed, cx),
                    Cell::input(&constraint.check, fixed, cx),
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

        let selected = self.selected_slot(cx);
        let key_rows: Vec<Vec<Cell>> = match selected {
            Some(Slot::NotNull(column)) => {
                let name = self.columns[column].name.read(cx).value().clone();
                vec![vec![
                    Cell::new(
                        h_flex()
                            .gap_1()
                            .pl_2()
                            .text_sm()
                            .child(Icon::new(AppIcon::Columns3).small())
                            .child(name.clone()),
                        name,
                    ),
                    Cell::empty(),
                ]]
            }
            Some(Slot::Constraint(ix)) => {
                let constraint = &self.constraints[ix];
                let fixed = ro || constraint.loaded.is_some();
                constraint
                    .keys
                    .iter()
                    .map(|key| {
                        vec![
                            Cell::input(&key.column, fixed, cx),
                            Cell::input(&key.referenced, fixed, cx),
                        ]
                    })
                    .collect()
            }
            None => Vec::new(),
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

        let mut details = PropertyGrid::new("constraint-properties", &self.constraint_properties);
        if let Some(Slot::Constraint(ix)) = selected {
            let constraint = &self.constraints[ix];
            let fixed = ro || constraint.loaded.is_some();
            let kind = Self::constraint_kind(constraint, cx);
            let mut behavior = Vec::new();
            if kind == ConstraintKind::ForeignKey {
                behavior.push(Property::new(
                    "On Delete",
                    "What happens to the rows that refer to a deleted row: NO ACTION (and \
                     RESTRICT) refuse the delete, CASCADE deletes them as well, SET NULL and \
                     SET DEFAULT change their key columns.",
                    grid::select(&constraint.on_delete, fixed, cx),
                ));
                behavior.push(Property::new(
                    "On Update",
                    "What happens to the rows that refer to a row whose key changes: NO \
                     ACTION and RESTRICT refuse the update, CASCADE changes their keys too, \
                     SET NULL and SET DEFAULT change their key columns.",
                    grid::select(&constraint.on_update, fixed, cx),
                ));
            }
            if self.features.deferrable && kind != ConstraintKind::Check {
                behavior.push(Property::new(
                    "Deferrable",
                    "A transaction can put off checking the constraint until it commits, \
                     with SET CONSTRAINTS.",
                    grid::check(
                        "deferrable",
                        constraint.deferrable,
                        fixed,
                        cx.listener(move |this, checked: &bool, _, cx| {
                            this.constraints[ix].deferrable = *checked;
                            cx.notify();
                        }),
                    ),
                ));
                behavior.push(Property::new(
                    "Initially",
                    "When a deferrable constraint is checked unless a transaction says \
                     otherwise: IMMEDIATE after each statement, DEFERRED at commit.",
                    grid::select(&constraint.initially, fixed || !constraint.deferrable, cx),
                ));
            }
            if kind == ConstraintKind::ForeignKey && !self.features.match_types.is_empty() {
                behavior.push(Property::new(
                    "Match",
                    "How a key with null columns is checked: SIMPLE accepts it when any of \
                     its columns is null, FULL only when all of them are.",
                    grid::select(&constraint.match_type, fixed, cx),
                ));
            }
            let keys = matches!(kind, ConstraintKind::PrimaryKey | ConstraintKind::Unique);
            if keys && !self.features.key_index_types.is_empty() {
                behavior.push(Property::new(
                    "Index",
                    "How the key's index is stored: a clustered one holds the table's rows in \
                     key order, one per table; a nonclustered one points to them.",
                    grid::select(&constraint.index_type, fixed, cx),
                ));
            }
            let mut general = Vec::new();
            if let Some(tablespace) = self.features.tablespace
                && self.features.key_tablespace
                && (keys || kind == ConstraintKind::Exclusion)
            {
                general.push(Property::new(
                    tablespace,
                    "Where the index that enforces the constraint is stored.",
                    grid::select(&constraint.tablespace, fixed, cx),
                ));
            }
            if self.features.constraint_comments {
                general.push(Property::new(
                    "Comment",
                    "The constraint's comment.",
                    grid::input(&constraint.comment, ro, cx),
                ));
            }
            if !behavior.is_empty() {
                details = details.group("Behavior", behavior);
            }
            if !general.is_empty() {
                details = details.group("General", general);
            }
        }
        v_flex()
            .size_full()
            .gap_2()
            .child(section("Constraint on Table", cx))
            .child(constraints.flex_1())
            .child(section("Constraint Definition", cx))
            .child(keys.flex_none().h(px(150.)))
            .child(section("Constraint Details", cx))
            .child(details.flex_none().h(px(210.)))
            .into_any_element()
    }

    fn render_storage(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let parameters = h_flex()
            .w_full()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(grid::input(&self.storage_parameters, ro, cx)),
            )
            .when(!ro, |row| {
                row.child(
                    Button::new("storage-parameters")
                        .icon(AppIcon::Dots)
                        .xsmall()
                        .outline()
                        .tooltip("Edit the parameters one by one")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.edit_storage_parameters(window, cx)
                        })),
                )
            });
        let features = &self.features;
        let mut general = Vec::new();
        if features.owner {
            general.push(Property::new(
                "Owner",
                "Who owns the table: the owner can alter and drop it and grant privileges on \
                 it.",
                grid::select(&self.owner, ro, cx),
            ));
        }
        if let Some(tablespace) = features.tablespace {
            general.push(Property::new(
                tablespace,
                "Where the table's data is stored; <DEFAULT> is the database's default. Moving \
                 an existing table copies all of its data and locks the table until it is done.",
                grid::select(
                    &self.tablespace,
                    ro || (!self.is_create() && !features.moves),
                    cx,
                ),
            ));
        }
        if features.storage_parameters {
            general.push(Property::new(
                "Storage Parameters",
                "How the table is stored and vacuumed, as name=value pairs separated by \
                 commas, such as fillfactor=70, autovacuum_enabled=false. The ... button lists \
                 every parameter with its meaning.",
                parameters,
            ));
        } else if !self.storage_parameters.read(cx).value().is_empty() {
            general.push(Property::new(
                "Table Options",
                "The table's options, as CREATE TABLE writes them after WITH. They are set \
                 when the table is created.",
                grid::input(&self.storage_parameters, true, cx),
            ));
        }
        let own = self.options.properties(
            ro,
            self.is_create(),
            |this: &mut Self| &mut this.options,
            cx,
        );
        let mut groups = object_options::merged(vec![("General", general)], own);
        if features.temporary {
            let temporary = Property::new(
                "Temporary",
                "Only the session that creates the table sees it, and the table is \
                     dropped when that session ends. It can be set only when the table is \
                     created.",
                grid::check(
                    "temporary",
                    self.temporary,
                    !self.is_create(),
                    cx.listener(|this, checked: &bool, _, cx| {
                        this.temporary = *checked;
                        cx.notify();
                    }),
                ),
            );
            // First of the options.
            match groups.iter_mut().find(|(title, _)| *title == "Options") {
                Some((_, options)) => options.insert(0, temporary),
                None => groups.push(("Options", vec![temporary])),
            }
        }
        groups
            .into_iter()
            .filter(|(_, properties)| !properties.is_empty())
            .fold(
                PropertyGrid::new("storage", &self.storage),
                |grid, (title, properties)| grid.group(title, properties),
            )
            .size_full()
            .into_any_element()
    }

    fn pick_collation(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sql) = self.dialect.forms().collations() else {
            return;
        };
        let input = self.columns[ix].collation.clone();
        let current = input.read(cx).value().to_string();
        let (server, database) = (self.server.clone(), self.database.clone());
        collation_dialog::open(
            self.servers.clone(),
            &server,
            &database,
            sql,
            &current,
            window,
            cx,
            move |picked, window, cx| {
                input.update(cx, |input, cx| input.set_value(picked, window, cx));
            },
        );
    }

    fn edit_extended_properties(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let properties = self.columns[ix].extended_properties.clone();
        properties_dialog::open(&properties, window, cx, move |properties, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(row) = this.columns.get_mut(ix) {
                    row.extended_properties = properties;
                }
                cx.notify();
            });
        });
    }

    fn edit_storage_parameters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.storage_parameters.read(cx).value().to_string();
        let input = self.storage_parameters.clone();
        storage_dialog::open(&current, window, cx, move |text, window, cx| {
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        });
    }

    fn render_comments(&self) -> AnyElement {
        v_flex()
            .size_full()
            .gap_1()
            .child(div().text_sm().child("Table Comments"))
            .child(Editor::new(&self.comment).readonly(self.read_only).flex_1())
            .into_any_element()
    }

    /// The selected grantee's privileges on the table's columns, in a new tab.
    fn open_column_permissions(
        &mut self,
        grantee: &str,
        user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(original) = &self.original else {
            return;
        };
        let target = Target {
            dialect: self.dialect,
            server: self.server.clone(),
            database: self.database.clone(),
            schema: original.schema.clone(),
            table: original.name.clone(),
            columns: original.columns.iter().map(|c| c.name.clone()).collect(),
            grantee: grantee.to_owned(),
            user,
        };
        permissions::open(
            self.servers.clone(),
            self.work_area.clone(),
            target,
            window,
            cx,
        );
    }

    fn render_dependencies(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.dependencies.iter().map(|(kind, schema, name)| {
            vec![
                Cell::new(Icon::new(item_icon(*kind)).small(), kind.label()),
                Cell::text(self.database.clone()),
                Cell::text(schema.clone()),
                Cell::text(name.clone()),
                Cell::text(kind.label()),
            ]
        });
        let (schema, table) = self
            .original
            .as_ref()
            .map(|def| (def.schema.as_str(), def.name.as_str()))
            .unwrap_or_default();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("Objects that depend on {schema}.{table}")),
            )
            .child(
                EditGrid::new("dependencies", &self.dependencies_grid)
                    .column("", 28.)
                    .column("Database", 140.)
                    .column("Schema", 140.)
                    .column("Object", 280.)
                    .column("Object Type", 140.)
                    .rows(rows)
                    .flex_1(),
            )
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

impl EventEmitter<DocumentEvent> for TableForm {}

impl Focusable for TableForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for TableForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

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
            Page::Dependencies => self.render_dependencies(cx),
            Page::Comments => self.render_comments(),
            Page::Permissions => self.permissions.clone().into_any_element(),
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

pub(crate) fn input(value: &str, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let value = value.to_owned();
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}

/// A dropdown with `current` selected, added when missing.
/// A seed or increment, with 1 as its hint.
fn identity_input(value: Option<&String>, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    let value = value.cloned().unwrap_or_default();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("1")
            .default_value(value)
    })
}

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

pub(crate) fn picked(state: &Choice, cx: &App) -> String {
    state
        .read(cx)
        .selected_value()
        .map(|value| value.to_string())
        .unwrap_or_default()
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

/// Reads the dropdowns' choices and, to alter or show, the table; then
/// opens the form.
#[allow(clippy::too_many_arguments)]
pub fn open(
    server: ServerId,
    db: String,
    schema: String,
    table: Option<String>,
    read_only: bool,
    servers: &Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(dialect) =
        crate::servers::dialect(servers.read(cx).server_type(&server).unwrap_or_default())
    else {
        return;
    };
    let forms = dialect.forms();
    let mut queries = forms.table_lists(&schema);
    let lists_len = queries.len();
    let mut reads_len = 0;
    if let Some(name) = &table {
        let reads = forms.table_reads(&schema, name);
        reads_len = reads.len();
        queries.extend(reads);
        if read_only {
            let dependents = dialect.catalog().referenced_by();
            queries.push((dependents, vec![schema.clone(), name.clone()]));
        }
    }
    let done = servers.update(cx, |servers, _| servers.query_all(&server, &db, queries));
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error("Table", err).show(window, cx),
                };
                let text = |row: &wds_catalog::Row, ix: usize| {
                    row.get(ix).cloned().flatten().unwrap_or_default()
                };
                let names = |rows: &[wds_catalog::Row]| -> Vec<SharedString> {
                    rows.iter().map(|row| text(row, 0).into()).collect()
                };
                // `schema.name` of (schema, name) rows, quoted where needed.
                let qualified = |rows: Option<&Vec<wds_catalog::Row>>| -> Vec<SharedString> {
                    let quote = wds_catalog::Quote::Needed;
                    let name = |row, ix| dialect.name(&text(row, ix), quote);
                    rows.map(|rows| {
                        rows.iter()
                            .map(|row| format!("{}.{}", name(row, 0), name(row, 1)).into())
                            .collect()
                    })
                    .unwrap_or_default()
                };
                let lists = Lists {
                    schemas: names(&rows[0]),
                    tablespaces: names(&rows[1]),
                    roles: rows[2]
                        .iter()
                        .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                        .collect(),
                    data_types: names(&rows[3]),
                    named_not_null: rows[4].first().is_some_and(|row| text(row, 0) == "1"),
                    rules: qualified(rows[..lists_len].get(5)),
                    bound_defaults: qualified(rows[..lists_len].get(6)),
                };
                let reads = &rows[lists_len..lists_len + reads_len];
                let original = table.map(|name| forms.table_def(&schema, &name, reads));
                let dependents = rows
                    .get(lists_len + reads_len)
                    .map_or(&[][..], Vec::as_slice);
                let form = cx.new(|cx| {
                    TableForm::new(
                        servers,
                        work_area.clone(),
                        dialect,
                        server,
                        db,
                        schema,
                        original,
                        lists,
                        read_only,
                        window,
                        cx,
                    )
                    .with_dependencies(dependents)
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
    let TreeTarget {
        server,
        node:
            Node::Object {
                db,
                schema,
                folder: Folder::Tables,
                name,
                ..
            },
        ..
    } = target
    else {
        return;
    };
    let servers = servers.downgrade();
    let question = format!("Are you sure you want to DROP the table {schema}.{name}?");
    Message::question("Drop Table", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect.forms().drop_table(&schema, &name, quote);
        let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql)) else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => {
                        let _ = servers.update(cx, |servers, cx| {
                            servers.reload_matching(
                                &server,
                                move |node| lists_table_objects(node, &db),
                                cx,
                            )
                        });
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}

/// The constraint the tree's row is: (server, database, schema, table,
/// name).
pub fn constraint_of(target: TreeTarget) -> Option<(ServerId, String, String, String, String)> {
    let TreeTarget { server, node, .. } = target;
    match node {
        Node::Item {
            db,
            schema,
            table,
            kind: Kind::Constraint,
            name,
            ..
        }
        | Node::Object {
            db,
            schema,
            folder: Folder::Constraints,
            name,
            table,
        } if !table.is_empty() => Some((server, db, schema, table, name)),
        _ => None,
    }
}

pub fn drop_constraint(
    target: TreeTarget,
    servers: &Entity<Connections>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some((server, db, schema, table, name)) = constraint_of(target) else {
        return;
    };
    let Some(dialect) =
        crate::servers::dialect(servers.read(cx).server_type(&server).unwrap_or_default())
    else {
        return;
    };
    let servers = servers.downgrade();
    let question =
        format!("Are you sure you want to DROP the constraint {name} of {schema}.{table}?");
    Message::question("Drop Constraint", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect
            .forms()
            .drop_constraint(&schema, &table, &name, quote);
        let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql)) else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => {
                        let _ = servers.update(cx, |servers, cx| {
                            servers.reload_matching(
                                &server,
                                move |node| lists_constraints(node, &db, &schema, &table),
                                cx,
                            )
                        });
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}

/// Whether `node` lists tables of `db`, or what goes with a dropped one:
/// its constraints, indexes, triggers and rules, and what it referenced.
/// SQL Server's folders list every schema.
fn lists_table_objects(node: &Node, db: &str) -> bool {
    match node {
        Node::Folder {
            db: d,
            folder:
                Folder::Tables
                | Folder::Constraints
                | Folder::Indexes
                | Folder::Triggers
                | Folder::Rules,
            ..
        }
        | Node::ReferencedBy { db: d, .. } => d == db,
        _ => false,
    }
}

/// Whether `node` lists the constraints of `table`, or what dropping one
/// changes: its index, its column's NOT NULL.
fn lists_constraints(node: &Node, db: &str, schema: &str, table: &str) -> bool {
    match node {
        Node::Folder {
            db: d,
            folder: Folder::Constraints | Folder::Indexes,
            ..
        } => d == db,
        Node::TablePart {
            db: d,
            schema: s,
            table: t,
            ..
        }
        | Node::ReferencedBy {
            db: d,
            schema: s,
            table: t,
        } => d == db && s == schema && t == table,
        _ => false,
    }
}
