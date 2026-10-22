//! Create and Alter of tablespaces: owner, directory, the planner's
//! options, comment and Alter's permissions. CREATE runs on its own, as
//! the server makes no tablespace in a transaction. Drop asks first.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::select::Select;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::forms::TablespaceDef;
use wds_catalog::{Dialect, Folder, Node};

use crate::grid::{Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::permissions::GrantsEditor;
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::table_form::{Choice, choice, input, picked};
use crate::view_form::sql_editor;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// A tablespace, or the folder that lists them; `db` is where the
/// statements run.
pub struct TablespaceTarget {
    pub server: String,
    pub dialect: Dialect,
    pub db: String,
    pub name: Option<String>,
}

fn reload(
    target: &TablespaceTarget,
    servers: &WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &target.server,
            |node| matches!(node, Node::Tablespaces),
            window,
            cx,
        )
    });
}

/// Reads the roles, and the tablespace for Alter, then opens the form.
pub fn open(
    target: TablespaceTarget,
    servers: Entity<ServersPanel>,
    work_area: &Entity<WorkArea>,
    read_only: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let forms = target.dialect.forms();
    let mut queries = vec![forms.table_lists("").swap_remove(2)];
    if let Some(name) = &target.name {
        queries.extend(forms.tablespace_reads(name));
    }
    let done = servers.update(cx, |servers, _| {
        servers.query_all(&target.server, &target.db, queries)
    });
    let servers = servers.downgrade();
    let work_area = work_area.downgrade();
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let title = match (&target.name, read_only) {
                    (None, _) => "Create Tablespace",
                    (_, true) => "Tablespace Properties",
                    _ => "Alter Tablespace",
                };
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let text = |row: &wds_catalog::Row, ix: usize| {
                    row.get(ix).cloned().flatten().unwrap_or_default()
                };
                let roles: Vec<(SharedString, bool)> = rows[0]
                    .iter()
                    .map(|row| (text(row, 0).into(), text(row, 1) == "1"))
                    .collect();
                let original = match &target.name {
                    Some(name) => match forms.tablespace_def(name, &rows[1..]) {
                        Some(def) => Some(def),
                        None => {
                            let text = format!("The tablespace {name} no longer exists.");
                            return Message::error(title, text).show(window, cx);
                        }
                    },
                    None => None,
                };
                let form = cx.new(|cx| {
                    let form = TablespaceForm::new(target, original, roles, servers, window, cx);
                    if read_only { form.shown_only(cx) } else { form }
                });
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

pub fn drop(
    target: TablespaceTarget,
    servers: WeakEntity<ServersPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(name) = target.name.clone() else {
        return;
    };
    let question = format!("Are you sure you want to DROP the tablespace {name}?");
    Message::question("Drop Tablespace", question).ask(window, cx, move |answer, window, cx| {
        if answer != Some(0) {
            return;
        }
        let quote = cx.global::<Options>().quote(target.dialect);
        let sql = target.dialect.forms().drop_tablespace(&name, quote);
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
    Options,
    Comments,
    Permissions,
    PreviewSql,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Options => "Options",
            Page::Comments => "Comments",
            Page::Permissions => "Permissions",
            Page::PreviewSql => "Preview SQL",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Page::General | Page::PreviewSql => AppIcon::FileCode,
            Page::Options => AppIcon::ListTree,
            Page::Comments => AppIcon::ScrollText,
            Page::Permissions => AppIcon::Shield,
        }
    }
}

pub struct TablespaceForm {
    servers: WeakEntity<ServersPanel>,
    target: TablespaceTarget,
    /// The loaded tablespace, for Alter.
    original: Option<TablespaceDef>,
    name: Entity<InputState>,
    owner: Choice,
    location: Entity<InputState>,
    options: Vec<(String, Entity<InputState>)>,
    options_grid: Entity<GridState>,
    comment: Entity<EditorState>,
    /// Alter's Permissions page.
    permissions: Option<Entity<GrantsEditor>>,
    preview: Entity<EditorState>,
    /// Properties: shown, not altered.
    read_only: bool,
    page: Page,
    running: bool,
}

impl TablespaceForm {
    fn new(
        target: TablespaceTarget,
        original: Option<TablespaceDef>,
        roles: Vec<(SharedString, bool)>,
        servers: WeakEntity<ServersPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let forms = target.dialect.forms();
        let def = original.clone().unwrap_or_default();
        let name = match &original {
            Some(def) => input(&def.name, window, cx),
            None => {
                cx.new(|cx| InputState::new(window, cx).placeholder("Name of the new tablespace"))
            }
        };
        let mut owners: Vec<SharedString> = vec!["".into()];
        owners.extend(roles.iter().map(|(name, _)| name.clone()));
        let owner = choice(&owners, &def.owner, window, cx);
        let location = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("A directory the server owns, on the server's machine")
                .default_value(def.location.clone())
        });
        let options = forms
            .tablespace_options()
            .iter()
            .map(|option| {
                let value = def
                    .options
                    .iter()
                    .find(|(k, _)| k == option)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                let entry = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("The server's default")
                        .default_value(value)
                });
                ((*option).to_owned(), entry)
            })
            .collect();
        let permissions = original.as_ref().map(|def| {
            let privileges = forms.privileges(Folder::Tablespaces);
            let grants = def.grants.clone();
            cx.new(|cx| GrantsEditor::new(roles, privileges, grants, false, window, cx))
        });
        let comment = def.comment.clone();
        Self {
            name,
            owner,
            location,
            options,
            options_grid: cx.new(GridState::new),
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
        let mut pages = vec![Page::General];
        if !self.options.is_empty() {
            pages.push(Page::Options);
        }
        pages.push(Page::Comments);
        if self.permissions.is_some() {
            pages.push(Page::Permissions);
        }
        if !self.read_only {
            pages.push(Page::PreviewSql);
        }
        pages
    }

    fn current(&self, cx: &App) -> Result<TablespaceDef, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let name = text(&self.name);
        if name.is_empty() {
            return Err("Required: Tablespace name".into());
        }
        // The server's own have none.
        let location = text(&self.location);
        if location.is_empty() && self.original.is_none() {
            return Err("Required: Location".into());
        }
        Ok(TablespaceDef {
            name,
            owner: picked(&self.owner, cx),
            location,
            options: self
                .options
                .iter()
                .map(|(option, value)| (option.clone(), text(value)))
                .collect(),
            comment: self.comment.read(cx).value().trim().to_owned(),
            grants: self
                .permissions
                .as_ref()
                .map(|permissions| permissions.read(cx).grants().to_vec())
                .unwrap_or_default(),
        })
    }

    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let current = self.current(cx)?;
        let quote = cx.global::<Options>().quote(self.target.dialect);
        let forms = self.target.dialect.forms();
        Ok(match &self.original {
            Some(original) => forms.alter_tablespace(original, &current, quote),
            None => forms.create_tablespace(&current, quote),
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

    /// Create's first statement on its own, then the rest in a transaction.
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
        let first = self.original.is_none().then(|| statements.remove(0));
        let (server, db) = (self.target.server.clone(), self.target.db.clone());
        let servers = self.servers.clone();
        self.running = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Ok(());
            if let Some(first) = first {
                let Ok(done) =
                    servers.update(cx, |servers, _| servers.execute(&server, &db, first))
                else {
                    return;
                };
                result = done.await;
            }
            if result.is_ok() && !statements.is_empty() {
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

    fn render_general(&self) -> AnyElement {
        let altering = self.original.is_some();
        let ro = self.read_only;
        v_flex()
            .size_full()
            .gap_2()
            .child(field("Name:", Input::new(&self.name).disabled(ro)))
            .child(field("Owner:", Select::new(&self.owner).disabled(ro)))
            .child(field(
                "Location:",
                Input::new(&self.location).disabled(ro || altering),
            ))
            .into_any_element()
    }

    fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let ro = self.read_only;
        let rows = self
            .options
            .iter()
            .map(|(option, value)| vec![Cell::text(option.clone()), Cell::input(value, ro, cx)]);
        EditGrid::new("tablespace-options", &self.options_grid)
            .column("Option", 260.)
            .column("Value", 240.)
            .rows(rows)
            .editable(!ro)
            .size_full()
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for TablespaceForm {}

impl Focusable for TablespaceForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for TablespaceForm {
    fn server(&self) -> Option<&str> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(def) if self.read_only => format!("Properties: Tablespace: {}", def.name).into(),
            Some(def) => format!("Alter: Tablespace: {}", def.name).into(),
            None => "Create: Tablespace".into(),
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

impl Render for TablespaceForm {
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
            Page::General => self.render_general(),
            Page::Options => self.render_options(cx),
            Page::Comments => editor("Tablespace Comments", &self.comment, self.read_only),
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
                        TabBar::new("tablespace-pages")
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
