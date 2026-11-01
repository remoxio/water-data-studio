//! Create, Alter and Properties of views and materialized views.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::ViewDef;
use wds_catalog::{Dialect, Folder, Kind, Node, Row};

use crate::connections::Connections;
use crate::grid::{Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::permissions::GrantsEditor;
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::servers_panel::item_icon;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, input};
use crate::tree_menu::Target;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    ExtendedProperties,
    Comments,
    Permissions,
    Dependencies,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::ExtendedProperties => "Extended Properties",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::Dependencies => "Dependencies",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::Eye,
            Page::ExtendedProperties => AppIcon::ListTree,
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
            Page::Dependencies => AppIcon::BinaryTree,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

/// (kind, schema, name) of a dependency.
type Dependency = (Kind, String, String);

pub struct ViewForm {
    servers: WeakEntity<Connections>,
    dialect: Dialect,
    server: ServerId,
    database: String,
    materialized: bool,
    /// The loaded view, for Alter.
    original: Option<ViewDef>,
    database_field: Entity<InputState>,
    schema: Choice,
    name: Entity<InputState>,
    source: Entity<EditorState>,
    comment: Entity<EditorState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    /// (name, value) of the extended properties, where the server has them.
    properties: Vec<(Entity<InputState>, Entity<InputState>)>,
    properties_grid: Entity<GridState>,
    /// Properties: the loaded view, read only, with what depends on it and
    /// what it depends on.
    read_only: bool,
    referenced_by: Vec<Dependency>,
    depends_on: Vec<Dependency>,
    dependency_grids: [Entity<GridState>; 2],
    preview: Entity<EditorState>,
    page: Page,
    running: bool,
}

impl ViewForm {
    /// A new view in `schema`, one of `schemas`.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        servers: WeakEntity<Connections>,
        dialect: Dialect,
        server: ServerId,
        database: String,
        schema: &str,
        schemas: Vec<SharedString>,
        materialized: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = if materialized {
            "<NEW_MATERIALIZED_VIEW_NAME>"
        } else {
            "<NEW_VIEW_NAME>"
        };
        Self {
            database_field: input(&database, window, cx),
            schema: choice(&schemas, schema, window, cx),
            name: cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)),
            source: sql_editor(dialect.forms().new_view_source(), dialect, window, cx),
            comment: cx.new(|cx| EditorState::new(window, cx)),
            permissions: None,
            properties: Vec::new(),
            properties_grid: cx.new(GridState::new),
            read_only: false,
            referenced_by: Vec::new(),
            depends_on: Vec::new(),
            dependency_grids: [cx.new(GridState::new), cx.new(GridState::new)],
            preview: sql_editor("", dialect, window, cx),
            servers,
            dialect,
            server,
            database,
            materialized,
            original: None,
            page: Page::General,
            running: false,
        }
    }

    /// `original` to alter, or to show `read_only`; `roles` are names with
    /// whether they log in.
    #[allow(clippy::too_many_arguments)]
    pub fn alter(
        servers: WeakEntity<Connections>,
        dialect: Dialect,
        server: ServerId,
        database: String,
        original: ViewDef,
        roles: Vec<(SharedString, bool)>,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grants = original.grants.clone();
        let properties = original
            .extended_properties
            .iter()
            .map(|(name, value)| property_row(name, value, window, cx))
            .collect();
        Self {
            database_field: input(&database, window, cx),
            schema: choice(&[], &original.schema, window, cx),
            name: input(&original.name, window, cx),
            source: sql_editor(
                &shown_source(&original.source, read_only),
                dialect,
                window,
                cx,
            ),
            comment: cx
                .new(|cx| EditorState::new(window, cx).default_value(original.comment.clone())),
            permissions: {
                let privileges = dialect.forms().privileges(Folder::Views);
                (!privileges.is_empty()).then(|| {
                    cx.new(|cx| GrantsEditor::new(roles, privileges, grants, read_only, window, cx))
                })
            },
            properties,
            properties_grid: cx.new(GridState::new),
            read_only,
            referenced_by: Vec::new(),
            depends_on: Vec::new(),
            dependency_grids: [cx.new(GridState::new), cx.new(GridState::new)],
            preview: sql_editor("", dialect, window, cx),
            servers,
            dialect,
            server,
            database,
            materialized: false,
            original: Some(original),
            page: Page::General,
            running: false,
        }
    }

    /// Properties: what depends on the view and what it depends on, as rows
    /// of (kind, label, schema, name).
    pub fn with_dependencies(mut self, referenced_by: &[Row], depends_on: &[Row]) -> Self {
        let text = |row: &Row, ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
        let list = |rows: &[Row]| -> Vec<Dependency> {
            rows.iter()
                .map(|row| (Kind::parse(&text(row, 0)), text(row, 2), text(row, 3)))
                .collect()
        };
        self.referenced_by = list(referenced_by);
        self.depends_on = list(depends_on);
        self
    }

    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General];
        if self.dialect.forms().table_features().extended_properties {
            pages.push(Page::ExtendedProperties);
        }
        if self.dialect.forms().has_comments() {
            pages.push(Page::Comments);
        }
        if self.permissions.is_some() {
            pages.push(Page::Permissions);
        }
        if self.read_only {
            pages.push(Page::Dependencies);
        } else {
            pages.push(Page::PreviewSql);
        }
        pages
    }

    fn property_values(&self, cx: &App) -> Vec<(String, String)> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        self.properties
            .iter()
            .map(|(name, value)| (text(name), text(value)))
            .filter(|(name, _)| !name.is_empty())
            .collect()
    }

    fn kind(&self) -> &'static str {
        if self.materialized {
            "Materialized View"
        } else {
            "View"
        }
    }

    fn picked_schema(&self, cx: &App) -> String {
        self.schema
            .read(cx)
            .selected_value()
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("Required: View name");
        }
        let source = self.source.read(cx).value().trim().to_owned();
        if source.is_empty() {
            return Err("Required: Source");
        }
        let comment = self.comment.read(cx).value().trim().to_owned();
        let quote = cx.global::<Options>().quote(self.dialect);
        let forms = self.dialect.forms();
        if let Some(original) = &self.original {
            let grants = self
                .permissions
                .as_ref()
                .map(|permissions| permissions.read(cx).grants().to_vec())
                .unwrap_or_default();
            let current = ViewDef {
                name,
                source,
                comment,
                grants,
                extended_properties: self.property_values(cx),
                ..original.clone()
            };
            let mut statements = forms.alter_view(original, &current, quote);
            statements.extend(forms.extended_property_changes(
                "VIEW",
                &original.schema,
                &current.name,
                &original.extended_properties,
                &current.extended_properties,
            ));
            return Ok(statements);
        }
        let schema = self.picked_schema(cx);
        let mut statements =
            forms.create_view(&schema, &name, &source, &comment, self.materialized, quote);
        statements.extend(forms.extended_property_changes(
            "VIEW",
            &schema,
            &name,
            &[],
            &self.property_values(cx),
        ));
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
                    &cx.global::<Options>().separator(self.dialect),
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
        let schema = self.picked_schema(cx);
        if let Some(prelude) = self.dialect.forms().prelude(&schema) {
            statements.insert(0, prelude);
        }
        let (server, database) = (self.server.clone(), self.database.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
            servers.execute_all(&server, &database, statements)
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
                        let (server, database) = (this.server.clone(), this.database.clone());
                        let _ = this.servers.update(cx, |servers, cx| {
                            servers.reload_matching(
                                &server,
                                move |node| lists_views(node, &database),
                                cx,
                            )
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
                    Select::new(&self.schema).disabled(self.original.is_some()),
                ))
            })
            .child(field(
                "Name:",
                Input::new(&self.name).disabled(self.read_only),
            ))
            .child(div().pt_2().text_sm().child("Source"))
            .child(Editor::new(&self.source).readonly(self.read_only).flex_1())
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
        EditGrid::new("view-properties", &self.properties_grid)
            .column("Name", 220.)
            .column("Value", 420.)
            .rows(rows)
            .editable(!ro)
            .on_add(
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

    fn render_dependencies(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = match &self.original {
            Some(view) => format!("{}.{}.{}", self.database, view.schema, view.name),
            None => String::new(),
        };
        let grid = |id: &'static str, state: &Entity<GridState>, list: &[Dependency]| {
            let rows = list.iter().map(|(kind, schema, name)| {
                vec![
                    Cell::new(Icon::new(item_icon(*kind)).small(), kind.label()),
                    Cell::text(self.database.clone()),
                    Cell::text(schema.clone()),
                    Cell::text(name.clone()),
                    Cell::text(kind.label()),
                ]
            });
            EditGrid::new(id, state)
                .column("", 28.)
                .column("Database", 140.)
                .column("Schema", 140.)
                .column("Object", 280.)
                .column("Object Type", 140.)
                .rows(rows)
                .flex_1()
        };
        let caption = |text: String| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(caption(format!("Objects that depend on {view}")))
            .child(grid(
                "referenced-by",
                &self.dependency_grids[0],
                &self.referenced_by,
            ))
            .child(caption(format!("Objects on which {view} depends")))
            .child(grid(
                "depends-on",
                &self.dependency_grids[1],
                &self.depends_on,
            ))
            .into_any_element()
    }

    fn render_editor(&self, title: &'static str, editor: &Entity<EditorState>) -> AnyElement {
        v_flex()
            .size_full()
            .gap_1()
            .child(div().text_sm().child(title))
            .child(
                Editor::new(editor)
                    .readonly(self.read_only || self.page == Page::PreviewSql)
                    .flex_1(),
            )
            .into_any_element()
    }
}

/// Whether `node` lists the views of `db`, or what a view depends on.
pub fn lists_views(node: &Node, db: &str) -> bool {
    match node {
        Node::Folder {
            db: d,
            folder: Folder::Views | Folder::MaterializedViews,
            ..
        }
        | Node::ReferencedBy { db: d, .. } => d == db,
        _ => false,
    }
}

/// Properties show what made the view: CREATE, not Alter's ALTER.
fn shown_source(source: &str, read_only: bool) -> String {
    match source.strip_prefix("ALTER VIEW ") {
        Some(rest) if read_only => format!("CREATE VIEW {rest}"),
        _ => source.to_owned(),
    }
}

pub(crate) fn property_row(
    name: &str,
    value: &str,
    window: &mut Window,
    cx: &mut App,
) -> (Entity<InputState>, Entity<InputState>) {
    let input = |text: &str, window: &mut Window, cx: &mut App| {
        let text = text.to_owned();
        cx.new(|cx| InputState::new(window, cx).default_value(text))
    };
    (input(name, window, cx), input(value, window, cx))
}

pub(crate) fn sql_editor(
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

impl EventEmitter<DocumentEvent> for ViewForm {}

impl Focusable for ViewForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for ViewForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(view) if self.read_only => {
                format!("Properties: {}: {}", self.kind(), view.name).into()
            }
            Some(view) => format!("Alter: {}: {}", self.kind(), view.name).into(),
            None => format!("Create: {}", self.kind()).into(),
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
                    || self.source.read(cx).value().trim()
                        != self.dialect.forms().new_view_source().trim()
                    || !self.comment.read(cx).value().trim().is_empty()
                    || !self.property_values(cx).is_empty()
            }
        }
    }
}

impl Render for ViewForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(),
            Page::ExtendedProperties => self.render_properties(cx),
            Page::Dependencies => self.render_dependencies(cx),
            Page::Comments => self.render_editor(
                if self.materialized {
                    "Materialized View Comments"
                } else {
                    "View Comments"
                },
                &self.comment,
            ),
            Page::Permissions => match &self.permissions {
                Some(permissions) => permissions.clone().into_any_element(),
                None => div().into_any_element(),
            },
            Page::PreviewSql => self.render_editor("SQL Preview", &self.preview),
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
                        TabBar::new("view-pages")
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

/// A view the tree has selected.
pub struct SelectedView {
    pub server: ServerId,
    pub db: String,
    pub schema: String,
    pub name: String,
    pub materialized: bool,
    pub dialect: Dialect,
}

impl SelectedView {
    /// The view the tree's row is.
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect()?;
        match target.node {
            Node::Object {
                db,
                schema,
                folder: folder @ (Folder::Views | Folder::MaterializedViews | Folder::SystemViews),
                name,
                ..
            } => Some(Self {
                server: target.server,
                db,
                schema,
                name,
                materialized: folder == Folder::MaterializedViews,
                dialect,
            }),
            _ => None,
        }
    }
}

/// In the selected node's schema; reads the schemas first.
pub fn create(
    target: Target,
    servers: &Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let (Some(db), Some(schema)) = (target.node.database(), target.node.schema()) else {
        return;
    };
    let materialized = matches!(
        target.node,
        Node::Folder {
            folder: Folder::MaterializedViews,
            ..
        }
    );
    let Some(dialect) = target.dialect() else {
        return;
    };
    let (server, db, schema) = (target.server, db.to_owned(), schema.to_owned());
    let queries = dialect.forms().table_lists(&schema)[..1].to_vec();
    let done = servers.update(cx, |servers, _| servers.query_all(&server, &db, queries));
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error("Create View", err).show(window, cx),
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form = cx.new(|cx| {
                    ViewForm::create(
                        servers,
                        dialect,
                        server,
                        db,
                        &schema,
                        schemas,
                        materialized,
                        window,
                        cx,
                    )
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

/// Reads the view, its grants and the roles, then opens the form;
/// `read_only` also reads what depends on it and what it depends on.
#[allow(clippy::too_many_arguments)]
pub fn open(
    server: ServerId,
    db: String,
    schema: String,
    name: String,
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
    let mut queries = forms.view_reads(&schema, &name);
    let reads = queries.len();
    queries.push(forms.table_lists(&schema).swap_remove(2));
    if read_only {
        let catalog = dialect.catalog();
        let params = vec![schema.clone(), name.clone()];
        queries.push((catalog.referenced_by(), params.clone()));
        queries.push((catalog.depends_on(), params));
    }
    let title = if read_only {
        "View Properties"
    } else {
        "Alter View"
    };
    let done = servers.update(cx, |servers, _| servers.query_all(&server, &db, queries));
    let quote = cx.global::<Options>().quote(dialect);
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let def = forms.view_def(&schema, &name, &rows[..reads], quote);
                let Some(def) = def else {
                    let text = format!("The view {schema}.{name} no longer exists.");
                    return Message::error(title, text).show(window, cx);
                };
                let text = |row: &wds_catalog::Row, ix: usize| {
                    row.get(ix).cloned().flatten().unwrap_or_default()
                };
                let roles = rows[reads]
                    .iter()
                    .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                    .collect();
                let form = cx.new(|cx| {
                    let form = ViewForm::alter(
                        servers, dialect, server, db, def, roles, read_only, window, cx,
                    );
                    match rows.get(reads + 1..reads + 3) {
                        Some([referenced_by, depends_on]) if read_only => {
                            form.with_dependencies(referenced_by, depends_on)
                        }
                        _ => form,
                    }
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(view: SelectedView, servers: &Entity<Connections>, window: &mut Window, cx: &mut App) {
    let SelectedView {
        server,
        db,
        schema,
        name,
        materialized,
        dialect,
    } = view;
    let servers = servers.downgrade();
    let (title, kind) = if materialized {
        ("Drop Materialized View", "materialized view")
    } else {
        ("Drop View", "view")
    };
    let question = format!("Are you sure you want to DROP the {kind} {schema}.{name}?");
    Message::question(title, question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(dialect);
        let sql = dialect
            .forms()
            .drop_view(&schema, &name, materialized, quote);
        let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql)) else {
            return;
        };
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(()) => {
                        let _ = servers.update(cx, |servers, cx| {
                            servers.reload_matching(&server, move |node| lists_views(node, &db), cx)
                        });
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                });
            })
            .detach();
    });
}
