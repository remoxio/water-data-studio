//! Create and Alter of domains: the type with its default, NOT NULL and
//! CHECK constraints, the comment, and Alter's permissions. Drop asks
//! first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{DomainDef, Forms};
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
use crate::view_form::{property_row, sql_editor};
use crate::work_area::{Document, DocumentEvent, button_bar};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Checks,
    Comments,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Checks => "Check Constraints",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General => AppIcon::FileCode,
            Page::Checks => AppIcon::CircleCheck,
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
            Page::PreviewSql => AppIcon::FileCode,
        }
    }
}

pub struct DomainForm {
    servers: WeakEntity<Connections>,
    target: ObjectTarget,
    /// The loaded domain, for Alter.
    original: Option<DomainDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    data_type: Entity<InputState>,
    collation: Entity<InputState>,
    default: Entity<InputState>,
    not_null: bool,
    /// (name, condition) of the CHECK constraints.
    checks: Vec<(Entity<InputState>, Entity<InputState>)>,
    checks_grid: Entity<GridState>,
    comment: Entity<EditorState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl ObjectForm for DomainForm {
    type Def = DomainDef;
    const FOLDERS: &'static [Folder] = &[Folder::Domains];
    const ROLES: bool = true;

    fn has(forms: &dyn Forms) -> bool {
        forms.has_domains()
    }

    fn reads(target: &ObjectTarget, name: &str) -> Reads {
        target.dialect.forms().domain_reads(&target.schema, name)
    }

    fn def(target: &ObjectTarget, name: &str, rows: &[Vec<Row>]) -> Option<DomainDef> {
        target
            .dialect
            .forms()
            .domain_def(&target.schema, name, rows)
    }

    fn drop(target: ObjectTarget, servers: Entity<Connections>, window: &mut Window, cx: &mut App) {
        object_form::drop(
            target,
            servers.downgrade(),
            |t, name, quote| t.dialect.forms().drop_domain(&t.schema, name, quote),
            window,
            cx,
        );
    }

    /// `roles` are names with whether they log in, for Alter's permissions.
    fn new(
        target: ObjectTarget,
        original: Option<DomainDef>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<Connections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_default();
        let name = match &original {
            Some(def) => input(&def.name, window, cx),
            None => cx.new(|cx| InputState::new(window, cx).placeholder("Name of the new domain")),
        };
        let data_type = match &original {
            Some(def) => input(&def.data_type, window, cx),
            None => cx.new(|cx| InputState::new(window, cx).placeholder("integer")),
        };
        let checks = def
            .checks
            .iter()
            .map(|(name, condition)| property_row(name, condition, window, cx))
            .collect();
        let permissions = original.as_ref().map(|def| {
            let grants = def.grants.clone();
            let privileges = target.dialect.forms().privileges(Folder::Domains);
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
            data_type,
            collation: input(&def.collation, window, cx),
            default: input(&def.default, window, cx),
            not_null: def.not_null,
            checks,
            checks_grid: cx.new(GridState::new),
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
}

impl DomainForm {
    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General, Page::Checks, Page::Comments];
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

    /// The domain as the form has it; `Err` when it is incomplete.
    fn current(&self, cx: &App) -> Result<DomainDef, &'static str> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let name = text(&self.name);
        if name.is_empty() {
            return Err("Required: Domain name");
        }
        let data_type = text(&self.data_type);
        if data_type.is_empty() {
            return Err("Required: Data type");
        }
        let grants = self
            .permissions
            .as_ref()
            .map(|permissions| permissions.read(cx).grants().to_vec())
            .unwrap_or_default();
        Ok(DomainDef {
            schema: self.picked_schema(cx),
            name,
            data_type,
            collation: text(&self.collation),
            default: text(&self.default),
            not_null: self.not_null,
            checks: self
                .checks
                .iter()
                .map(|(name, condition)| (text(name), text(condition)))
                .filter(|(_, condition)| !condition.is_empty())
                .collect(),
            comment: self.comment.read(cx).value().trim().to_owned(),
            grants,
        })
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, &'static str> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        Ok(match &self.original {
            Some(original) => forms.alter_domain(original, &current, quote),
            None => forms.create_domain(&current, quote),
        })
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
        // ALTER DOMAIN cannot change the type or the collation.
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
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .child(field(
                "Data Type:",
                Input::new(&self.data_type).disabled(altering),
            ))
            .child(field(
                "Collation:",
                Input::new(&self.collation).disabled(altering),
            ))
            .child(field("Default:", Input::new(&self.default).disabled(ro)))
            .child(field(
                "",
                Checkbox::new("not-null")
                    .label("Not Null")
                    .checked(self.not_null)
                    .disabled(ro)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.not_null = *checked;
                        cx.notify();
                    })),
            ))
            .into_any_element()
    }

    fn render_checks(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let rows = self.checks.iter().map(|(name, condition)| {
            vec![Cell::input(name, ro, cx), Cell::input(condition, ro, cx)]
        });
        let selected = self
            .checks_grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.checks.get(row));
        let question = match selected {
            Some((name, _)) => format!("Remove the constraint \"{}\"?", name.read(cx).value()),
            None => String::new(),
        };
        let grid = EditGrid::new("domain-checks", &self.checks_grid)
            .column("Name", 220.)
            .column("Condition", 480.)
            .rows(rows)
            .editable(!ro);
        if ro {
            return grid.size_full().into_any_element();
        }
        grid.on_add(
            "Add constraint",
            cx.listener(|this, _, window, cx| {
                this.checks.push(property_row("", "VALUE ", window, cx));
                cx.notify();
            }),
        )
        .on_remove(
            "Remove constraint",
            cx.listener(|this, row: &usize, _, cx| {
                if *row < this.checks.len() {
                    this.checks.remove(*row);
                }
                cx.notify();
            }),
        )
        .remove_question(question)
        .size_full()
        .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for DomainForm {}

impl Focusable for DomainForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for DomainForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Domain: {}", def.name).into(),
            Some(def) => format!("Alter: Domain: {}", def.name).into(),
            None => "Create: Domain".into(),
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
                let text = |state: &Entity<InputState>| !state.read(cx).value().trim().is_empty();
                text(&self.name)
                    || text(&self.data_type)
                    || text(&self.default)
                    || !self.checks.is_empty()
            }
        }
    }
}

impl Render for DomainForm {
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
            Page::Checks => self.render_checks(cx),
            Page::Comments => editor("Domain Comments", &self.comment, self.read_only),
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
                        TabBar::new("domain-pages")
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
