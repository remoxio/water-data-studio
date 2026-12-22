//! Create and Alter of SQL Server's defaults and rules, the kind bound to
//! types and columns: a default's value or a rule's condition, and what it
//! is bound to, which Alter binds again. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{BoundDef, Forms};
use wds_catalog::scripts::Reads;
use wds_catalog::{Folder, Row};

use crate::connections::Connections;
use crate::grid::{Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::object_form::{self, ObjectForm, ObjectTarget};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::table_form::{Choice, choice, input, picked};
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, button_bar};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    BoundTo,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::BoundTo => "Bound To",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General | Page::PreviewSql => AppIcon::FileCode,
            Page::BoundTo => AppIcon::ListTree,
        }
    }
}

pub struct BoundForm {
    servers: WeakEntity<Connections>,
    target: ObjectTarget,
    /// The loaded default or rule, for Alter.
    original: Option<BoundDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    source: Entity<EditorState>,
    bound_grid: Entity<GridState>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl ObjectForm for BoundForm {
    type Def = BoundDef;
    const FOLDERS: &'static [Folder] = &[Folder::Defaults, Folder::Rules];
    const ROLES: bool = false;

    fn has(forms: &dyn Forms) -> bool {
        forms.has_bound()
    }

    fn reads(target: &ObjectTarget, name: &str) -> Reads {
        target
            .dialect
            .forms()
            .bound_reads(target.folder, &target.schema, name)
    }

    fn def(target: &ObjectTarget, name: &str, rows: &[Vec<Row>]) -> Option<BoundDef> {
        target
            .dialect
            .forms()
            .bound_def(target.folder, &target.schema, name, rows)
    }

    fn drop(target: ObjectTarget, servers: Entity<Connections>, window: &mut Window, cx: &mut App) {
        object_form::drop(
            target,
            servers.downgrade(),
            |t, name, quote| {
                t.dialect
                    .forms()
                    .drop_bound(t.folder, &t.schema, name, quote)
            },
            window,
            cx,
        );
    }

    fn new(
        target: ObjectTarget,
        original: Option<BoundDef>,
        schemas: Vec<SharedString>,
        _roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<Connections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_else(|| BoundDef {
            source: if target.folder == Folder::Rules {
                "@value > 0".into()
            } else {
                "0".into()
            },
            ..BoundDef::default()
        });
        let name = match &original {
            Some(def) => input(&def.name, window, cx),
            None => {
                let hint = format!("Name of the new {}", target.noun().to_lowercase());
                cx.new(|cx| InputState::new(window, cx).placeholder(hint))
            }
        };
        Self {
            database_field: input(&target.db, window, cx),
            schema: target
                .dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            source: sql_editor(&def.source, target.dialect, window, cx),
            bound_grid: cx.new(GridState::new),
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            target,
            original,
            read_only: false,
            page: Page::General,
            running: false,
        }
    }

    fn shown_only(mut self, _: &mut Context<Self>) -> Self {
        self.read_only = true;
        self
    }
}

impl BoundForm {
    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General];
        if self.original.is_some() {
            pages.push(Page::BoundTo);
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

    fn current(&self, cx: &App) -> Result<BoundDef, String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err(format!("Required: {} name", self.target.noun()));
        }
        let source = self.source.read(cx).value().trim().to_owned();
        if source.is_empty() {
            return Err(format!("Required: {}", self.source_label()));
        }
        let original = self.original.clone().unwrap_or_default();
        Ok(BoundDef {
            schema: self.picked_schema(cx),
            name,
            source,
            ..original
        })
    }

    /// What it says: a default's value, a rule's condition.
    fn source_label(&self) -> &'static str {
        if self.target.folder == Folder::Rules {
            "Condition"
        } else {
            "Value"
        }
    }

    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        let folder = self.target.folder;
        Ok(match &self.original {
            Some(original) => forms.alter_bound(folder, original, &current, quote),
            None => forms.create_bound(folder, &current, quote),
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

    /// In one transaction: a failed step leaves it bound as it was.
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

    fn render_general(&self) -> AnyElement {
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
            .child(div().pt_2().text_sm().child(self.source_label()))
            .child(Editor::new(&self.source).readonly(ro).flex_1())
            .into_any_element()
    }

    fn render_bound(&self) -> AnyElement {
        let original = self.original.clone().unwrap_or_default();
        let types = original
            .types
            .iter()
            .map(|(schema, name)| vec![Cell::text("Type"), Cell::text(format!("{schema}.{name}"))]);
        let columns = original.columns.iter().map(|(schema, table, column)| {
            vec![
                Cell::text("Column"),
                Cell::text(format!("{schema}.{table}.{column}")),
            ]
        });
        EditGrid::new("bound-to", &self.bound_grid)
            .column("Kind", 120.)
            .column("Name", 420.)
            .rows(types.chain(columns))
            .editable(false)
            .size_full()
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for BoundForm {}

impl Focusable for BoundForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for BoundForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        let noun = self.target.noun();
        match &self.original {
            Some(def) if self.read_only => format!("Properties: {noun}: {}", def.name).into(),
            Some(def) => format!("Alter: {noun}: {}", def.name).into(),
            None => format!("Create: {noun}").into(),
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

impl Render for BoundForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(),
            Page::BoundTo => self.render_bound(),
            Page::PreviewSql => v_flex()
                .size_full()
                .gap_1()
                .child(div().text_sm().child("SQL Preview"))
                .child(Editor::new(&self.preview).readonly(true).flex_1())
                .into_any_element(),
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
                        TabBar::new("bound-pages")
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
