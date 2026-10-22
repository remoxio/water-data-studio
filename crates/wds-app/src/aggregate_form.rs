//! Create and Alter of aggregates: the arguments, the state function and
//! type, the final and combine functions and the other options, the
//! comment, and Alter's permissions. PostgreSQL renames an aggregate but
//! keeps what makes it, so Alter shows that as it is. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::AggregateDef;
use wds_catalog::{Dialect, Folder, Node};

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

const PARALLEL: [&str; 3] = ["UNSAFE", "RESTRICTED", "SAFE"];

/// An aggregate, as the tree lists it, or the folder that lists them.
pub struct AggregateTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    pub schema: String,
    pub name: Option<String>,
}

impl AggregateTarget {
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect().filter(|d| d.forms().has_aggregates())?;
        let (db, schema, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder: Folder::Aggregates,
                name,
                ..
            } => (db, schema, Some(name)),
            Node::Folder {
                db,
                schema,
                folder: Folder::Aggregates,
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
    target: &AggregateTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let db = target.db.clone();
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            |node| matches!(node, Node::Folder { db: d, folder: Folder::Aggregates, .. } if *d == db),
            window,
            cx,
        )
    });
}

/// Reads the aggregate, and the roles with `roles`, then hands them over;
/// tells when it is gone. Roles are names with whether they log in.
fn read(
    target: AggregateTarget,
    servers: &Entity<ServersPanel>,
    title: &'static str,
    roles: bool,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(AggregateTarget, AggregateDef, Vec<(SharedString, bool)>, &mut Window, &mut App)
    + 'static,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let forms = target.dialect.forms();
    let mut queries = forms.aggregate_reads(&target.schema, &name);
    let reads = queries.len();
    if roles {
        queries.push(forms.table_lists(&target.schema).swap_remove(2));
    }
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let Some(def) = forms.aggregate_def(&target.schema, &rows[..reads]) else {
                    let text = format!("The aggregate {}.{name} no longer exists.", target.schema);
                    return Message::error(title, text).show(window, cx);
                };
                let text = |row: &wds_catalog::Row, ix: usize| {
                    row.get(ix).cloned().flatten().unwrap_or_default()
                };
                let roles = rows[reads..]
                    .iter()
                    .flatten()
                    .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                    .collect();
                then(target, def, roles, window, cx);
            });
        })
        .detach();
}

/// Reads the schemas, then opens the form.
pub fn create(
    target: AggregateTarget,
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
                    Err(err) => return Message::error("Create Aggregate", err).show(window, cx),
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form = cx.new(|cx| {
                    AggregateForm::new(target, None, schemas, Vec::new(), servers, window, cx)
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn alter(
    target: AggregateTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, false, window, cx);
}

/// The aggregate as Alter shows it, read only.
pub fn properties(
    target: AggregateTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, true, window, cx);
}

fn open(
    target: AggregateTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    read_only: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let weak = servers.downgrade();
    let work_area = work_area.downgrade();
    let title = if read_only {
        "Aggregate Properties"
    } else {
        "Alter Aggregate"
    };
    read(
        target,
        &servers,
        title,
        true,
        window,
        cx,
        move |target, def, roles, window, cx| {
            let schemas = vec![target.schema.clone().into()];
            let form = cx.new(|cx| {
                let form = AggregateForm::new(target, Some(def), schemas, roles, weak, window, cx);
                if read_only { form.shown_only(cx) } else { form }
            });
            let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
        },
    );
}

/// Reads the aggregate for its arguments, then asks.
pub fn drop(
    target: AggregateTarget,
    servers: Entity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    const TITLE: &str = "Drop Aggregate";
    let weak = servers.downgrade();
    read(
        target,
        &servers,
        TITLE,
        false,
        window,
        cx,
        move |target, def, _, window, cx| {
            let question = format!(
                "Are you sure you want to DROP the aggregate {}.{}?",
                target.schema,
                target.name.as_deref().unwrap_or_default()
            );
            Message::question(TITLE, question).ask(window, cx, move |answer, window, cx| {
                if answer != Some(0) {
                    return;
                }
                let quote = cx.global::<Options>().quote(target.dialect);
                let sql = target.dialect.forms().drop_aggregate(&def, quote);
                let (server, db) = (target.server.clone(), target.db.clone());
                let Ok(done) = weak.update(cx, |servers, _| servers.execute(&server, &db, sql))
                else {
                    return;
                };
                window
                    .spawn(cx, async move |cx| {
                        let result = done.await;
                        let _ = cx.update(|window, cx| match result {
                            Ok(()) => reload(&target, &weak, window, cx),
                            Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                        });
                    })
                    .detach();
            });
        },
    );
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Comments,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::FileCode,
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub struct AggregateForm {
    servers: WeakEntity<ServersPanel>,
    target: AggregateTarget,
    /// The loaded aggregate, for Alter.
    original: Option<AggregateDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    arguments: Entity<InputState>,
    state_function: Entity<InputState>,
    state_type: Entity<InputState>,
    final_function: Entity<InputState>,
    initial_condition: Entity<InputState>,
    combine_function: Entity<InputState>,
    sort_operator: Entity<InputState>,
    parallel: Choice,
    hypothetical: bool,
    comment: Entity<EditorState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl AggregateForm {
    fn new(
        target: AggregateTarget,
        original: Option<AggregateDef>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_default();
        let creating = original.is_none();
        let mut entry = |value: &str, hint: &'static str| {
            let value = value.to_owned();
            cx.new(|cx| {
                let state = InputState::new(window, cx).default_value(value);
                if creating {
                    state.placeholder(hint)
                } else {
                    state
                }
            })
        };
        let name = entry(&def.name, "Name of the new aggregate");
        let arguments = entry(&def.arguments, "numeric");
        let state_function = entry(&def.state_function, "Takes the state and the arguments");
        let state_type = entry(&def.state_type, "numeric");
        let final_function = entry(&def.final_function, "Takes the state, gives the result");
        let initial_condition = entry(&def.initial_condition, "");
        let combine_function = entry(&def.combine_function, "");
        let sort_operator = entry(&def.sort_operator, "");
        let parallel: Vec<SharedString> = PARALLEL.iter().map(|p| (*p).into()).collect();
        let current = if def.parallel.is_empty() {
            "UNSAFE"
        } else {
            &def.parallel
        };
        let permissions = original.as_ref().map(|def| {
            let grants = def.grants.clone();
            let privileges = target.dialect.forms().privileges(Folder::Aggregates);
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
            arguments,
            state_function,
            state_type,
            final_function,
            initial_condition,
            combine_function,
            sort_operator,
            parallel: choice(&parallel, current, window, cx),
            hypothetical: def.hypothetical,
            comment: cx.new(|cx| EditorState::new(window, cx).default_value(comment)),
            permissions,
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            target,
            original,
            read_only: false,
            page: Page::General,
            running: false,
        }
    }

    fn shown_only(mut self, cx: &mut Context<Self>) -> Self {
        self.read_only = true;
        if let Some(permissions) = &self.permissions {
            permissions.update(cx, |permissions, _| permissions.set_read_only());
        }
        self
    }

    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General, Page::Comments];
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

    /// The aggregate as the form has it; `Err` when it is incomplete.
    fn current(&self, cx: &App) -> Result<AggregateDef, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let def = AggregateDef {
            schema: self.picked_schema(cx),
            name: text(&self.name),
            arguments: text(&self.arguments),
            state_function: text(&self.state_function),
            state_type: text(&self.state_type),
            final_function: text(&self.final_function),
            // A blank initial state is an empty string, not none.
            initial_condition: self.initial_condition.read(cx).value().to_string(),
            combine_function: text(&self.combine_function),
            sort_operator: text(&self.sort_operator),
            parallel: picked(&self.parallel, cx),
            hypothetical: self.hypothetical,
            comment: self.comment.read(cx).value().trim().to_owned(),
            grants: self
                .permissions
                .as_ref()
                .map(|permissions| permissions.read(cx).grants().to_vec())
                .unwrap_or_default(),
        };
        for (value, label) in [
            (&def.name, "Aggregate name"),
            (&def.state_function, "State function"),
            (&def.state_type, "State type"),
        ] {
            if value.is_empty() {
                return Err(format!("Required: {label}"));
            }
        }
        Ok(def)
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        match &self.original {
            Some(original) => forms.alter_aggregate(original, &current, quote),
            None => Ok(forms.create_aggregate(&current, quote)),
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
        // ALTER AGGREGATE renames it, and keeps the rest.
        let altering = self.original.is_some();
        let entry = |label: &'static str, state: &Entity<InputState>| {
            field(label, Input::new(state).disabled(altering))
        };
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
            .child(entry("Arguments:", &self.arguments))
            .child(entry("State Function:", &self.state_function))
            .child(entry("State Type:", &self.state_type))
            .child(entry("Final Function:", &self.final_function))
            .child(entry("Initial Condition:", &self.initial_condition))
            .child(entry("Combine Function:", &self.combine_function))
            .child(entry("Sort Operator:", &self.sort_operator))
            .child(field(
                "Parallel:",
                Select::new(&self.parallel).disabled(altering),
            ))
            .child(field(
                "",
                Checkbox::new("hypothetical")
                    .label("Hypothetical")
                    .checked(self.hypothetical)
                    .disabled(altering)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.hypothetical = *checked;
                        cx.notify();
                    })),
            ))
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for AggregateForm {}

impl Focusable for AggregateForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for AggregateForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Aggregate: {}", def.name).into(),
            Some(def) => format!("Alter: Aggregate: {}", def.name).into(),
            None => "Create: Aggregate".into(),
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
            None => [
                &self.name,
                &self.arguments,
                &self.state_function,
                &self.state_type,
            ]
            .iter()
            .any(|state| !state.read(cx).value().trim().is_empty()),
        }
    }
}

impl Render for AggregateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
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
        let page = match self.page {
            Page::General => self.render_general(cx),
            Page::Comments => editor("Aggregate Comments", &self.comment, self.read_only),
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
                        TabBar::new("aggregate-pages")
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
