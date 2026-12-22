//! Create and Alter of synonyms: the object one stands for, by the parts
//! the server names it with, whether it is public where the server has
//! that, and Alter's permissions. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::{Forms, SynonymDef};
use wds_catalog::scripts::Reads;
use wds_catalog::{Folder, Row};

use crate::connections::Connections;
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

/// Where Oracle lists its public synonyms.
const PUBLIC: &str = "PUBLIC";

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General | Page::PreviewSql => AppIcon::FileCode,
            Page::Permissions => AppIcon::Shield,
        }
    }
}

pub struct SynonymForm {
    servers: WeakEntity<Connections>,
    target: ObjectTarget,
    /// The loaded synonym, for Alter.
    original: Option<SynonymDef>,
    database_field: Entity<InputState>,
    schema: Option<Choice>,
    name: Entity<InputState>,
    public: bool,
    /// The parts of what it stands for, as the dialect labels them.
    parts: Vec<(&'static str, Entity<InputState>)>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl ObjectForm for SynonymForm {
    type Def = SynonymDef;
    const FOLDERS: &'static [Folder] = &[Folder::Synonyms];
    const ROLES: bool = true;

    fn has(forms: &dyn Forms) -> bool {
        !forms.synonym_parts().is_empty()
    }

    fn reads(target: &ObjectTarget, name: &str) -> Reads {
        target.dialect.forms().synonym_reads(&target.schema, name)
    }

    fn def(target: &ObjectTarget, name: &str, rows: &[Vec<Row>]) -> Option<SynonymDef> {
        target
            .dialect
            .forms()
            .synonym_def(&target.schema, name, rows)
    }

    fn drop(target: ObjectTarget, servers: Entity<Connections>, window: &mut Window, cx: &mut App) {
        object_form::drop(
            target,
            servers.downgrade(),
            |t, name, quote| t.dialect.forms().drop_synonym(&t.schema, name, quote),
            window,
            cx,
        );
    }

    /// `roles` are names with whether they log in, for Alter's permissions.
    fn new(
        target: ObjectTarget,
        original: Option<SynonymDef>,
        schemas: Vec<SharedString>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<Connections>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let forms = target.dialect.forms();
        let def = original.clone().unwrap_or_default();
        let name = match &original {
            Some(def) => input(&def.name, window, cx),
            None => cx.new(|cx| InputState::new(window, cx).placeholder("Name of the new synonym")),
        };
        let parts = forms
            .synonym_parts()
            .iter()
            .enumerate()
            .map(|(ix, label)| {
                let value = def.target.get(ix).cloned().unwrap_or_default();
                (*label, input(&value, window, cx))
            })
            .collect();
        let permissions = original.as_ref().and_then(|def| {
            let privileges = forms.privileges(Folder::Synonyms);
            let grants = def.grants.clone();
            (!privileges.is_empty()).then(|| {
                cx.new(|cx| GrantsEditor::new(roles, privileges, grants, false, window, cx))
            })
        });
        Self {
            database_field: input(&target.db, window, cx),
            schema: target
                .dialect
                .has_schemas()
                .then(|| choice(&schemas, &target.schema, window, cx)),
            name,
            public: def.public || target.schema == PUBLIC && forms.public_synonyms(),
            parts,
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

impl SynonymForm {
    fn pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::General];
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
            _ if self.public => PUBLIC.to_owned(),
            Some(schema) if self.original.is_none() => picked(schema, cx),
            _ => self.target.schema.clone(),
        }
    }

    /// The synonym as the form has it; `Err` when it is incomplete.
    fn current(&self, cx: &App) -> Result<SynonymDef, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let name = text(&self.name);
        if name.is_empty() {
            return Err("Required: Synonym name".into());
        }
        let target: Vec<String> = self.parts.iter().map(|(_, part)| text(part)).collect();
        if let Some((label, _)) = self
            .parts
            .iter()
            .zip(&target)
            .find(|((label, _), value)| *label == "Object:" && value.is_empty())
            .map(|(part, _)| part)
        {
            return Err(format!("Required: {}", label.trim_end_matches(':')));
        }
        Ok(SynonymDef {
            schema: self.picked_schema(cx),
            name,
            public: self.public,
            target,
            kind: self
                .original
                .as_ref()
                .map(|def| def.kind.clone())
                .unwrap_or_default(),
            grants: self
                .permissions
                .as_ref()
                .map(|permissions| permissions.read(cx).grants().to_vec())
                .unwrap_or_default(),
        })
    }

    /// What Create or Alter runs; `Err` when the form is incomplete.
    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        Ok(match &self.original {
            Some(original) => forms.alter_synonym(original, &current, quote),
            None => forms.create_synonym(&current, quote),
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

    /// In one transaction; the names are qualified.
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

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let altering = self.original.is_some();
        let ro = self.read_only;
        let public = self.target.dialect.forms().public_synonyms();
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                "Database:",
                Input::new(&self.database_field).disabled(true),
            ))
            .when_some(self.schema.as_ref(), |form, schema| {
                form.child(field(
                    "Schema:",
                    Select::new(schema).disabled(altering || self.public),
                ))
            })
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .when(public, |form| {
                form.child(field(
                    "",
                    Checkbox::new("public")
                        .label("Public")
                        .checked(self.public)
                        .disabled(ro || altering)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.public = *checked;
                            cx.notify();
                        })),
                ))
            })
            .child(div().pt_2().text_sm().child("Stands For"))
            .children(
                self.parts
                    .iter()
                    .map(|(label, part)| field(*label, Input::new(part).disabled(ro))),
            )
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for SynonymForm {}

impl Focusable for SynonymForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for SynonymForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Synonym: {}", def.name).into(),
            Some(def) => format!("Alter: Synonym: {}", def.name).into(),
            None => "Create: Synonym".into(),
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

impl Render for SynonymForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pages = self.pages();
        let selected = pages
            .iter()
            .position(|page| *page == self.page)
            .unwrap_or(0);
        let page = match self.page {
            Page::General => self.render_general(cx),
            Page::Permissions => match &self.permissions {
                Some(permissions) => permissions.clone().into_any_element(),
                None => div().into_any_element(),
            },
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
                        TabBar::new("synonym-pages")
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
