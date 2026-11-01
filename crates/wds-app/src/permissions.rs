//! Privilege grids, and the column permissions of one grantee on a table.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::Dialect;
use wds_catalog::table::{ColumnGrant, Grant, Privilege};

use crate::connections::Connections;
use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::message::{Message, SQL_FAILED};
use crate::options::Options;
use crate::register_dialog::field;
use crate::servers::ServerId;
use crate::sql_highlighter;
use crate::table_form::{Choice, choice};
use crate::toolbar;
use crate::work_area::{Document, DocumentEvent, WorkArea, button_bar};

pub const PRIVILEGE_WIDTH: f32 = 90.;

/// Wide enough for the privilege's name on one line.
pub fn privilege_width(privilege: Privilege) -> f32 {
    (privilege.label().len() as f32 * 7.5 + 24.).max(PRIVILEGE_WIDTH)
}

/// Not granted, granted, granted with grant option, then not granted again.
pub fn cycle(privileges: &mut BTreeMap<Privilege, bool>, privilege: Privilege) {
    match privileges.get(&privilege).copied() {
        None => {
            privileges.insert(privilege, false);
        }
        Some(false) => {
            privileges.insert(privilege, true);
        }
        Some(true) => {
            privileges.remove(&privilege);
        }
    }
}

/// What a privilege's cell shows: granted or not, and what Alter changes.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Granted,
    GrantedWithOption,
    NotGranted,
    ToGrant,
    ToGrantWithOption,
    ToRevoke,
}

impl Shown {
    const ALL: [Shown; 6] = [
        Shown::Granted,
        Shown::GrantedWithOption,
        Shown::NotGranted,
        Shown::ToGrant,
        Shown::ToGrantWithOption,
        Shown::ToRevoke,
    ];

    /// `now` and `before` are `Some(with grant option)` when granted.
    /// Dropping only the grant option counts as To grant.
    fn of(now: Option<bool>, before: Option<bool>) -> Self {
        match (now, before) {
            (None, None) => Shown::NotGranted,
            (None, Some(_)) => Shown::ToRevoke,
            (Some(option), before) if Some(option) == before => {
                if option {
                    Shown::GrantedWithOption
                } else {
                    Shown::Granted
                }
            }
            (Some(true), _) => Shown::ToGrantWithOption,
            (Some(false), _) => Shown::ToGrant,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Shown::Granted => "Granted",
            Shown::GrantedWithOption => "Granted with grant option",
            Shown::NotGranted => "Not granted",
            Shown::ToGrant => "To grant",
            Shown::ToGrantWithOption => "To grant with grant option",
            Shown::ToRevoke => "To revoke",
        }
    }

    fn icon(self, cx: &App) -> Icon {
        let theme = cx.theme();
        let (icon, color) = match self {
            Shown::Granted => (AppIcon::ShieldCheck, theme.green),
            Shown::GrantedWithOption => (AppIcon::ShieldStar, theme.cyan),
            Shown::NotGranted => (AppIcon::ShieldOff, theme.muted_foreground),
            Shown::ToGrant => (AppIcon::ShieldPlus, theme.blue),
            Shown::ToGrantWithOption => (AppIcon::ShieldUp, theme.blue),
            Shown::ToRevoke => (AppIcon::ShieldX, theme.red),
        };
        Icon::new(icon)
            .with_size(Size::Size(px(toolbar::ICON)))
            .text_color(color)
    }
}

/// A privilege's cell content: `now` and `before` are `Some(with grant
/// option)` when granted. Hovering it names the privilege and its state.
pub fn privilege_cell(
    id: impl Into<ElementId>,
    privilege: Privilege,
    now: Option<bool>,
    before: Option<bool>,
    cx: &App,
) -> Stateful<Div> {
    let shown = Shown::of(now, before);
    let hint = SharedString::from(format!("{}: {}", privilege.label(), shown.label()));
    h_flex()
        .id(id)
        .size_full()
        .justify_center()
        .cursor_pointer()
        .child(shown.icon(cx))
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
}

/// What the cells' icons mean.
pub fn legend(cx: &App) -> Div {
    let item = |shown: Shown| {
        h_flex()
            .w(px(220.))
            .gap_1()
            .child(shown.icon(cx))
            .child(shown.label())
    };
    let [granted, option, none, grant, grant_option, revoke] = Shown::ALL;
    v_flex()
        .gap_1()
        .text_sm()
        .child(
            h_flex()
                .child(item(granted))
                .child(item(option))
                .child(item(none)),
        )
        .child(
            h_flex()
                .child(item(grant))
                .child(item(grant_option))
                .child(item(revoke)),
        )
}

type ColumnsHandler = Rc<dyn Fn(&str, bool, &mut Window, &mut App)>;

/// The Permissions page of a table or view form: the users' or groups'
/// privileges, a column each; a click cycles one, changes are highlighted.
pub struct GrantsEditor {
    /// Role names, with whether they can log in.
    roles: Vec<(SharedString, bool)>,
    privileges: &'static [Privilege],
    original: Vec<Grant>,
    grants: Vec<Grant>,
    /// Users (roles that log in), else groups.
    users: bool,
    grantee_type: Choice,
    search: Entity<InputState>,
    grid: Entity<GridState>,
    read_only: bool,
    /// Shows the selected grantee's column privileges (grantee, user).
    on_columns: Option<ColumnsHandler>,
    _subscriptions: [Subscription; 2],
}

impl GrantsEditor {
    pub fn new(
        roles: Vec<(SharedString, bool)>,
        privileges: &'static [Privilege],
        grants: Vec<Grant>,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grantee_type = choice(&["Users".into(), "Roles".into()], "Users", window, cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscriptions = [
            cx.subscribe(&grantee_type, |this, select, _: &SelectEvent<_>, cx| {
                this.users = select.read(cx).selected_value().map(|v| v.as_ref()) != Some("Roles");
                this.grid.update(cx, |grid, cx| grid.clear(cx));
                cx.notify();
            }),
            cx.subscribe(&search, |this, _, _: &InputEvent, cx| {
                this.grid.update(cx, |grid, cx| grid.clear(cx));
                cx.notify();
            }),
        ];
        Self {
            roles,
            privileges,
            original: grants.clone(),
            grants,
            users: true,
            grantee_type,
            search,
            grid: cx.new(GridState::new),
            read_only,
            on_columns: None,
            _subscriptions: subscriptions,
        }
    }

    /// Adds the "Columns..." tool.
    pub fn on_columns(&mut self, handler: impl Fn(&str, bool, &mut Window, &mut App) + 'static) {
        self.on_columns = Some(Rc::new(handler));
    }

    pub fn grants(&self) -> &[Grant] {
        &self.grants
    }

    /// Shows the grants without changing them.
    pub fn set_read_only(&mut self) {
        self.read_only = true;
    }

    /// The grantees listed: users or groups, matching the search.
    fn grantees(&self, cx: &App) -> Vec<SharedString> {
        let search = self.search.read(cx).value().to_lowercase();
        self.roles
            .iter()
            .filter(|(_, login)| *login == self.users)
            .filter(|(name, _)| search.is_empty() || name.to_lowercase().contains(&search))
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn cycle_privilege(&mut self, grantee: &str, privilege: Privilege, cx: &mut Context<Self>) {
        let ix = match self
            .grants
            .iter()
            .position(|grant| grant.grantee == grantee)
        {
            Some(ix) => ix,
            None => {
                self.grants.push(Grant {
                    grantee: grantee.to_owned(),
                    ..Default::default()
                });
                self.grants.len() - 1
            }
        };
        cycle(&mut self.grants[ix].privileges, privilege);
        self.grants.retain(|grant| !grant.privileges.is_empty());
        cx.notify();
    }
}

impl Render for GrantsEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = if self.users {
            AppIcon::User
        } else {
            AppIcon::Users
        };
        let grantees = self.grantees(cx);
        let rows = grantees.iter().map(|grantee| {
            let state = |grants: &[Grant], privilege| {
                grants
                    .iter()
                    .find(|grant| grant.grantee == grantee.as_ref())
                    .and_then(|grant| grant.privileges.get(&privilege).copied())
            };
            let mut cells = vec![
                Cell::new(Icon::new(icon).small(), ""),
                Cell::text(grantee.clone()),
            ];
            for &privilege in self.privileges {
                let grantee = grantee.clone();
                let (now, before) = (
                    state(&self.grants, privilege),
                    state(&self.original, privilege),
                );
                cells.push(Cell::new(
                    privilege_cell(
                        SharedString::from(format!("{grantee}-{}", privilege.keyword())),
                        privilege,
                        now,
                        before,
                        cx,
                    )
                    .when(!self.read_only, |cell| {
                        cell.on_click(cx.listener(move |this, _, _, cx| {
                            this.cycle_privilege(&grantee, privilege, cx)
                        }))
                    }),
                    Shown::of(now, before).label(),
                ));
            }
            cells
        });
        let mut grid = EditGrid::new("grantees", &self.grid)
            .column("", 28.)
            .column(if self.users { "User" } else { "Role" }, 180.);
        for privilege in self.privileges {
            grid = grid.column(privilege.label(), privilege_width(*privilege));
        }
        let mut grid = grid.rows(rows);
        if let Some(on_columns) = self.on_columns.clone() {
            let selected = self
                .grid
                .read(cx)
                .selected_row()
                .and_then(|row| grantees.get(row).cloned());
            let user = self.users;
            grid = grid.tool(
                tool_button("column-permissions", AppIcon::Columns3, "Columns...")
                    .tooltip("The selected grantee's permissions on each column")
                    .disabled(self.read_only || selected.is_none())
                    .on_click(move |_, window, cx| {
                        if let Some(grantee) = &selected {
                            on_columns(grantee, user, window, cx);
                        }
                    }),
            );
        }
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child("Permissions for Grantee Type:")
                    .child(
                        div()
                            .w(px(140.))
                            .child(Select::new(&self.grantee_type).small()),
                    )
                    .child(div().flex_1())
                    .child(div().w(px(220.)).child(Input::new(&self.search).small())),
            )
            .child(grid.flex_1())
            .child(h_flex().child(div().flex_1()).child(legend(cx)))
    }
}

/// Whose permissions on which table.
pub struct Target {
    pub dialect: Dialect,
    pub server: ServerId,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub grantee: String,
    /// A user, else a group.
    pub user: bool,
}

/// Reads the grantee's column privileges, then opens them in a new tab.
pub fn open(
    servers: WeakEntity<Connections>,
    work_area: WeakEntity<WorkArea>,
    target: Target,
    window: &mut Window,
    cx: &mut App,
) {
    let params = vec![
        target.schema.clone(),
        target.table.clone(),
        target.grantee.clone(),
    ];
    let Ok(done) = servers.update(cx, |servers, _| {
        servers.query_all(
            &target.server,
            &target.database,
            vec![(target.dialect.forms().column_grants(), params)],
        )
    }) else {
        return;
    };
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            let _ = cx.update(|window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(err) => return Message::error("Column Permissions", err).show(window, cx),
                };
                let original = target.dialect.forms().column_grant_list(&rows[0]);
                let form =
                    cx.new(|cx| ColumnPermissionsForm::new(servers, target, original, window, cx));
                let _ = work_area.update(cx, |area, cx| area.open(form, window, cx));
            });
        })
        .detach();
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    PreviewSql,
}

pub struct ColumnPermissionsForm {
    servers: WeakEntity<Connections>,
    target: Target,
    original: Vec<ColumnGrant>,
    /// One per column, in the table's order.
    grants: Vec<ColumnGrant>,
    page: Page,
    grid: Entity<GridState>,
    grantee_field: Entity<InputState>,
    table_field: Entity<InputState>,
    preview: Entity<EditorState>,
    running: bool,
}

impl ColumnPermissionsForm {
    fn new(
        servers: WeakEntity<Connections>,
        target: Target,
        original: Vec<ColumnGrant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grants = target
            .columns
            .iter()
            .map(|column| {
                original
                    .iter()
                    .find(|grant| grant.column == *column)
                    .cloned()
                    .unwrap_or_else(|| ColumnGrant {
                        column: column.clone(),
                        ..Default::default()
                    })
            })
            .collect();
        let read_only = |value: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let grantee_field = read_only(target.grantee.clone(), window, cx);
        let table_field = read_only(format!("{}.{}", target.schema, target.table), window, cx);
        let preview = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, Some(target.dialect), cx);
            editor
        });
        Self {
            servers,
            target,
            original,
            grants,
            page: Page::General,
            grid: cx.new(GridState::new),
            grantee_field,
            table_field,
            preview,
            running: false,
        }
    }

    fn statements(&self, cx: &App) -> Vec<String> {
        let target = &self.target;
        target.dialect.forms().alter_column_grants(
            &target.schema,
            &target.table,
            &target.grantee,
            &self.original,
            &self.grants,
            cx.global::<Options>().quote(target.dialect),
        )
    }

    fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::PreviewSql {
            let statements = self.statements(cx);
            let sql = if statements.is_empty() {
                "/* No changes have been made */".to_owned()
            } else {
                let separator = cx.global::<Options>().separator(self.target.dialect);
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
        let (server, database) = (self.target.server.clone(), self.target.database.clone());
        let Ok(done) = self.servers.update(cx, |servers, _| {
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

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut grid = EditGrid::new("columns", &self.grid)
            .column("", 28.)
            .column("Column", 200.);
        let privileges = self.target.dialect.forms().column_privileges();
        for privilege in privileges {
            grid = grid.column(privilege.label(), privilege_width(*privilege));
        }
        let rows = self.grants.iter().enumerate().map(|(ix, grant)| {
            let before = self
                .original
                .iter()
                .find(|o| o.column == grant.column)
                .map(|o| &o.privileges);
            let mut cells = vec![
                Cell::new(Icon::new(AppIcon::Columns3).small(), ""),
                Cell::text(grant.column.clone()),
            ];
            for &privilege in privileges {
                let now = grant.privileges.get(&privilege).copied();
                let was = before.and_then(|privileges| privileges.get(&privilege).copied());
                cells.push(Cell::new(
                    privilege_cell(
                        SharedString::from(format!("{ix}-{}", privilege.keyword())),
                        privilege,
                        now,
                        was,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cycle(&mut this.grants[ix].privileges, privilege);
                        cx.notify();
                    })),
                    Shown::of(now, was).label(),
                ));
            }
            cells
        });
        let roles = self.target.dialect.catalog().roles_label(false, false);
        let grantee = if self.target.user {
            "User:".to_owned()
        } else {
            format!("{}:", roles.trim_end_matches('s'))
        };
        v_flex()
            .size_full()
            .gap_2()
            .child(field(
                grantee,
                Input::new(&self.grantee_field).disabled(true),
            ))
            .child(field(
                "Table:",
                Input::new(&self.table_field).disabled(true),
            ))
            .child(grid.rows(rows).flex_1())
            .child(h_flex().child(div().flex_1()).child(legend(cx)))
            .into_any_element()
    }
}

impl EventEmitter<DocumentEvent> for ColumnPermissionsForm {}

impl Focusable for ColumnPermissionsForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.grantee_field.read(cx).focus_handle(cx)
    }
}

impl Document for ColumnPermissionsForm {
    fn server(&self) -> Option<&ServerId> {
        Some(&self.target.server)
    }

    fn title(&self, _: &App) -> SharedString {
        format!(
            "Alter: Column Permissions: {} on {}",
            self.target.grantee, self.target.table
        )
        .into()
    }

    fn has_changes(&self, cx: &App) -> bool {
        !self.statements(cx).is_empty()
    }
}

impl Render for ColumnPermissionsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            Page::General => self.render_general(cx),
            Page::PreviewSql => v_flex()
                .size_full()
                .gap_1()
                .child(div().text_sm().child("SQL Preview"))
                .child(Editor::new(&self.preview).readonly(true).flex_1())
                .into_any_element(),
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
                        TabBar::new("column-permission-pages")
                            .underline()
                            .selected_index(match self.page {
                                Page::General => 0,
                                Page::PreviewSql => 1,
                            })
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
                                let page = if *ix == 0 {
                                    Page::General
                                } else {
                                    Page::PreviewSql
                                };
                                this.show_page(page, window, cx);
                            })),
                    )
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(
                button_bar(cx)
                    .child(
                        Button::new("run")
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
