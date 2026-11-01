//! Alter Database: the settings the dialect changes, each statement run
//! on its own from another database.

use std::collections::BTreeMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;
use wds_catalog::accounts::{Setting, SettingKind};
use wds_catalog::{Dialect, Node, Row};

use crate::connections::Connections;
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::table_form::{Choice, choice, picked};
use crate::tree_menu::Target as TreeTarget;
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// A list's setting left as the server has it.
const UNCHANGED: &str = "<Default>";

enum State {
    Choice(Choice),
    Check(bool),
    Text(Entity<InputState>),
}

pub struct AlterDatabaseForm {
    servers: WeakEntity<Connections>,
    dialect: Dialect,
    server: ServerId,
    database: String,
    /// Where the statements run: not the database itself.
    run_in: String,
    original: BTreeMap<String, String>,
    settings: Vec<(Setting, State)>,
    preview: Entity<EditorState>,
    page: usize,
    running: bool,
    focus: FocusHandle,
}

const GENERAL: usize = 0;
const PREVIEW_SQL: usize = 1;

impl AlterDatabaseForm {
    /// `rows` are the dialect's database setting reads.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        servers: WeakEntity<Connections>,
        dialect: Dialect,
        server: ServerId,
        database: String,
        run_in: String,
        rows: Vec<Vec<Row>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = dialect.forms().database_settings();
        let original = wds_catalog::forms::setting_values(settings, &rows);
        let list = |ix: usize| -> Vec<SharedString> {
            rows.get(ix)
                .map(|rows| {
                    rows.iter()
                        .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
                        .collect()
                })
                .unwrap_or_default()
        };
        let settings = settings
            .iter()
            .map(|setting| {
                let value = original.get(setting.key).cloned().unwrap_or_default();
                let state = match setting.kind {
                    SettingKind::Choice(ix) => {
                        let mut items = vec![SharedString::from(UNCHANGED)];
                        items.extend(list(ix));
                        // One the list lacks stays as it is.
                        if !value.is_empty() && !items.iter().any(|i| i.as_ref() == value) {
                            items.push(value.clone().into());
                        }
                        let current = if value.is_empty() { UNCHANGED } else { &value };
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
        Self {
            servers,
            dialect,
            server,
            database,
            run_in,
            original,
            settings,
            preview: sql_editor("", dialect, window, cx),
            page: GENERAL,
            running: false,
            focus: cx.focus_handle(),
        }
    }

    fn values(&self, cx: &App) -> BTreeMap<String, String> {
        self.settings
            .iter()
            .filter_map(|(setting, state)| {
                let value = match state {
                    State::Choice(choice) => picked(choice, cx),
                    State::Check(true) => "1".to_owned(),
                    State::Check(false) => String::new(),
                    State::Text(input) => input.read(cx).value().trim().to_owned(),
                };
                (!value.is_empty() && value != UNCHANGED).then(|| (setting.key.to_owned(), value))
            })
            .collect()
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let quote = cx.global::<Options>().quote(self.dialect);
        self.dialect
            .forms()
            .alter_database(&self.database, &self.original, &self.values(cx), quote)
    }

    fn show_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == PREVIEW_SQL {
            let statements = self.statements(cx);
            let sql = if statements.is_empty() {
                "/* No changes have been made */".to_owned()
            } else {
                wds_catalog::script(&statements, &cx.global::<Options>().separator(self.dialect))
            };
            self.preview
                .update(cx, |preview, cx| preview.set_value(sql, window, cx));
        }
        cx.notify();
    }

    /// One statement after another, stopping at a failure.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let statements = self.statements(cx);
        if statements.is_empty() {
            return Message::warning(self.title(cx), "No changes have been made.").show(window, cx);
        }
        let (server, run_in) = (self.server.clone(), self.run_in.clone());
        let servers = self.servers.clone();
        self.running = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Ok(());
            for sql in statements {
                let Ok(done) =
                    servers.update(cx, |servers, _| servers.execute(&server, &run_in, sql))
                else {
                    return;
                };
                result = done.await;
                if result.is_err() {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = false;
                cx.notify();
                match result {
                    Ok(()) => {
                        let server = this.server.clone();
                        let _ = this.servers.update(cx, |servers, cx| {
                            servers.reload(&server, &Node::Databases, cx)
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
        v_flex()
            .size_full()
            .gap_2()
            .children(self.settings.iter().map(|(setting, state)| match state {
                State::Choice(choice) => {
                    field(setting.label, Select::new(choice)).into_any_element()
                }
                State::Text(input) => field(setting.label, Input::new(input)).into_any_element(),
                State::Check(checked) => {
                    let key = setting.key;
                    h_flex()
                        .pt_1()
                        .child(
                            Checkbox::new(SharedString::from(format!("database-{key}")))
                                .label(setting.label)
                                .checked(*checked)
                                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                    for (s, state) in &mut this.settings {
                                        if s.key == key {
                                            *state = State::Check(*checked);
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                }
            }))
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for AlterDatabaseForm {}

impl Focusable for AlterDatabaseForm {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for AlterDatabaseForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn title(&self, _: &App) -> SharedString {
        format!("Alter: Database: {}", self.database).into()
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.statements(cx).is_empty()
    }
}

impl Render for AlterDatabaseForm {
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
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_3()
                    .child(
                        TabBar::new("alter-database-pages")
                            .underline()
                            .selected_index(self.page)
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::Database).small())
                                    .label("General"),
                            )
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::FileCode).small())
                                    .label("Preview SQL"),
                            )
                            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                                this.show_page(*ix, window, cx)
                            })),
                    )
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(
                button_bar(cx)
                    .child(
                        Button::new("alter")
                            .primary()
                            .icon(AppIcon::Check)
                            .label("Alter")
                            .loading(self.running)
                            .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                    )
                    .child(
                        Button::new("close")
                            .outline()
                            .label("Close")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::Close))),
                    ),
            )
    }
}

/// Reads the settings from the registered database, then opens the
/// form; its statements run in another than the one altered.
pub fn alter(
    target: TreeTarget,
    servers: &Entity<Connections>,
    work_area: &Entity<WorkArea>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(dialect) = target.dialect() else {
        return;
    };
    let (server, Node::Database { db }) = (target.server, target.node) else {
        return;
    };
    let Some(reg) = servers.read(cx).registration(&server).cloned() else {
        return;
    };
    let forms = dialect.forms();
    let reads = forms.database_setting_reads(&db);
    let run_in = forms.other_database(&reg.database, &db);
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&server, &reg.database, reads)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error("Alter Database", err).show(window, cx),
                };
                let form = cx.new(|cx| {
                    AlterDatabaseForm::new(servers, dialect, server, db, run_in, rows, window, cx)
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}
