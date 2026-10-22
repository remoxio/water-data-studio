//! Create and Alter of operators: the symbol, its operand types and
//! function, the commutator, negator, estimators and join methods, and the
//! comment. Alter leaves alone what PostgreSQL cannot change. Drop asks
//! first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::OperatorDef;
use wds_catalog::{Dialect, Folder, Node};

use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::table_form::{Choice, choice, input, picked};
use crate::tree_menu::Target;
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// An operator, as the tree lists it, or the folder that lists them.
pub struct OperatorTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    pub schema: String,
    pub name: Option<String>,
}

impl OperatorTarget {
    pub fn of(target: Target) -> Option<Self> {
        let dialect = target.dialect().filter(|d| d.forms().has_operators())?;
        let (db, schema, name) = match target.node {
            Node::Object {
                db,
                schema,
                folder: Folder::Operators,
                name,
                ..
            } => (db, schema, Some(name)),
            Node::Folder {
                db,
                schema,
                folder: Folder::Operators,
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
    target: &OperatorTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let db = target.db.clone();
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            |node| matches!(node, Node::Folder { db: d, folder: Folder::Operators, .. } if *d == db),
            window,
            cx,
        )
    });
}

/// Reads the operator, then hands it over; tells when it is gone.
fn read(
    target: OperatorTarget,
    servers: &Entity<ServersPanel>,
    title: &'static str,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(OperatorTarget, OperatorDef, &mut Window, &mut App) + 'static,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let forms = target.dialect.forms();
    let queries = forms.operator_reads(&target.schema, &name);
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
                match forms.operator_def(&target.schema, &rows) {
                    Some(def) => then(target, def, window, cx),
                    None => {
                        let text =
                            format!("The operator {}.{name} no longer exists.", target.schema);
                        Message::error(title, text).show(window, cx)
                    }
                }
            });
        })
        .detach();
}

/// Reads the schemas, then opens the form.
pub fn create(
    target: OperatorTarget,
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
                    Err(err) => return Message::error("Create Operator", err).show(window, cx),
                };
                let schemas = rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                    .collect();
                let form =
                    cx.new(|cx| OperatorForm::new(target, None, schemas, servers, window, cx));
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn alter(
    target: OperatorTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, false, window, cx);
}

/// The operator as Alter shows it, read only.
pub fn properties(
    target: OperatorTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    open(target, servers, work_area, true, window, cx);
}

fn open(
    target: OperatorTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    read_only: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let weak = servers.downgrade();
    let work_area = work_area.downgrade();
    let title = if read_only {
        "Operator Properties"
    } else {
        "Alter Operator"
    };
    read(
        target,
        &servers,
        title,
        window,
        cx,
        move |target, def, window, cx| {
            let schemas = vec![target.schema.clone().into()];
            let form = cx.new(|cx| {
                let mut form = OperatorForm::new(target, Some(def), schemas, weak, window, cx);
                form.read_only = read_only;
                form
            });
            let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
        },
    );
}

/// Reads the operator for its operand types, then asks.
pub fn drop(
    target: OperatorTarget,
    servers: Entity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    const TITLE: &str = "Drop Operator";
    let weak = servers.downgrade();
    read(
        target,
        &servers,
        TITLE,
        window,
        cx,
        move |target, def, window, cx| {
            let question = format!(
                "Are you sure you want to DROP the operator {}.{}?",
                target.schema,
                target.name.as_deref().unwrap_or_default()
            );
            Message::question(TITLE, question).ask(window, cx, move |answer, window, cx| {
                if answer != Some(0) {
                    return;
                }
                let quote = cx.global::<Options>().quote(target.dialect);
                let sql = target.dialect.forms().drop_operator(&def, quote);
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
    PreviewSql,
}

impl Page {
    const ALL: [Page; 3] = [Page::General, Page::Comments, Page::PreviewSql];

    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Comments => "Comments",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::FileCode,
            Page::Comments => AppIcon::ScrollText,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub struct OperatorForm {
    servers: WeakEntity<ServersPanel>,
    target: OperatorTarget,
    /// The loaded operator, for Alter.
    original: Option<OperatorDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    left: Entity<InputState>,
    right: Entity<InputState>,
    function: Entity<InputState>,
    commutator: Entity<InputState>,
    negator: Entity<InputState>,
    restrict: Entity<InputState>,
    join: Entity<InputState>,
    hashes: bool,
    merges: bool,
    comment: Entity<EditorState>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl OperatorForm {
    fn new(
        target: OperatorTarget,
        original: Option<OperatorDef>,
        schemas: Vec<SharedString>,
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
        let name = entry(&def.name, "Symbol of the new operator, like ===");
        let left = entry(&def.left, "None: a prefix operator");
        let right = entry(&def.right, "integer");
        let function = entry(&def.function, "Function of the operands");
        let commutator = entry(&def.commutator, "");
        let negator = entry(&def.negator, "");
        let restrict = entry(&def.restrict, "");
        let join = entry(&def.join, "");
        let comment = def.comment.clone();
        Self {
            database_field: input(&target.db, window, cx),
            schema: target
                .dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            left,
            right,
            function,
            commutator,
            negator,
            restrict,
            join,
            hashes: def.hashes,
            merges: def.merges,
            comment: cx.new(|cx| EditorState::new(window, cx).default_value(comment)),
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            target,
            original,
            read_only: false,
            page: Page::General,
            running: false,
        }
    }

    fn pages(&self) -> &'static [Page] {
        if self.read_only {
            &Page::ALL[..2]
        } else {
            &Page::ALL
        }
    }

    fn picked_schema(&self, cx: &App) -> String {
        match &self.schema {
            Some(schema) if self.original.is_none() => picked(schema, cx),
            _ => self.target.schema.clone(),
        }
    }

    /// The operator as the form has it; `Err` when it is incomplete.
    fn current(&self, cx: &App) -> Result<OperatorDef, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let def = OperatorDef {
            schema: self.picked_schema(cx),
            name: text(&self.name),
            left: text(&self.left),
            right: text(&self.right),
            function: text(&self.function),
            commutator: text(&self.commutator),
            negator: text(&self.negator),
            restrict: text(&self.restrict),
            join: text(&self.join),
            hashes: self.hashes,
            merges: self.merges,
            comment: self.comment.read(cx).value().trim().to_owned(),
        };
        for (value, label) in [
            (&def.name, "Operator"),
            (&def.right, "Right type"),
            (&def.function, "Function"),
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
            Some(original) => forms.alter_operator(original, &current, quote),
            None => Ok(forms.create_operator(&current, quote)),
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
        // What ALTER OPERATOR cannot change, or set only once, is shown
        // as it is.
        let old = self.original.as_ref();
        let altering = old.is_some();
        let read_only = self.read_only;
        let fixed = |set: fn(&OperatorDef) -> bool| read_only || old.is_some_and(set);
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
                "Operator:",
                Input::new(&self.name).disabled(altering),
            ))
            .child(field(
                "Left Type:",
                Input::new(&self.left).disabled(altering),
            ))
            .child(field(
                "Right Type:",
                Input::new(&self.right).disabled(altering),
            ))
            .child(field(
                "Function:",
                Input::new(&self.function).disabled(altering),
            ))
            .child(field(
                "Commutator:",
                Input::new(&self.commutator).disabled(fixed(|d| !d.commutator.is_empty())),
            ))
            .child(field(
                "Negator:",
                Input::new(&self.negator).disabled(fixed(|d| !d.negator.is_empty())),
            ))
            .child(field(
                "Restrict:",
                Input::new(&self.restrict).disabled(read_only),
            ))
            .child(field("Join:", Input::new(&self.join).disabled(read_only)))
            .child(field(
                "",
                Checkbox::new("hashes")
                    .label("Hashes")
                    .checked(self.hashes)
                    .disabled(fixed(|d| d.hashes))
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.hashes = *checked;
                        cx.notify();
                    })),
            ))
            .child(field(
                "",
                Checkbox::new("merges")
                    .label("Merges")
                    .checked(self.merges)
                    .disabled(fixed(|d| d.merges))
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.merges = *checked;
                        cx.notify();
                    })),
            ))
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for OperatorForm {}

impl Focusable for OperatorForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for OperatorForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Operator: {}", def.name).into(),
            Some(def) => format!("Alter: Operator: {}", def.name).into(),
            None => "Create: Operator".into(),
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
            None => [&self.name, &self.left, &self.right, &self.function]
                .iter()
                .any(|state| !state.read(cx).value().trim().is_empty()),
        }
    }
}

impl Render for OperatorForm {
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
            Page::Comments => editor("Operator Comments", &self.comment, self.read_only),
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
                        TabBar::new("operator-pages")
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
