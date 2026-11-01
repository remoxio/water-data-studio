//! Create Index, Alter Index and Index Properties.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, IndexPath, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::index::{IndexColumn, IndexDef};
use wds_catalog::{Dialect, Folder, Kind, Node, Row, TablePart};

use crate::connections::Connections;
use crate::grid::{self, Cell, EditGrid, GridState, section};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::object_options::{self, ObjectOptions};
use crate::options::Options;
use crate::property_grid::{Property, PropertyGrid, PropertyGridState};
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, input};
use crate::tree_menu::Target;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

const DEFAULT_TABLESPACE: &str = "<DEFAULT>";
const ASCENDING: &str = "ASCENDING";
const DESCENDING: &str = "DESCENDING";

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Create,
    Alter,
    /// Alter, read only.
    Properties,
}

/// Choices for the form's dropdowns, read from the server.
pub struct Lists {
    pub schemas: Vec<SharedString>,
    /// The tables of the index's schema.
    pub tables: Vec<SharedString>,
    pub tablespaces: Vec<SharedString>,
    pub methods: Vec<SharedString>,
    pub default_tablespace: String,
}

/// Whether `node` lists indexes of `schema`, so it changes with them.
/// Folders are matched by database: SQL Server's list every schema.
pub fn lists_indexes(node: &Node, db: &str, schema: &str) -> bool {
    match node {
        Node::Folder {
            db: d,
            folder: Folder::Indexes,
            ..
        } => d == db,
        Node::TablePart {
            db: d,
            schema: s,
            part: TablePart::Indexes,
            ..
        }
        | Node::ReferencedBy {
            db: d, schema: s, ..
        } => d == db && s == schema,
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Options,
    IncludeColumns,
    Comments,
    PreviewSql,
}

impl Page {
    const ALL: [Page; 5] = [
        Page::General,
        Page::Options,
        Page::IncludeColumns,
        Page::Comments,
        Page::PreviewSql,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Options => "Options",
            Page::IncludeColumns => "Include Columns",
            Page::Comments => "Comments",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::ListTree,
            Page::Options => AppIcon::SlidersHorizontal,
            Page::IncludeColumns => AppIcon::Columns3,
            Page::Comments => AppIcon::ScrollText,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

/// A row of Indexed Columns: every column of the table to create an index,
/// else the index's own.
struct KeyRow {
    name: SharedString,
    expression: bool,
    data_type: SharedString,
    /// Its place in the index; none when it is not indexed.
    sequence: Option<usize>,
    order: Choice,
}

pub struct IndexForm {
    servers: WeakEntity<Connections>,
    dialect: Dialect,
    server: ServerId,
    database: String,
    mode: Mode,
    /// The loaded index, unless creating one.
    original: Option<IndexDef>,
    lists: Lists,
    page: Page,
    database_field: Entity<InputState>,
    /// Follows the table's schema: an index is in its table's schema.
    schema: Choice,
    name: Entity<InputState>,
    table_schema: Choice,
    table: Choice,
    /// (name, data type) of the table's columns.
    table_columns: Vec<(SharedString, SharedString)>,
    /// Which table's columns are being read.
    columns_generation: u64,
    keys: Vec<KeyRow>,
    keys_grid: Entity<GridState>,
    /// The table's columns, and whether they are INCLUDE columns.
    include: Vec<(SharedString, bool)>,
    include_grid: Entity<GridState>,
    options: Entity<PropertyGridState>,
    /// The dialect's own, on the Options page.
    own_options: ObjectOptions,
    unique: bool,
    method: Choice,
    tablespace: Choice,
    predicate: Entity<InputState>,
    comment: Entity<EditorState>,
    preview: Entity<EditorState>,
    running: bool,
    _subscriptions: Vec<Subscription>,
}

impl IndexForm {
    /// `original` is the index to alter or show, `None` to create one on
    /// `table` of `schema`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        servers: WeakEntity<Connections>,
        dialect: Dialect,
        server: ServerId,
        database: String,
        schema: String,
        table: String,
        mode: Mode,
        original: Option<IndexDef>,
        lists: Lists,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_else(|| IndexDef {
            schema,
            table,
            method: dialect.forms().index_features().default_method.into(),
            ..Default::default()
        });
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(def.name.clone())
                .placeholder("<NEW_INDEX_NAME>")
        });
        let mut tablespaces = vec![SharedString::from(DEFAULT_TABLESPACE)];
        tablespaces.extend(lists.tablespaces.iter().cloned());
        let tablespace = if def.tablespace.is_empty() {
            DEFAULT_TABLESPACE
        } else {
            &def.tablespace
        };
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(dialect), cx);
            editor
        });
        let own_options = ObjectOptions::new(
            dialect.forms().index_options(),
            &def.options,
            &lists.tablespaces,
            window,
            cx,
        );
        let mut this = Self {
            servers,
            dialect,
            server,
            database_field: input(&database, window, cx),
            database,
            mode,
            page: Page::General,
            schema: choice(&lists.schemas, &def.schema, window, cx),
            name,
            table_schema: choice(&lists.schemas, &def.schema, window, cx),
            table: choice(&lists.tables, &def.table, window, cx),
            table_columns: Vec::new(),
            columns_generation: 0,
            keys: Vec::new(),
            keys_grid: cx.new(GridState::new),
            include: Vec::new(),
            include_grid: cx.new(GridState::new),
            options: cx.new(|_| PropertyGridState::new(true)),
            own_options,
            unique: def.unique,
            method: choice(&lists.methods, &def.method, window, cx),
            tablespace: choice(&tablespaces, tablespace, window, cx),
            predicate: input(&def.predicate, window, cx),
            comment: cx.new(|cx| EditorState::new(window, cx).default_value(def.comment.clone())),
            preview,
            running: false,
            original,
            lists,
            _subscriptions: Vec::new(),
        };
        this._subscriptions = vec![
            cx.subscribe_in(
                &this.table_schema,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.load_tables(window, cx)
                },
            ),
            cx.subscribe_in(
                &this.table,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.load_columns(window, cx)
                },
            ),
        ];
        this.load_columns(window, cx);
        this
    }

    fn is_create(&self) -> bool {
        self.mode == Mode::Create
    }

    fn picked(state: &Choice, cx: &App) -> String {
        state
            .read(cx)
            .selected_value()
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    /// Reads the tables of the picked schema, then the first one's columns.
    fn load_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let schema = Self::picked(&self.table_schema, cx);
        self.schema.update(cx, |select, cx| {
            select.set_selected_value(&SharedString::from(schema.clone()), window, cx)
        });
        let queries = vec![(self.dialect.forms().index_tables(), vec![schema])];
        self.query(queries, window, cx, |this, rows, window, cx| {
            let tables: Vec<SharedString> = rows[0].iter().map(|row| text(row, 0).into()).collect();
            let first = (!tables.is_empty()).then(|| IndexPath::new(0));
            this.table.update(cx, |select, cx| {
                select.set_items(tables, window, cx);
                select.set_selected_index(first, window, cx);
            });
            this.load_columns(window, cx);
        });
    }

    /// Reads the picked table's columns into the grids.
    fn load_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.columns_generation += 1;
        let generation = self.columns_generation;
        let (schema, table) = (
            Self::picked(&self.table_schema, cx),
            Self::picked(&self.table, cx),
        );
        if table.is_empty() {
            return self.set_columns(Vec::new(), window, cx);
        }
        let queries = vec![(self.dialect.forms().table_columns(), vec![schema, table])];
        self.query(queries, window, cx, move |this, rows, window, cx| {
            if this.columns_generation == generation {
                let columns = rows[0]
                    .iter()
                    .map(|row| (text(row, 0).into(), text(row, 1).into()))
                    .collect();
                this.set_columns(columns, window, cx);
            }
        });
    }

    fn query(
        &mut self,
        queries: Vec<(&'static str, Vec<String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Vec<Vec<Row>>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (server, database) = (self.server.clone(), self.database.clone());
        let Ok(rows) = self.servers.update(cx, |servers, _| {
            servers.query_all(&server, &database, queries)
        }) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = rows.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(rows) => done(this, rows, window, cx),
                Err(err) => Message::error(this.title(cx), err).show(window, cx),
            });
        })
        .detach();
    }

    /// Creating, every column can be indexed; else the index's own are shown.
    fn set_columns(
        &mut self,
        columns: Vec<(SharedString, SharedString)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let data_type = |name: &str| {
            columns
                .iter()
                .find(|(column, _)| column.as_ref() == name)
                .map(|(_, data_type)| data_type.clone())
                .unwrap_or_default()
        };
        let keys: Vec<(IndexColumn, Option<usize>)> = match &self.original {
            Some(original) if !self.is_create() => original
                .columns
                .iter()
                .enumerate()
                .map(|(ix, column)| (column.clone(), Some(ix + 1)))
                .collect(),
            _ => columns
                .iter()
                .map(|(name, _)| {
                    let column = IndexColumn {
                        name: name.to_string(),
                        ..Default::default()
                    };
                    (column, None)
                })
                .collect(),
        };
        let orders = [
            SharedString::from(ASCENDING),
            SharedString::from(DESCENDING),
        ];
        self.keys = keys
            .into_iter()
            .map(|(column, sequence)| KeyRow {
                data_type: if column.expression {
                    SharedString::default()
                } else {
                    data_type(&column.name)
                },
                name: column.name.into(),
                expression: column.expression,
                sequence,
                order: choice(
                    &orders,
                    if column.descending {
                        DESCENDING
                    } else {
                        ASCENDING
                    },
                    window,
                    cx,
                ),
            })
            .collect();
        let included = |name: &str| {
            self.original
                .as_ref()
                .is_some_and(|def| def.include.iter().any(|column| column == name))
        };
        self.include = columns
            .iter()
            .map(|(name, _)| (name.clone(), included(name)))
            .collect();
        self.table_columns = columns;
        self.keys_grid.update(cx, |grid, cx| grid.clear(cx));
        self.include_grid.update(cx, |grid, cx| grid.clear(cx));
        cx.notify();
    }

    /// The definition the form shows now; `Err` when it is incomplete.
    fn current(&self, cx: &App) -> Result<IndexDef, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let name = text(&self.name);
        if name.is_empty() {
            return Err("Required: Index name".into());
        }
        let table = Self::picked(&self.table, cx);
        if table.is_empty() {
            return Err("Required: Table".into());
        }
        let columns = match &self.original {
            Some(original) if !self.is_create() => original.columns.clone(),
            _ => {
                let mut numbered: Vec<_> = self
                    .keys
                    .iter()
                    .filter_map(|row| Some((row.sequence?, row)))
                    .collect();
                numbered.sort_by_key(|(sequence, _)| *sequence);
                numbered
                    .into_iter()
                    .map(|(_, row)| IndexColumn {
                        name: row.name.to_string(),
                        expression: row.expression,
                        descending: Self::picked(&row.order, cx) == DESCENDING,
                    })
                    .collect()
            }
        };
        if columns.is_empty() {
            return Err("Required: a column to index; click its Sequence".into());
        }
        let tablespace = Self::picked(&self.tablespace, cx);
        let original = self.original.clone().unwrap_or_default();
        Ok(IndexDef {
            schema: Self::picked(&self.table_schema, cx),
            name,
            table,
            unique: self.unique,
            method: Self::picked(&self.method, cx),
            columns,
            include: self
                .include
                .iter()
                .filter(|(_, included)| *included)
                .map(|(name, _)| name.to_string())
                .collect(),
            tablespace: if tablespace == DEFAULT_TABLESPACE {
                String::new()
            } else {
                tablespace
            },
            predicate: text(&self.predicate),
            comment: self.comment.read(cx).value().trim().to_owned(),
            options: self.own_options.values(cx),
            ..original
        })
    }

    /// What Create or Alter runs.
    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let def = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.dialect);
        let forms = self.dialect.forms();
        Ok(match (&self.original, self.mode) {
            (Some(original), Mode::Alter) => {
                forms.alter_index(original, &def, &self.lists.default_tablespace, quote)
            }
            _ => forms.create_index(&def, quote),
        })
    }

    /// Index Properties changes nothing, so it has no Preview SQL.
    /// Include Columns and Comments where the dialect has them.
    fn pages(&self) -> Vec<Page> {
        let features = self.dialect.forms().index_features();
        Page::ALL
            .into_iter()
            .filter(|page| self.mode != Mode::Properties || *page != Page::PreviewSql)
            .filter(|page| *page != Page::IncludeColumns || features.include)
            .filter(|page| *page != Page::Comments || features.comment)
            .collect()
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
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

    /// Runs the statements in one transaction; on success the tab closes and
    /// the tree lists the indexes again.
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
        let (server, database) = (self.server.clone(), self.database.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.execute_all(&server, &database, statements)
        }) else {
            return;
        };
        let schema = Self::picked(&self.table_schema, cx);
        self.running = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = false;
                match result {
                    Ok(()) => {
                        let (server, database) = (this.server.clone(), this.database.clone());
                        let _ = this.servers.update(cx, |servers, cx| {
                            servers.reload_matching(
                                &server,
                                move |node| lists_indexes(node, &database, &schema),
                                cx,
                            )
                        });
                        cx.emit(DocumentEvent::Done);
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A click numbers the column next; another takes it out, and the
    /// columns after it move up.
    fn toggle_sequence(&mut self, ix: usize, cx: &mut Context<Self>) {
        match self.keys[ix].sequence.take() {
            Some(removed) => {
                for row in &mut self.keys {
                    if let Some(sequence) = row.sequence.as_mut().filter(|s| **s > removed) {
                        *sequence -= 1;
                    }
                }
            }
            None => {
                let next = self.keys.iter().filter_map(|row| row.sequence).max();
                self.keys[ix].sequence = Some(next.unwrap_or(0) + 1);
            }
        }
        cx.notify();
    }

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let create = self.is_create();
        let rows = self.keys.iter().enumerate().map(|(ix, row)| {
            let number = row.sequence.map(|s| s.to_string()).unwrap_or_default();
            let sequence = h_flex()
                .id(("sequence", ix))
                .size_full()
                .justify_center()
                .text_sm()
                .child(number.clone())
                .when(create, |cell| {
                    cell.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_sequence(ix, cx)))
                });
            vec![
                Cell::text(row.name.clone()),
                Cell::text(row.data_type.clone()),
                Cell::new(sequence, number),
                Cell::select(&row.order, !create, cx),
            ]
        });
        let keys = EditGrid::new("indexed-columns", &self.keys_grid)
            .column("Column Name", 200.)
            .column("Data Type", 180.)
            .column("Sequence", 90.)
            .column("Order", 130.)
            .rows(rows);
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .when(self.dialect.has_schemas(), |form| {
                form.child(field("Schema:", Select::new(&self.schema).disabled(true)))
            })
            .child(field(
                "Name:",
                Input::new(&self.name).disabled(self.mode == Mode::Properties),
            ))
            .child(section("Index on Table", cx))
            .when(self.dialect.has_schemas(), |form| {
                form.child(field(
                    "Schema:",
                    Select::new(&self.table_schema).disabled(!create),
                ))
            })
            .child(field("Table:", Select::new(&self.table).disabled(!create)))
            .child(section("Indexed Columns", cx))
            .child(keys.flex_1())
            .into_any_element()
    }

    fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let create = self.is_create();
        let features = self.dialect.forms().index_features();
        let general: Vec<Property> = [Property::new(
            "Unique",
            "No two rows may have the same values in the indexed columns.",
            grid::check(
                "unique",
                self.unique,
                !create,
                cx.listener(|this, checked: &bool, _, cx| {
                    this.unique = *checked;
                    cx.notify();
                }),
            ),
        )]
        .into_iter()
        // Where indexes are of one kind, none is chosen.
        .chain((!features.method.is_empty()).then(|| {
            Property::new(
                features.method,
                features.method_hint,
                grid::select(&self.method, !create, cx),
            )
        }))
        .chain(features.tablespace.map(|tablespace| {
            Property::new(
                tablespace,
                "Where the index is stored.",
                grid::select(&self.tablespace, self.mode == Mode::Properties, cx),
            )
        }))
        .chain(features.predicate.then(|| {
            Property::new(
                "Where",
                "A partial index's condition: only the rows that meet it are indexed.",
                grid::input(&self.predicate, !create, cx),
            )
        }))
        .collect();
        let own = self.own_options.properties(
            self.mode == Mode::Properties,
            create,
            |this: &mut Self| &mut this.own_options,
            cx,
        );
        object_options::merged(vec![("General", general)], own)
            .into_iter()
            .fold(
                PropertyGrid::new("index-options", &self.options),
                |grid, (title, properties)| grid.group(title, properties),
            )
            .size_full()
            .into_any_element()
    }

    fn render_include(&self, cx: &mut Context<Self>) -> AnyElement {
        let create = self.is_create();
        let rows = self
            .include
            .iter()
            .enumerate()
            .map(|(ix, (name, included))| {
                vec![
                    Cell::text(name.clone()),
                    Cell::check(
                        ("include", ix),
                        *included,
                        !create,
                        cx.listener(move |this, checked: &bool, _, cx| {
                            this.include[ix].1 = *checked;
                            cx.notify();
                        }),
                    ),
                ]
            });
        v_flex()
            .size_full()
            .gap_2()
            .child(section("Include Columns", cx))
            .child(
                EditGrid::new("include-columns", &self.include_grid)
                    .column("Column Name", 200.)
                    .column("Include", 80.)
                    .rows(rows)
                    .flex_1(),
            )
            .into_any_element()
    }

    fn render_comments(&self) -> AnyElement {
        v_flex()
            .size_full()
            .gap_1()
            .child(div().text_sm().child("Index Comments"))
            .child(
                Editor::new(&self.comment)
                    .readonly(self.mode == Mode::Properties)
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

fn text(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

impl EventEmitter<DocumentEvent> for IndexForm {}

impl Focusable for IndexForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for IndexForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn title(&self, _: &App) -> SharedString {
        let name = self.original.as_ref().map_or("", |def| def.name.as_str());
        match self.mode {
            Mode::Create => "Create: Index".into(),
            Mode::Alter => format!("Alter: Index: {name}").into(),
            Mode::Properties => format!("Properties: Index: {name}").into(),
        }
    }

    fn has_changes(&self, cx: &App) -> bool {
        match self.mode {
            Mode::Create => {
                !self.name.read(cx).value().trim().is_empty()
                    || self.keys.iter().any(|row| row.sequence.is_some())
            }
            Mode::Alter => self
                .statements(cx)
                .map_or(true, |statements| !statements.is_empty()),
            Mode::Properties => false,
        }
    }
}

impl Render for IndexForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(cx),
            Page::Options => self.render_options(cx),
            Page::IncludeColumns => self.render_include(cx),
            Page::Comments => self.render_comments(),
            Page::PreviewSql => self.render_preview(),
        };
        let action = match self.mode {
            Mode::Create => Some("Create"),
            Mode::Alter => Some("Alter"),
            Mode::Properties => None,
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
                        TabBar::new("index-pages")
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
                    .when_some(action, |bar, action| {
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

/// An index, or where to create one.
pub struct IndexTarget {
    pub server: ServerId,
    pub db: String,
    pub schema: String,
    /// Known when the index is listed under its table.
    pub table: Option<String>,
    pub index: Option<String>,
}

impl IndexTarget {
    /// The index the tree's row is, or where it would create one.
    pub fn of(target: Target) -> Option<Self> {
        let Target { server, node, .. } = target;
        let (db, schema, table, index) = match node {
            Node::Item {
                db,
                schema,
                table,
                kind: Kind::Index,
                name,
                ..
            } => (db, schema, Some(table), Some(name)),
            Node::Object {
                db,
                schema,
                folder: Folder::Indexes,
                name,
                table,
            } => (
                db,
                schema,
                Some(table).filter(|t| !t.is_empty()),
                Some(name),
            ),
            Node::Folder {
                db,
                schema,
                folder: Folder::Indexes,
            } => (db, schema, None, None),
            Node::TablePart {
                db,
                schema,
                table,
                part: TablePart::Indexes,
            } => (db, schema, Some(table), None),
            _ => return None,
        };
        Some(Self {
            server,
            db,
            schema,
            table,
            index,
        })
    }
}

/// Reads the dropdowns' choices and the index, then opens the form. A new
/// index is on the selected one's table, else on the schema's first.
pub fn open(
    target: IndexTarget,
    mode: Mode,
    servers: &Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let IndexTarget {
        server,
        db,
        schema,
        table: table_name,
        index,
    } = target;
    let Some(dialect) =
        crate::servers::dialect(servers.read(cx).server_type(&server).unwrap_or_default())
    else {
        return;
    };
    let forms = dialect.forms();
    let mut queries = forms.index_lists(&schema);
    if let Some(name) = &index {
        let table = table_name.clone().unwrap_or_default();
        queries.extend(forms.index_reads(&schema, &table, name));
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
                    Err(err) => return Message::error("Index", err).show(window, cx),
                };
                let text = |row: &wds_catalog::Row, ix: usize| {
                    row.get(ix).cloned().flatten().unwrap_or_default()
                };
                let names = |rows: &[wds_catalog::Row]| -> Vec<SharedString> {
                    rows.iter().map(|row| text(row, 0).into()).collect()
                };
                let original = match &index {
                    Some(name) => {
                        let table = table_name.clone().unwrap_or_default();
                        forms.index_def(&schema, &table, name, &rows[5..])
                    }
                    None => None,
                };
                if original.is_none() && mode != Mode::Create {
                    let name = index.unwrap_or_default();
                    let text = format!("The index {schema}.{name} no longer exists.");
                    return Message::error("Index", text).show(window, cx);
                }
                let lists = Lists {
                    schemas: names(&rows[0]),
                    tables: names(&rows[1]),
                    tablespaces: names(&rows[2]),
                    methods: names(&rows[3]),
                    default_tablespace: rows[4].first().map(|row| text(row, 0)).unwrap_or_default(),
                };
                let table = table_name
                    .or_else(|| original.as_ref().map(|def| def.table.clone()))
                    .or_else(|| lists.tables.first().map(ToString::to_string))
                    .unwrap_or_default();
                let original = original.filter(|_| mode != Mode::Create);
                let form = cx.new(|cx| {
                    IndexForm::new(
                        servers, dialect, server, db, schema, table, mode, original, lists, window,
                        cx,
                    )
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(target: IndexTarget, servers: &Entity<Connections>, window: &mut Window, cx: &mut App) {
    let IndexTarget {
        server,
        db,
        schema,
        table,
        index: Some(name),
    } = target
    else {
        return;
    };
    let Some(dialect) =
        crate::servers::dialect(servers.read(cx).server_type(&server).unwrap_or_default())
    else {
        return;
    };
    let servers = servers.downgrade();
    let question = format!("Are you sure you want to DROP the index {schema}.{name}?");
    Message::question("Drop Index", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(dialect);
        let table = table.clone().unwrap_or_default();
        let sql = dialect.forms().drop_index(&schema, &table, &name, quote);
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
                                move |node| lists_indexes(node, &db, &schema),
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
