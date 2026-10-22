//! Create and Alter of sequences: the type and numbers, the cycle, the
//! column it goes with where the server has that, the comment or extended
//! properties, and Alter's restart and permissions. What the server cannot
//! change is shown as it is. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{SequenceDef, SequenceFeatures};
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

/// A new sequence's type.
const NEW_TYPE: &str = "bigint";

/// A sequence, or the folder that lists them.
pub struct SequenceTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    pub schema: String,
    pub name: Option<String>,
}

impl SequenceTarget {
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect().filter(|d| d.forms().has_sequences())?;
        let (db, schema, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder: Folder::Sequences,
                name,
                ..
            } => (db, schema, Some(name)),
            Node::Folder {
                db,
                schema,
                folder: Folder::Sequences,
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
    target: &SequenceTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let db = target.db.clone();
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            |node| matches!(node, Node::Folder { db: d, folder: Folder::Sequences, .. } if *d == db),
            window,
            cx,
        )
    });
}

/// Reads the schemas, then opens the form.
pub fn create(
    target: SequenceTarget,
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
                    Err(err) => return Message::error("Create Sequence", err).show(window, cx),
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form = cx.new(|cx| {
                    SequenceForm::new(target, None, schemas, Vec::new(), servers, window, cx)
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

/// Reads the sequence, its grants and the roles, then opens the form.
pub fn alter(
    target: SequenceTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, false, window, cx);
}

/// The sequence as Alter shows it, read only.
pub fn properties(
    target: SequenceTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, true, window, cx);
}

fn open(
    target: SequenceTarget,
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
    let mut queries = forms.sequence_reads(&target.schema, &name);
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
                    "Sequence Properties"
                } else {
                    "Alter Sequence"
                };
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let Some(def) = forms.sequence_def(&target.schema, &name, &rows[..reads]) else {
                    let text = format!("The sequence {}.{name} no longer exists.", target.schema);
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
                        SequenceForm::new(target, Some(def), schemas, roles, servers, window, cx);
                    if read_only { form.shown_only(cx) } else { form }
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(
    target: SequenceTarget,
    servers: WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let question = format!(
        "Are you sure you want to DROP the sequence {}.{name}?",
        target.schema
    );
    Message::question("Drop Sequence", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(target.dialect);
        let sql = target
            .dialect
            .forms()
            .drop_sequence(&target.schema, &name, quote);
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
    Comments,
    ExtendedProperties,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Comments => "Comments",
            Page::ExtendedProperties => "Extended Properties",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::FileCode,
            Page::Comments => AppIcon::ScrollText,
            Page::ExtendedProperties => AppIcon::ListTree,
            Page::Permissions => AppIcon::Shield,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub struct SequenceForm {
    servers: WeakEntity<ServersPanel>,
    target: SequenceTarget,
    features: SequenceFeatures,
    /// The loaded sequence, for Alter.
    original: Option<SequenceDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    data_type: Choice,
    start: Entity<InputState>,
    increment: Entity<InputState>,
    minimum: Entity<InputState>,
    maximum: Entity<InputState>,
    cache: Entity<InputState>,
    cycle: bool,
    owned_by: Entity<InputState>,
    current: Entity<InputState>,
    restart: Entity<InputState>,
    comment: Entity<EditorState>,
    /// (name, value) of the extended properties, where the server has them.
    properties: Vec<(Entity<InputState>, Entity<InputState>)>,
    properties_grid: Entity<GridState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl SequenceForm {
    /// `roles` are names with whether they log in, for Alter's permissions.
    fn new(
        target: SequenceTarget,
        original: Option<SequenceDef>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let forms = target.dialect.forms();
        let features = forms.sequence_features();
        let def = original.clone().unwrap_or_else(|| SequenceDef {
            data_type: NEW_TYPE.into(),
            start: "1".into(),
            increment: "1".into(),
            ..Default::default()
        });
        let defaults = if features.caches_none {
            "The server's default; 0 caches none"
        } else {
            "The server's default"
        };
        let mut entry = |value: &str, hint: &'static str| {
            let value = value.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(hint)
            })
        };
        let name = entry(&def.name, "Name of the new sequence");
        let start = entry(&def.start, "");
        let increment = entry(&def.increment, "");
        let minimum = entry(&def.minimum, "The type's lowest");
        let maximum = entry(&def.maximum, "The type's highest");
        let cache = entry(&def.cache, defaults);
        let owned_by = entry(&def.owned_by, "None; or table.column");
        let current = entry(&def.current, "");
        let restart = entry("", "Goes on as it is");
        let types: Vec<SharedString> = features.data_types.iter().map(|t| (*t).into()).collect();
        let properties = def
            .extended_properties
            .iter()
            .map(|(name, value)| property_row(name, value, window, cx))
            .collect();
        let permissions = original.as_ref().and_then(|def| {
            let privileges = forms.privileges(Folder::Sequences);
            let grants = def.grants.clone();
            (!privileges.is_empty()).then(|| {
                cx.new(|cx| GrantsEditor::new(roles, privileges, grants, false, window, cx))
            })
        });
        let comment = def.comment.clone();
        Self {
            database_field: input(&target.db, window, cx),
            schema: target
                .dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            data_type: choice(&types, &def.data_type, window, cx),
            start,
            increment,
            minimum,
            maximum,
            cache,
            cycle: def.cycle,
            owned_by,
            current,
            restart,
            comment: cx.new(|cx| EditorState::new(window, cx).default_value(comment)),
            properties,
            properties_grid: cx.new(GridState::new),
            permissions,
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            features,
            target,
            original,
            read_only: false,
            page: Page::General,
            running: false,
        }
    }

    fn extended_properties(&self) -> bool {
        self.target
            .dialect
            .forms()
            .table_features()
            .extended_properties
    }

    fn shown_only(mut self, cx: &mut Context<Self>) -> Self {
        self.read_only = true;
        if let Some(permissions) = &self.permissions {
            permissions.update(cx, |permissions, _| permissions.set_read_only());
        }
        self
    }

    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General];
        pages.push(if self.extended_properties() {
            Page::ExtendedProperties
        } else {
            Page::Comments
        });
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

    /// The sequence as the form has it; `Err` when it is incomplete.
    fn current(&self, cx: &App) -> Result<SequenceDef, &'static str> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let name = text(&self.name);
        if name.is_empty() {
            return Err("Required: Sequence name");
        }
        let original = self.original.clone().unwrap_or_default();
        Ok(SequenceDef {
            schema: self.picked_schema(cx),
            name,
            data_type: picked(&self.data_type, cx),
            start: text(&self.start),
            increment: text(&self.increment),
            minimum: text(&self.minimum),
            maximum: text(&self.maximum),
            cache: text(&self.cache),
            cycle: self.cycle,
            owned_by: text(&self.owned_by),
            current: original.current,
            restart: text(&self.restart),
            comment: self.comment.read(cx).value().trim().to_owned(),
            grants: self
                .permissions
                .as_ref()
                .map(|permissions| permissions.read(cx).grants().to_vec())
                .unwrap_or_default(),
            extended_properties: self
                .properties
                .iter()
                .map(|(name, value)| (text(name), text(value)))
                .filter(|(name, _)| !name.is_empty())
                .collect(),
        })
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        match &self.original {
            Some(original) => forms.alter_sequence(original, &current, quote),
            None => Ok(forms.create_sequence(&current, quote)),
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
        let features = self.features;
        let current = self
            .original
            .as_ref()
            .is_some_and(|def| !def.current.is_empty());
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
            .child(field(
                "Data Type:",
                Select::new(&self.data_type).disabled(ro || altering && !features.retypes),
            ))
            .child(field(
                "Start With:",
                Input::new(&self.start).disabled(ro || altering && !features.alters_start),
            ))
            .child(field(
                "Increment By:",
                Input::new(&self.increment).disabled(ro),
            ))
            .child(field(
                "Minimum Value:",
                Input::new(&self.minimum).disabled(ro),
            ))
            .child(field(
                "Maximum Value:",
                Input::new(&self.maximum).disabled(ro),
            ))
            .child(field("Cache Size:", Input::new(&self.cache).disabled(ro)))
            .child(field(
                "",
                Checkbox::new("cycle")
                    .label("Cycle")
                    .checked(self.cycle)
                    .disabled(ro)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.cycle = *checked;
                        cx.notify();
                    })),
            ))
            .when(features.owned_by, |form| {
                form.child(field("Owned By:", Input::new(&self.owned_by).disabled(ro)))
            })
            .when(current, |form| {
                form.child(field(
                    "Current Value:",
                    Input::new(&self.current).disabled(true),
                ))
            })
            .when(altering && !ro, |form| {
                form.child(field("Restart With:", Input::new(&self.restart)))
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
        let grid = EditGrid::new("sequence-properties", &self.properties_grid)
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

impl EventEmitter<DocumentEvent> for SequenceForm {}

impl Focusable for SequenceForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for SequenceForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Sequence: {}", def.name).into(),
            Some(def) => format!("Alter: Sequence: {}", def.name).into(),
            None => "Create: Sequence".into(),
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

impl Render for SequenceForm {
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
            Page::Comments => editor("Sequence Comments", &self.comment, self.read_only),
            Page::ExtendedProperties => self.render_properties(cx),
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
                        TabBar::new("sequence-pages")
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
