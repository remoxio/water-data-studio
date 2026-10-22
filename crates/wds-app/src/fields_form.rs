//! Create and Alter of the objects a dialect describes by fields alone:
//! Oracle's directories, profiles and scheduler jobs. Their Drop is the
//! dialect's command.

use std::collections::BTreeMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;
use wds_catalog::accounts::{Setting, SettingKind};
use wds_catalog::{Dialect, Folder, Node, Row};

use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::table_form::{Choice, choice, picked};
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// A list's field left unset.
const UNSET: &str = "<Default>";

/// An object of a folder the dialect describes by fields, or the folder;
/// `db` is where the statements run.
pub struct FieldsTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    pub folder: Folder,
    pub schema: String,
    pub name: Option<String>,
}

fn reload(
    target: &FieldsTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let folder = target.folder;
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            |node| {
                matches!(node, Node::Folder { folder: f, .. } if *f == folder)
                    || folder == Folder::Tablespaces && matches!(node, Node::Tablespaces)
            },
            window,
            cx,
        )
    });
}

/// DROP, where the dialect has no command for it; asks first.
pub fn drop(
    target: FieldsTarget,
    servers: WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let noun = target.folder.singular();
    let question = format!(
        "Are you sure you want to DROP the {} {name}?",
        noun.to_lowercase()
    );
    Message::question(format!("Drop {noun}"), question).ask(
        window,
        cx,
        move |answer, window, cx| {
            if answer != Some(0) {
                return;
            }
            let quote = cx.global::<Options>().quote(target.dialect);
            let sql = target.dialect.forms().drop_with_fields(
                target.folder,
                &target.schema,
                &name,
                quote,
            );
            let (server, db) = (target.server.clone(), target.db.clone());
            let Ok(done) = servers.update(cx, |servers, _| servers.execute(&server, &db, sql))
            else {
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
        },
    );
}

/// Reads the lists, and the object for Alter, then opens the form.
pub fn open(
    target: FieldsTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    read_only: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let reads =
        target
            .dialect
            .forms()
            .field_reads(target.folder, &target.schema, target.name.as_deref());
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, reads)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => {
                        let title =
                            format!("{} {}", verb(&target, read_only), target.folder.singular());
                        return Message::error(title, err).show(window, cx);
                    }
                };
                let form =
                    cx.new(|cx| FieldsForm::new(target, rows, read_only, servers, window, cx));
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

fn verb(target: &FieldsTarget, read_only: bool) -> &'static str {
    match (&target.name, read_only) {
        (None, _) => "Create",
        (_, true) => "Properties of",
        _ => "Alter",
    }
}

enum State {
    Choice(Choice),
    Check(bool),
    Text(Entity<InputState>),
}

pub struct FieldsForm {
    servers: WeakEntity<ServersPanel>,
    target: FieldsTarget,
    name: Entity<InputState>,
    /// Alter's values as read.
    original: Option<BTreeMap<String, String>>,
    fields: Vec<(Setting, State)>,
    preview: Entity<EditorState>,
    read_only: bool,
    page: usize,
    running: bool,
}

const GENERAL: usize = 0;
const PREVIEW_SQL: usize = 1;

impl FieldsForm {
    fn new(
        target: FieldsTarget,
        rows: Vec<Vec<Row>>,
        read_only: bool,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = target.dialect.forms().fields(target.folder);
        let original = target
            .name
            .as_ref()
            .map(|_| wds_catalog::forms::setting_values(settings, &rows));
        let values = original.clone().unwrap_or_default();
        let list = |ix: usize| -> Vec<SharedString> {
            rows.get(ix)
                .map(|rows| {
                    rows.iter()
                        .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                        .collect()
                })
                .unwrap_or_default()
        };
        let fields = settings
            .iter()
            .map(|setting| {
                let value = values.get(setting.key).cloned().unwrap_or_default();
                let state = match setting.kind {
                    SettingKind::Choice(ix) => {
                        let mut items = vec![SharedString::from(UNSET)];
                        items.extend(list(ix));
                        // One the list lacks stays as it is.
                        if !value.is_empty() && !items.iter().any(|i| i.as_ref() == value) {
                            items.push(value.clone().into());
                        }
                        let current = if value.is_empty() { UNSET } else { &value };
                        State::Choice(choice(&items, current, window, cx))
                    }
                    SettingKind::Check => State::Check(value == "1"),
                    SettingKind::Text(placeholder) => State::Text(cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(placeholder)
                            .default_value(value)
                    })),
                };
                (*setting, state)
            })
            .collect();
        let noun = target.folder.singular().to_lowercase();
        let name = target.name.clone().unwrap_or_default();
        Self {
            name: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(format!("Name of the new {noun}"))
                    .default_value(name)
            }),
            original,
            fields,
            preview: sql_editor("", target.dialect, window, cx),
            servers,
            target,
            read_only,
            page: GENERAL,
            running: false,
        }
    }

    fn values(&self, cx: &App) -> BTreeMap<String, String> {
        self.fields
            .iter()
            .filter_map(|(setting, state)| {
                let value = match state {
                    State::Choice(choice) => picked(choice, cx),
                    State::Check(true) => "1".to_owned(),
                    State::Check(false) => String::new(),
                    State::Text(input) => input.read(cx).value().trim().to_owned(),
                };
                (!value.is_empty() && value != UNSET).then(|| (setting.key.to_owned(), value))
            })
            .collect()
    }

    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err(format!("Required: {} name", self.target.folder.singular()));
        }
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        let (folder, schema) = (self.target.folder, &self.target.schema);
        let values = self.values(cx);
        Ok(match (&self.original, &self.target.name) {
            (Some(original), Some(old_name)) => {
                forms.alter_with_fields(folder, schema, old_name, &name, original, &values, quote)
            }
            _ => forms.create_with_fields(folder, schema, &name, &values, quote),
        })
    }

    fn show_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == PREVIEW_SQL {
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

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let title = self.title(cx);
        let statements = match self.statements(cx) {
            Ok(statements) if statements.is_empty() => {
                return Message::warning(title, "No changes have been made.").show(window, cx);
            }
            Ok(statements) => statements,
            Err(missing) => return Message::warning(title, missing).show(window, cx),
        };
        let (server, db) = (self.target.server.clone(), self.target.db.clone());
        let servers = self.servers.clone();
        // One transaction, or each on its own where the server wants that.
        let apart = self
            .target
            .dialect
            .forms()
            .fields_autocommit(self.target.folder);
        self.running = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Ok(());
            if apart {
                for sql in statements {
                    let Ok(done) =
                        servers.update(cx, |servers, _| servers.execute(&server, &db, sql))
                    else {
                        return;
                    };
                    result = done.await;
                    if result.is_err() {
                        break;
                    }
                }
            } else {
                let Ok(done) = servers.update(cx, |servers, _| {
                    servers.execute_all(&server, &db, statements)
                }) else {
                    return;
                };
                result = done.await;
            }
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
        let ro = self.read_only;
        let forms = self.target.dialect.forms();
        let renames = forms.renames_with_fields(self.target.folder);
        // What only Create sets.
        let fixed = |key: &str| {
            self.original.is_some() && forms.fixed_fields(self.target.folder).contains(&key)
        };
        let named = self.original.is_none() || renames && !ro;
        v_flex()
            .size_full()
            .gap_2()
            .child(field("Name:", Input::new(&self.name).disabled(!named)))
            .children(self.fields.iter().map(|(setting, state)| {
                match state {
                    State::Choice(choice) => field(
                        setting.label,
                        Select::new(choice).disabled(ro || fixed(setting.key)),
                    )
                    .into_any_element(),
                    State::Text(input) => field(
                        setting.label,
                        Input::new(input).disabled(ro || fixed(setting.key)),
                    )
                    .into_any_element(),
                    State::Check(checked) => {
                        let key = setting.key;
                        h_flex()
                            .pt_1()
                            .child(
                                Checkbox::new(SharedString::from(format!("field-{key}")))
                                    .label(setting.label)
                                    .checked(*checked)
                                    .disabled(ro || fixed(key))
                                    .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                        for (s, state) in &mut this.fields {
                                            if s.key == key {
                                                *state = State::Check(*checked);
                                            }
                                        }
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                    }
                }
            }))
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for FieldsForm {}

impl Focusable for FieldsForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for FieldsForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        let noun = self.target.folder.singular();
        match &self.target.name {
            Some(name) if self.read_only => format!("Properties: {noun}: {name}").into(),
            Some(name) => format!("Alter: {noun}: {name}").into(),
            None => format!("Create: {noun}").into(),
        }
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.read_only && self.statements(cx).is_ok_and(|s| !s.is_empty())
    }
}

impl Render for FieldsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            PREVIEW_SQL => v_flex()
                .size_full()
                .gap_1()
                .child(div().text_sm().child("SQL Preview"))
                .child(Editor::new(&self.preview).readonly(true).flex_1())
                .into_any_element(),
            _ => self.render_general(cx),
        };
        let action = if self.original.is_some() {
            "Alter"
        } else {
            "Create"
        };
        let mut tabs = TabBar::new("fields-pages")
            .underline()
            .selected_index(self.page)
            .child(
                Tab::new()
                    .prefix(Icon::new(AppIcon::FileCode).small())
                    .label("General"),
            );
        if !self.read_only {
            tabs = tabs.child(
                Tab::new()
                    .prefix(Icon::new(AppIcon::FileCode).small())
                    .label("Preview SQL"),
            );
        }
        let mut bar = button_bar(cx);
        if !self.read_only {
            bar = bar.child(
                Button::new("run")
                    .primary()
                    .icon(AppIcon::Check)
                    .label(action)
                    .loading(self.running)
                    .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
            );
        }
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_3()
                    .child(tabs.on_click(
                        cx.listener(|this, ix: &usize, window, cx| this.show_page(*ix, window, cx)),
                    ))
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(
                bar.child(
                    Button::new("close")
                        .outline()
                        .label("Close")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::Close))),
                ),
            )
    }
}
