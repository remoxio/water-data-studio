//! Create and Alter of users and roles, and their object permissions.

use std::collections::BTreeMap;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::accounts::{AccountDef, Accounts, ObjectGrant, Privileges};
use wds_catalog::table::Privilege;
use wds_catalog::{Dialect, Folder, Node, Row};

use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::permissions::{self, PRIVILEGE_WIDTH, cycle, legend, privilege_cell, privilege_width};
use crate::register_dialog::field;
use crate::servers_panel::ServersPanel;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, picked};
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

/// The server level of Database Access.
const SERVER_LEVEL: &str = "<Server>";

const GENERAL: usize = 0;
const ROLES: usize = 1;
const ACCESS: usize = 2;
const PREVIEW_SQL: usize = 3;

/// Where an account form works: its server, the database its statements
/// run in, and the dialect's accounts.
#[derive(Clone)]
pub struct Place {
    pub servers: WeakEntity<ServersPanel>,
    pub work_area: WeakEntity<WorkArea>,
    pub dialect: Dialect,
    pub server: String,
    pub database: String,
}

impl Place {
    fn accounts(&self) -> &'static dyn Accounts {
        self.dialect.accounts().expect("the dialect has accounts")
    }
}

/// The roles and databases read by [`Accounts::lists`].
pub fn lists(rows: &[Vec<Row>]) -> (Vec<String>, Vec<SharedString>) {
    let text = |row: &Row| row.first().cloned().flatten().unwrap_or_default();
    (
        rows[0].iter().map(text).collect(),
        rows[1].iter().map(|row| text(row).into()).collect(),
    )
}

pub struct AccountForm {
    place: Place,
    /// Alter: the account as loaded.
    original: Option<AccountDef>,
    role: bool,
    name: Entity<InputState>,
    host: Entity<InputState>,
    password: Entity<InputState>,
    confirm: Entity<InputState>,
    /// Every role but this one.
    all_roles: Vec<String>,
    roles: Vec<String>,
    role_search: Entity<InputState>,
    roles_grid: Entity<GridState>,
    databases: Vec<SharedString>,
    level: Choice,
    access: BTreeMap<String, Privileges>,
    access_grid: Entity<GridState>,
    preview: Entity<EditorState>,
    page: usize,
    running: bool,
    _subscriptions: Vec<Subscription>,
}

impl AccountForm {
    /// Create, when `original` is `None`; else Alter.
    pub fn new(
        place: Place,
        role: bool,
        original: Option<AccountDef>,
        roles: Vec<String>,
        databases: Vec<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let def = original.clone().unwrap_or_else(|| AccountDef {
            role,
            ..Default::default()
        });
        let placeholder = if role {
            "<NEW_ROLE_NAME>"
        } else {
            "<NEW_USER_NAME>"
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(def.name.clone())
        });
        let host = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("%")
                .default_value(def.host.clone())
        });
        let masked = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(placeholder)
            })
        };
        let unchanged = if original.is_some() { "Unchanged" } else { "" };
        let password = masked(unchanged, window, cx);
        let confirm = masked(unchanged, window, cx);
        let me = def.account();
        let all_roles = roles.into_iter().filter(|r| *r != me).collect();
        let mut levels = vec![SharedString::from(SERVER_LEVEL)];
        levels.extend(databases.iter().cloned());
        let level = choice(&levels, SERVER_LEVEL, window, cx);
        let role_search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(place.dialect), cx);
            editor
        });
        let subscriptions = vec![
            cx.subscribe(&level, |this, _, _: &SelectEvent<_>, cx| {
                this.access_grid.update(cx, |grid, cx| grid.clear(cx));
                cx.notify();
            }),
            cx.subscribe(&role_search, |this, _, _: &InputEvent, cx| {
                this.roles_grid.update(cx, |grid, cx| grid.clear(cx));
                cx.notify();
            }),
        ];
        Self {
            place,
            role,
            name,
            host,
            password,
            confirm,
            all_roles,
            roles: def.roles.clone(),
            role_search,
            roles_grid: cx.new(GridState::new),
            databases,
            level,
            access: def.access.clone(),
            access_grid: cx.new(GridState::new),
            preview,
            page: GENERAL,
            running: false,
            original,
            _subscriptions: subscriptions,
        }
    }

    fn kind(&self) -> &'static str {
        if self.role { "Role" } else { "User" }
    }

    fn hosts(&self) -> bool {
        self.place.accounts().hosts(self.role)
    }

    /// The account as the form shows it, or what is missing.
    fn current(&self, cx: &App) -> Result<AccountDef, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        let name = text(&self.name);
        if name.is_empty() {
            return Err(format!("Required: {} name", self.kind()));
        }
        let password = self.password.read(cx).value().to_string();
        if password != self.confirm.read(cx).value().as_ref() {
            return Err("The passwords do not match".into());
        }
        Ok(AccountDef {
            name,
            host: if self.hosts() {
                text(&self.host)
            } else {
                String::new()
            },
            role: self.role,
            password: if self.role { String::new() } else { password },
            roles: self.roles.clone(),
            access: self
                .access
                .iter()
                .filter(|(_, privileges)| !privileges.is_empty())
                .map(|(level, privileges)| (level.clone(), privileges.clone()))
                .collect(),
        })
    }

    fn statements(&self, cx: &App) -> Result<Vec<String>, String> {
        let def = self.current(cx)?;
        Ok(self.statements_of(&def, cx))
    }

    fn statements_of(&self, def: &AccountDef, cx: &App) -> Vec<String> {
        let accounts = self.place.accounts();
        let quote = cx.global::<Options>().quote(self.place.dialect);
        match &self.original {
            Some(original) => accounts.alter(original, def, quote),
            None => accounts.create(def, quote),
        }
    }

    fn show_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == PREVIEW_SQL {
            // The preview hides the password.
            let statements = self.current(cx).map(|mut def| {
                if !def.password.is_empty() {
                    def.password = "********".into();
                }
                self.statements_of(&def, cx)
            });
            let sql = match statements {
                Ok(statements) if statements.is_empty() => {
                    "/* No changes have been made */".to_owned()
                }
                Ok(statements) => {
                    let separator = cx.global::<Options>().separator(self.place.dialect);
                    wds_catalog::script(&statements, &separator)
                }
                Err(missing) => format!("/* {missing} */"),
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
        let statements = match self.statements(cx) {
            Ok(statements) if statements.is_empty() => {
                return Message::warning(self.title(cx), "No changes have been made.")
                    .show(window, cx);
            }
            Ok(statements) => statements,
            Err(missing) => return Message::warning(self.title(cx), missing).show(window, cx),
        };
        let Place {
            servers,
            server,
            database,
            ..
        } = self.place.clone();
        let Ok(done) = servers.update(cx, |servers, _| {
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
                        reload_security(&this.place, window, cx);
                        cx.emit(DocumentEvent::Done);
                    }
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn object_permissions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(original) = &self.original else {
            return;
        };
        let (place, account, role) = (self.place.clone(), original.account(), self.role);
        let databases = self.databases.clone();
        // A database the account has privileges on, if any.
        let first = original
            .access
            .keys()
            .find(|level| !level.is_empty())
            .cloned();
        let form = cx.new(|cx| {
            ObjectPermissionsForm::new(place, account, role, databases, first, window, cx)
        });
        let _ = self
            .place
            .work_area
            .update(cx, |area, cx| area.open(form, window, cx));
    }

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let alter = self.original.is_some();
        let name = if self.role { "Name:" } else { "User:" };
        v_flex()
            .size_full()
            .gap_2()
            .child(field(name, Input::new(&self.name).disabled(alter)))
            .when(self.hosts(), |form| {
                form.child(field("Host:", Input::new(&self.host).disabled(alter)))
            })
            .when(!self.role, |form| {
                form.child(field("Password:", Input::new(&self.password)))
                    .child(field("Confirm Password:", Input::new(&self.confirm)))
            })
            .when(alter, |form| {
                form.child(
                    h_flex().pt_2().child(
                        Button::new("object-permissions")
                            .outline()
                            .icon(AppIcon::Shield)
                            .label("Object Permissions")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.object_permissions(window, cx)
                            })),
                    ),
                )
            })
            .into_any_element()
    }

    fn render_roles(&self, cx: &mut Context<Self>) -> AnyElement {
        let search = self.role_search.read(cx).value().to_lowercase();
        let listed: Vec<String> = self
            .all_roles
            .iter()
            .filter(|role| search.is_empty() || role.to_lowercase().contains(&search))
            .cloned()
            .collect();
        let rows = listed.iter().map(|role| {
            let granted = self.roles.contains(role);
            let name = role.clone();
            let entity = cx.entity().downgrade();
            vec![
                Cell::new(Icon::new(AppIcon::Users).small(), ""),
                Cell::check(
                    SharedString::from(format!("role-{role}")),
                    granted,
                    false,
                    move |checked, _, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.roles.retain(|r| *r != name);
                            if *checked {
                                this.roles.push(name.clone());
                            }
                            cx.notify();
                        });
                    },
                ),
                Cell::text(role.clone()),
            ]
        });
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(format!(
                        "The roles the {} is granted:",
                        self.kind().to_lowercase()
                    ))
                    .child(div().flex_1())
                    .child(
                        div()
                            .w(px(220.))
                            .child(Input::new(&self.role_search).small()),
                    ),
            )
            .child(
                EditGrid::new("account-roles", &self.roles_grid)
                    .column("", 28.)
                    .column("Granted", 70.)
                    .column("Role", 260.)
                    .rows(rows)
                    .flex_1(),
            )
            .into_any_element()
    }

    fn level(&self, cx: &App) -> String {
        match picked(&self.level, cx) {
            level if level == SERVER_LEVEL => String::new(),
            level => level,
        }
    }

    fn render_access(&self, cx: &mut Context<Self>) -> AnyElement {
        let level = self.level(cx);
        let accounts = self.place.accounts();
        let privileges = if level.is_empty() {
            accounts.server_privileges()
        } else {
            accounts.database_privileges()
        };
        let original = self
            .original
            .as_ref()
            .and_then(|o| o.access.get(&level))
            .cloned()
            .unwrap_or_default();
        let current = self.access.get(&level).cloned().unwrap_or_default();
        let rows = privileges.iter().map(|&privilege| {
            let (now, before) = (
                current.get(&privilege).copied(),
                original.get(&privilege).copied(),
            );
            let level = level.clone();
            vec![
                Cell::new(Icon::new(AppIcon::KeyRound).small(), ""),
                Cell::text(privilege.keyword()),
                Cell::new(
                    privilege_cell(
                        SharedString::from(format!("access-{}", privilege.keyword())),
                        privilege,
                        now,
                        before,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cycle(this.access.entry(level.clone()).or_default(), privilege);
                        cx.notify();
                    })),
                    "",
                ),
            ]
        });
        let all = |grant: bool| {
            let level = level.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                let entry = this.access.entry(level.clone()).or_default();
                if grant {
                    for &p in privileges {
                        entry.entry(p).or_insert(false);
                    }
                } else {
                    entry.clear();
                }
                cx.notify();
            })
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(field("Database:", Select::new(&self.level)))
            .child(
                EditGrid::new("account-access", &self.access_grid)
                    .column("", 28.)
                    .column("Privilege", 240.)
                    .column("Granted", PRIVILEGE_WIDTH)
                    .tool(
                        tool_button("grant-all", AppIcon::ShieldPlus, "Grant All")
                            .on_click(all(true)),
                    )
                    .tool(
                        tool_button("revoke-all", AppIcon::ShieldX, "Revoke All")
                            .on_click(all(false)),
                    )
                    .rows(rows)
                    .flex_1(),
            )
            .child(h_flex().child(div().flex_1()).child(legend(cx)))
            .into_any_element()
    }
}

/// Reloads the Security folders after a change.
fn reload_security(place: &Place, window: &mut Window, cx: &mut App) {
    let server = place.server.clone();
    let _ = place.servers.update(cx, |servers, cx| {
        servers.reload_matching(
            &server,
            |node| matches!(node, Node::Roles { db: None, .. } | Node::Members { .. }),
            window,
            cx,
        )
    });
}

impl EventEmitter<DocumentEvent> for AccountForm {}

impl Focusable for AccountForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl Document for AccountForm {
    fn title(&self, _: &App) -> SharedString {
        match &self.original {
            Some(original) => format!("Alter: {}: {}", self.kind(), original.account()).into(),
            None => format!("Create: {}", self.kind()).into(),
        }
    }

    fn has_changes(&self, cx: &App) -> bool {
        match &self.original {
            Some(_) => self.statements(cx).is_ok_and(|s| !s.is_empty()),
            None => !self.name.read(cx).value().trim().is_empty(),
        }
    }
}

impl Render for AccountForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            ROLES => self.render_roles(cx),
            ACCESS => self.render_access(cx),
            PREVIEW_SQL => preview(&self.preview),
            _ => self.render_general(cx),
        };
        let run = if self.original.is_some() {
            "Alter"
        } else {
            "Create"
        };
        let icon = if self.role {
            AppIcon::Users
        } else {
            AppIcon::User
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
                        TabBar::new("account-pages")
                            .underline()
                            .selected_index(self.page)
                            .child(Tab::new().prefix(Icon::new(icon).small()).label("General"))
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::Users).small())
                                    .label("Roles"),
                            )
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::Database).small())
                                    .label("Database Access"),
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
                        Button::new("run")
                            .primary()
                            .label(run)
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

fn preview(editor: &Entity<EditorState>) -> AnyElement {
    v_flex()
        .size_full()
        .gap_1()
        .child(div().text_sm().child("SQL Preview"))
        .child(Editor::new(editor).readonly(true).flex_1())
        .into_any_element()
}

/// The privileges of one account on the objects of one kind in one
/// database, as loaded and as edited.
struct Loaded {
    database: String,
    kind: Folder,
    original: Vec<ObjectGrant>,
    grants: Vec<ObjectGrant>,
}

pub struct ObjectPermissionsForm {
    place: Place,
    account: String,
    role: bool,
    database: Choice,
    kind: Choice,
    /// Only objects with privileges are listed.
    granted_only: bool,
    loaded: Vec<Loaded>,
    loading: bool,
    grid: Entity<GridState>,
    preview: Entity<EditorState>,
    page: usize,
    running: bool,
    _subscriptions: Vec<Subscription>,
}

impl ObjectPermissionsForm {
    pub fn new(
        place: Place,
        account: String,
        role: bool,
        databases: Vec<SharedString>,
        first: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let first = first
            .or_else(|| databases.first().map(|d| d.to_string()))
            .unwrap_or_default();
        let database = choice(&databases, &first, window, cx);
        let kinds: Vec<SharedString> = place
            .accounts()
            .object_kinds()
            .iter()
            .map(|kind| kind.label().into())
            .collect();
        let kind = choice(&kinds, kinds.first().map_or("", |k| k.as_ref()), window, cx);
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(place.dialect), cx);
            editor
        });
        let subscriptions = [&database, &kind]
            .map(|select| {
                cx.subscribe_in(select, window, |this, _, _: &SelectEvent<_>, window, cx| {
                    this.grid.update(cx, |grid, cx| grid.clear(cx));
                    this.load(window, cx);
                })
            })
            .into();
        let mut this = Self {
            place,
            account,
            role,
            database,
            kind,
            granted_only: false,
            loaded: Vec::new(),
            loading: false,
            grid: cx.new(GridState::new),
            preview,
            page: GENERAL,
            running: false,
            _subscriptions: subscriptions,
        };
        this.load(window, cx);
        this
    }

    fn selected(&self, cx: &App) -> (String, Folder) {
        let label = picked(&self.kind, cx);
        let kind = self
            .place
            .accounts()
            .object_kinds()
            .iter()
            .copied()
            .find(|kind| kind.label() == label)
            .unwrap_or(Folder::Tables);
        (picked(&self.database, cx), kind)
    }

    fn current(&self, cx: &App) -> Option<usize> {
        let (database, kind) = self.selected(cx);
        self.loaded
            .iter()
            .position(|l| l.database == database && l.kind == kind)
    }

    /// Reads the selected objects' privileges, unless read already.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (database, kind) = self.selected(cx);
        if database.is_empty() || self.current(cx).is_some() {
            return cx.notify();
        }
        let reads = self
            .place
            .accounts()
            .object_reads(&self.account, &database, kind);
        let (server, connect) = (self.place.server.clone(), self.place.database.clone());
        let Ok(done) = self
            .place
            .servers
            .update(cx, |servers, _| servers.query_all(&server, &connect, reads))
        else {
            return;
        };
        self.loading = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                cx.notify();
                match result {
                    Ok(rows) => {
                        let grants = this.place.accounts().object_grants(&rows);
                        this.loaded.push(Loaded {
                            database,
                            kind,
                            original: grants.clone(),
                            grants,
                        });
                    }
                    Err(err) => Message::error("Object Permissions", err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let quote = cx.global::<Options>().quote(self.place.dialect);
        self.loaded
            .iter()
            .flat_map(|l| {
                self.place.accounts().alter_objects(
                    &self.account,
                    &l.database,
                    l.kind,
                    &l.original,
                    &l.grants,
                    quote,
                )
            })
            .collect()
    }

    fn show_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == 1 {
            let statements = self.statements(cx);
            let sql = if statements.is_empty() {
                "/* No changes have been made */".to_owned()
            } else {
                let separator = cx.global::<Options>().separator(self.place.dialect);
                wds_catalog::script(&statements, &separator)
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
        let statements = self.statements(cx);
        if statements.is_empty() {
            return Message::warning(self.title(cx), "No changes have been made.").show(window, cx);
        }
        let Place {
            servers,
            server,
            database,
            ..
        } = self.place.clone();
        let Ok(done) = servers.update(cx, |servers, _| {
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
                    Ok(()) => cx.emit(DocumentEvent::Done),
                    Err(err) => Message::error(SQL_FAILED, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    /// The selected table's column permissions, in a tab of their own.
    fn columns(&mut self, object: String, window: &mut Window, cx: &mut Context<Self>) {
        let (database, _) = self.selected(cx);
        let dialect = self.place.dialect;
        let reads = vec![(
            dialect.forms().table_columns(),
            vec![database.clone(), object.clone()],
        )];
        let place = self.place.clone();
        let Ok(done) = place.servers.update(cx, |servers, _| {
            servers.query_all(&place.server, &database, reads)
        }) else {
            return;
        };
        let (grantee, user) = (self.account.clone(), !self.role);
        window
            .spawn(cx, async move |cx| {
                let result = done.await;
                let _ = cx.update(|window, cx| {
                    let rows = match result {
                        Ok(rows) => rows,
                        Err(err) => {
                            return Message::error("Column Permissions", err).show(window, cx);
                        }
                    };
                    let columns = rows[0]
                        .iter()
                        .filter_map(|row| row.first().cloned().flatten())
                        .collect();
                    let target = permissions::Target {
                        dialect,
                        server: place.server.clone(),
                        database: database.clone(),
                        schema: database,
                        table: object,
                        columns,
                        grantee,
                        user,
                    };
                    permissions::open(place.servers, place.work_area, target, window, cx);
                });
            })
            .detach();
    }

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let (_, kind) = self.selected(cx);
        let privileges = self.place.accounts().object_privileges(kind);
        let current = self.current(cx);
        let loaded = current.map(|ix| &self.loaded[ix]);
        let listed: Vec<&ObjectGrant> = loaded
            .map(|l| {
                l.grants
                    .iter()
                    .filter(|g| {
                        !self.granted_only
                            || !g.privileges.is_empty()
                            || l.original
                                .iter()
                                .any(|o| o.object == g.object && !o.privileges.is_empty())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let icon = match kind {
            Folder::Views => AppIcon::Eye,
            Folder::Procedures => AppIcon::SquareTerminal,
            Folder::Functions => AppIcon::SquareFunction,
            _ => AppIcon::Table,
        };
        let rows = listed.iter().map(|grant| {
            let before = loaded
                .and_then(|l| l.original.iter().find(|o| o.object == grant.object))
                .map(|o| o.privileges.clone())
                .unwrap_or_default();
            let mut cells = vec![
                Cell::new(Icon::new(icon).small(), ""),
                Cell::text(grant.object.clone()),
            ];
            for &privilege in privileges {
                let (now, was) = (
                    grant.privileges.get(&privilege).copied(),
                    before.get(&privilege).copied(),
                );
                let object = grant.object.clone();
                cells.push(Cell::new(
                    privilege_cell(
                        SharedString::from(format!("{object}-{}", privilege.keyword())),
                        privilege,
                        now,
                        was,
                        cx,
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.cycle(&object, privilege, cx)),
                    ),
                    "",
                ));
            }
            cells
        });
        let mut grid = EditGrid::new("object-permissions", &self.grid)
            .column("", 28.)
            .column(kind.singular(), 220.);
        for privilege in privileges {
            grid = grid.column(privilege.label(), privilege_width(*privilege));
        }
        let selected = self
            .grid
            .read(cx)
            .selected_row()
            .and_then(|row| listed.get(row))
            .map(|g| g.object.clone());
        if matches!(kind, Folder::Tables | Folder::Views) {
            grid = grid.tool(
                tool_button("column-permissions", AppIcon::Columns3, "Columns...")
                    .tooltip("The account's permissions on each column of the selected table")
                    .disabled(selected.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(object) = selected.clone() {
                            this.columns(object, window, cx);
                        }
                    })),
            );
        }
        let who = if self.role { "Role:" } else { "User:" };
        v_flex()
            .size_full()
            .gap_2()
            .child(field(who, div().text_sm().child(self.account.clone())))
            .child(field("Database:", Select::new(&self.database)))
            .child(field("Objects:", Select::new(&self.kind)))
            .child(
                Checkbox::new("granted-only")
                    .label("Only objects with privileges")
                    .checked(self.granted_only)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.granted_only = *checked;
                        this.grid.update(cx, |grid, cx| grid.clear(cx));
                        cx.notify();
                    })),
            )
            .child(
                grid.rows(rows)
                    .when(self.loading, |grid| grid.editable(false))
                    .flex_1(),
            )
            .child(h_flex().child(div().flex_1()).child(legend(cx)))
            .into_any_element()
    }

    fn cycle(&mut self, object: &str, privilege: Privilege, cx: &mut Context<Self>) {
        if let Some(ix) = self.current(cx)
            && let Some(grant) = self.loaded[ix]
                .grants
                .iter_mut()
                .find(|g| g.object == object)
        {
            cycle(&mut grant.privileges, privilege);
        }
        cx.notify();
    }
}

impl EventEmitter<DocumentEvent> for ObjectPermissionsForm {}

impl Focusable for ObjectPermissionsForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.preview.read(cx).focus_handle(cx)
    }
}

impl Document for ObjectPermissionsForm {
    fn title(&self, _: &App) -> SharedString {
        format!("Alter: Object Permissions: {}", self.account).into()
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.statements(cx).is_empty()
    }
}

impl Render for ObjectPermissionsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = if self.page == 1 {
            preview(&self.preview)
        } else {
            self.render_general(cx)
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
                        TabBar::new("object-permission-pages")
                            .underline()
                            .selected_index(self.page)
                            .child(
                                Tab::new()
                                    .prefix(Icon::new(AppIcon::Shield).small())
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
                        Button::new("run")
                            .primary()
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
