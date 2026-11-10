//! Tools › Data Compare: two tables or queries, their rows matched by key
//! columns, and the script that makes one side like the other. These are
//! the steps that set a compare up, which save as a task file, and the run
//! that reads both sides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use futures::FutureExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::data_compare::{
    self as rows, Comparison, Direction, Statements, TableColumn, primary_key, table_columns,
};
use wds_catalog::scripts::Reads;
use wds_catalog::{Dialect, Row};
use wds_jdbc::ResultTable;
use wds_service::data_compare;
pub use wds_service::data_compare::Read;
use wds_service::reader::{Pending, Reader};

use crate::connections::{Connections, LoginAs};
use crate::data_compare_view::DataCompareView;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::pick_dialog::{self, Pick};
use crate::register_dialog::{field, section};
use crate::servers::{ServerId, id_of, name_of};
use crate::sql_highlighter;
use crate::table_form::{Choice, choice, picked};
use crate::task_file;
use crate::wizard::{self, Card, Moves};
use crate::work_area::{Document, DocumentEvent};
use crate::workspace::Workspace;
use wds_servers::registry::ServerRegistry;

const TITLE: &str = "Data Compare";

const STEPS: [Card; 3] = [
    Card {
        title: "Databases",
        purpose: "Choose the source and the target",
        picture: AppIcon::Database,
    },
    Card {
        title: "Rows",
        purpose: "Choose the tables or queries",
        picture: AppIcon::Table,
    },
    Card {
        title: "Options",
        purpose: "Set what is shown and scripted",
        picture: AppIcon::Settings,
    },
];

/// What a compare reads on one side.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SideSettings {
    pub server: ServerId,
    pub database: String,
    /// (schema, table); MySQL's schema is the database.
    pub table: Option<(String, String)>,
    /// When set, this query's rows instead of the table's.
    pub query: Option<String>,
    pub key: String,
    /// Separated by commas; `*` or nothing for all of them.
    pub columns: String,
    pub sort: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub source: SideSettings,
    pub target: SideSettings,
    pub only_different: bool,
    pub ignore_case: bool,
    pub max_rows: Option<usize>,
    pub script: Option<Direction>,
    pub statements: Statements,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: SideSettings::default(),
            target: SideSettings::default(),
            only_different: false,
            ignore_case: false,
            max_rows: None,
            script: None,
            statements: Statements {
                insert: true,
                update: true,
                delete: true,
            },
        }
    }
}

impl SideSettings {
    /// `database.table` or `schema.table` for headings.
    pub fn label(&self) -> String {
        let table = self.table.as_ref();
        let table = table.map(|(schema, table)| (schema.as_str(), table.as_str()));
        data_compare::side_label(&self.database, table, self.query.is_some())
    }

    fn keys(&self) -> Vec<String> {
        split(&self.key)
    }
}

fn split(list: &str) -> Vec<String> {
    list.split(',')
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

/// What the dialog and the results reach the app through.
#[derive(Clone)]
pub struct Services {
    pub servers: WeakEntity<Connections>,
    pub workspace: WeakEntity<Workspace>,
    pub registry: Entity<ServerRegistry>,
}

impl Services {
    /// Reads on `server`, logged in as `login` or as the server is.
    pub fn reader(&self, server: &ServerId, login: Option<LoginAs>, cx: &App) -> AppReader {
        AppReader {
            servers: self.servers.clone(),
            server: server.clone(),
            login,
            cx: cx.to_async(),
        }
    }

    pub fn dialect(&self, server: &ServerId, cx: &App) -> Option<Dialect> {
        let reg = self.registry.read(cx).get(server)?;
        crate::servers::dialect(&reg.server_type)
    }

    /// The server's name, as shown.
    pub fn name(&self, server: &ServerId, cx: &App) -> String {
        name_of(&self.registry, server, cx)
    }
}

/// A compare's reads on one server, through the app's connections.
pub struct AppReader {
    servers: WeakEntity<Connections>,
    server: ServerId,
    login: Option<LoginAs>,
    cx: AsyncApp,
}

const WINDOW_CLOSED: &str = "The window was closed.";

impl Reader for AppReader {
    fn rows(&mut self, database: &str, reads: Reads) -> Pending<Vec<Vec<Row>>> {
        let (server, login) = (&self.server, self.login.as_ref());
        let done = self.servers.update(&mut self.cx, |servers, _| {
            servers.query_all_as(server, database, login, reads)
        });
        async move { done.map_err(|_| WINDOW_CLOSED.to_owned())?.await }.boxed_local()
    }

    fn table(
        &mut self,
        database: &str,
        sql: String,
        max_rows: Option<usize>,
    ) -> Pending<ResultTable> {
        let server = &self.server;
        let done = self.servers.update(&mut self.cx, |servers, _| {
            servers.query_table(server, database, sql, max_rows)
        });
        async move { done.map_err(|_| WINDOW_CLOSED.to_owned())?.await }.boxed_local()
    }
}

/// A finished compare: what the results show.
#[derive(Clone)]
pub struct Outcome {
    pub settings: Settings,
    pub source: Read,
    pub target: Read,
    pub comparison: Comparison,
}

/// Opens the steps with `settings`, saved in `file` when they came from
/// one; Compare shows the results in `into`, or in a new tab.
pub fn open(
    context: Services,
    settings: Settings,
    into: Option<WeakEntity<DataCompareView>>,
    file: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    let workspace = context.workspace.clone();
    let view = cx.new(|cx| DataCompareDialog::new(context, settings, into, file, window, cx));
    wizard::open(workspace, view, window, cx);
}

struct SidePanel {
    server: Choice,
    database: Choice,
    table: Option<(String, String)>,
    query_mode: bool,
    query: Entity<EditorState>,
    key: Entity<InputState>,
    columns: Entity<InputState>,
    sort: Entity<InputState>,
    /// The table's columns, once read.
    table_columns: Vec<TableColumn>,
}

impl SidePanel {
    fn new(
        side: &SideSettings,
        name: String,
        servers: &[SharedString],
        window: &mut Window,
        cx: &mut Context<DataCompareDialog>,
    ) -> Self {
        let input = |text: &str,
                     placeholder: &'static str,
                     window: &mut Window,
                     cx: &mut Context<DataCompareDialog>| {
            let text = text.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(text)
            })
        };
        let query = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql");
            sql_highlighter::install(&mut editor, None, cx);
            editor.set_value(side.query.clone().unwrap_or_default(), window, cx);
            editor
        });
        let databases: Vec<SharedString> = (!side.database.is_empty())
            .then(|| side.database.clone().into())
            .into_iter()
            .collect();
        Self {
            server: choice(servers, &name, window, cx),
            database: choice(&databases, &side.database, window, cx),
            table: side.table.clone(),
            query_mode: side.query.is_some(),
            query,
            key: input(&side.key, "Columns that match the rows", window, cx),
            columns: input(
                if side.columns.is_empty() {
                    "*"
                } else {
                    &side.columns
                },
                "*",
                window,
                cx,
            ),
            sort: input(&side.sort, "The key columns", window, cx),
            table_columns: Vec::new(),
        }
    }

    fn settings(&self, registry: &Entity<ServerRegistry>, cx: &App) -> SideSettings {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_owned();
        SideSettings {
            server: id_of(registry, &picked(&self.server, cx), cx),
            database: picked(&self.database, cx),
            table: self.table.clone(),
            query: self
                .query_mode
                .then(|| self.query.read(cx).value().to_string()),
            key: text(&self.key),
            columns: text(&self.columns),
            sort: text(&self.sort),
        }
    }
}

pub struct DataCompareDialog {
    context: Services,
    source: SidePanel,
    target: SidePanel,
    only_different: bool,
    ignore_case: bool,
    max_rows: Entity<InputState>,
    script: Option<Direction>,
    statements: Statements,
    into: Option<WeakEntity<DataCompareView>>,
    /// The task file the steps came from or were saved in.
    file: Option<PathBuf>,
    moves: Moves,
    focus: FocusHandle,
    comparing: bool,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq)]
enum Which {
    Source,
    Target,
}

impl DataCompareDialog {
    fn new(
        context: Services,
        settings: Settings,
        into: Option<WeakEntity<DataCompareView>>,
        file: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let servers: Vec<SharedString> = context
            .registry
            .read(cx)
            .servers()
            .iter()
            .filter(|reg| crate::servers::dialect(&reg.server_type).is_some())
            .map(|reg| reg.name.clone().into())
            .collect();
        let name = |side: &SideSettings| name_of(&context.registry, &side.server, cx);
        let (source, target) = (name(&settings.source), name(&settings.target));
        let source = SidePanel::new(&settings.source, source, &servers, window, cx);
        let target = SidePanel::new(&settings.target, target, &servers, window, cx);
        let mut subscriptions = Vec::new();
        for select in [&source.server, &target.server] {
            subscriptions.push(cx.subscribe_in(
                select,
                window,
                |this, select, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    if let Some(which) = this.which(|side| &side.server == select) {
                        this.load_databases(which, window, cx);
                    }
                },
            ));
        }
        for select in [&source.database, &target.database] {
            subscriptions.push(cx.subscribe_in(
                select,
                window,
                |this, select, _: &SelectEvent<Vec<SharedString>>, _, cx| {
                    if let Some(which) = this.which(|side| &side.database == select) {
                        let side = this.side_mut(which);
                        side.table = None;
                        side.table_columns.clear();
                        cx.notify();
                    }
                },
            ));
        }
        let max_rows = settings
            .max_rows
            .map(|rows| rows.to_string())
            .unwrap_or_default();
        let mut this = Self {
            context,
            source,
            target,
            only_different: settings.only_different,
            ignore_case: settings.ignore_case,
            max_rows: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("All")
                    .default_value(max_rows)
            }),
            script: settings.script,
            statements: settings.statements,
            into,
            file,
            moves: Moves::default(),
            focus: cx.focus_handle(),
            comparing: false,
            _subscriptions: subscriptions,
        };
        for which in [Which::Source, Which::Target] {
            let side = this.side(which);
            if !picked(&side.server, cx).is_empty() {
                // Once shown, so a login prompt opens above the dialog.
                cx.defer_in(window, move |this, window, cx| {
                    this.load_databases(which, window, cx)
                });
                if side_has_table(this.side(which)) {
                    this.load_columns(which, false, window, cx);
                }
            }
        }
        this
    }

    fn side(&self, which: Which) -> &SidePanel {
        match which {
            Which::Source => &self.source,
            Which::Target => &self.target,
        }
    }

    fn side_mut(&mut self, which: Which) -> &mut SidePanel {
        match which {
            Which::Source => &mut self.source,
            Which::Target => &mut self.target,
        }
    }

    /// The side `test` is true of; after Swap, the panels changed places.
    fn which(&self, test: impl Fn(&SidePanel) -> bool) -> Option<Which> {
        if test(&self.source) {
            Some(Which::Source)
        } else if test(&self.target) {
            Some(Which::Target)
        } else {
            None
        }
    }

    /// Logs in to the side's server when needed, then lists its databases.
    /// The server the side's list picks.
    fn server(&self, which: Which, cx: &App) -> ServerId {
        id_of(
            &self.context.registry,
            &picked(&self.side(which).server, cx),
            cx,
        )
    }

    fn load_databases(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server(which, cx);
        let this = cx.entity().downgrade();
        let _ = self.context.servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.read_databases(which, window, cx));
            })
        });
    }

    fn read_databases(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server(which, cx);
        let current = picked(&self.side(which).database, cx);
        let default = self
            .context
            .registry
            .read(cx)
            .get(&server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default();
        let Ok(done) = self
            .context
            .servers
            .update(cx, |servers, _| servers.databases(&server))
        else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let databases = match result {
                    Ok(databases) => databases,
                    Err(err) => return Message::error(TITLE, err).show(window, cx),
                };
                let items: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
                let wanted = [current, default]
                    .into_iter()
                    .find(|name| items.iter().any(|item| item.as_ref() == name));
                let select = this.side(which).database.clone();
                select.update(cx, |select, cx| {
                    select.set_items(items, window, cx);
                    if let Some(name) = wanted {
                        select.set_selected_value(&SharedString::from(name), window, cx);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_table(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server(which, cx);
        let side = self.side(which);
        let database = picked(&side.database, cx);
        let Some(dialect) = self.context.dialect(&server, cx) else {
            return;
        };
        if database.is_empty() {
            return Message::warning(TITLE, "Choose the database first.").show(window, cx);
        }
        let Ok(read) = self.context.servers.update(cx, |servers, _| {
            servers.query_all(&server, &database, vec![(dialect.data_tables(), vec![])])
        }) else {
            return;
        };
        // MySQL names tables without the database they are in.
        let short = !dialect.has_schemas();
        let label = move |schema: &str, table: &str| {
            if short {
                table.to_owned()
            } else {
                format!("{schema}.{table}")
            }
        };
        let current = side
            .table
            .as_ref()
            .map(|(schema, table)| label(schema, table))
            .unwrap_or_default();
        let tables: Rc<std::cell::RefCell<HashMap<String, (String, String)>>> = Rc::default();
        let found = tables.clone();
        let names = async move {
            let rows = read.await?;
            let mut names = Vec::new();
            for row in &rows[0] {
                let text = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
                let (schema, table) = (text(0), text(1));
                let name = label(&schema, &table);
                found.borrow_mut().insert(name.clone(), (schema, table));
                names.push(name.into());
            }
            Ok(names)
        };
        let pick = Pick {
            title: "Table",
            none: None,
            current,
        };
        let this = cx.entity().downgrade();
        pick_dialog::open(pick, names, window, cx, move |name, window, cx| {
            let Some(table) = tables.borrow().get(&name).cloned() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let side = this.side_mut(which);
                side.table = Some(table);
                side.query_mode = false;
                this.load_columns(which, true, window, cx);
            });
        });
    }

    /// Reads the table's columns; `fill` sets the key to its primary key and
    /// selects every column.
    fn load_columns(
        &mut self,
        which: Which,
        fill: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let server = self.server(which, cx);
        let side = self.side(which);
        let database = picked(&side.database, cx);
        let (Some(dialect), Some((schema, table))) =
            (self.context.dialect(&server, cx), side.table.clone())
        else {
            return;
        };
        let Ok(read) = self.context.servers.update(cx, |servers, _| {
            servers.query_all(
                &server,
                &database,
                vec![(dialect.data_columns(), vec![schema, table])],
            )
        }) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(rows) => {
                    let columns = table_columns(&rows[0]);
                    let side = this.side_mut(which);
                    if fill {
                        let key = primary_key(&columns).join(", ");
                        side.key
                            .update(cx, |input, cx| input.set_value(key, window, cx));
                        side.columns
                            .update(cx, |input, cx| input.set_value("*", window, cx));
                        side.sort
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    side.table_columns = columns;
                    cx.notify();
                }
                Err(err) => Message::error(TITLE, err).show(window, cx),
            });
        })
        .detach();
    }

    fn pick_columns(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side(which);
        if side.table_columns.is_empty() {
            return Message::warning(TITLE, "Choose a table first.").show(window, cx);
        }
        let settings = side.settings(&self.context.registry, cx);
        let this = cx.entity().downgrade();
        crate::data_compare_columns::open(
            side.table_columns.clone(),
            &settings,
            window,
            cx,
            move |key, columns, sort, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let side = this.side(which);
                    side.key
                        .update(cx, |input, cx| input.set_value(key, window, cx));
                    side.columns
                        .update(cx, |input, cx| input.set_value(columns, window, cx));
                    side.sort
                        .update(cx, |input, cx| input.set_value(sort, window, cx));
                });
            },
        );
    }

    fn settings(&self, cx: &App) -> Settings {
        Settings {
            source: self.source.settings(&self.context.registry, cx),
            target: self.target.settings(&self.context.registry, cx),
            only_different: self.only_different,
            ignore_case: self.ignore_case,
            max_rows: self
                .max_rows
                .read(cx)
                .value()
                .trim()
                .parse()
                .ok()
                .filter(|rows| *rows > 0),
            script: self.script,
            statements: self.statements,
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.comparing {
            return;
        }
        let settings = self.settings(cx);
        if let Some(missing) = missing(STEPS.len(), &settings, &self.context, cx) {
            return Message::warning(TITLE, missing).show(window, cx);
        }
        if let Some(mismatch) = mismatch(
            &self.source.table_columns,
            &self.target.table_columns,
            &settings,
        ) {
            // A question, as the results can still be read.
            let this = cx.entity().downgrade();
            return Message::question(TITLE, mismatch).ask(
                window,
                cx,
                move |answer, window, cx| {
                    if answer == Some(0) {
                        let _ = this.update(cx, |this, cx| this.run(window, cx));
                    }
                },
            );
        }
        self.run(window, cx);
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        self.comparing = true;
        cx.notify();
        let done = start(&self.context, settings, cx);
        let (context, into) = (self.context.clone(), self.into.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.comparing = false;
                cx.notify();
                match result {
                    Ok(outcome) => {
                        let workspace = context.workspace.clone();
                        let shown = into.as_ref().map(|view| view.entity_id());
                        show(context, outcome, into, window, cx);
                        wizard::done(&workspace, shown, window, cx);
                    }
                    Err(err) => Message::error(TITLE, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn go(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        if let Some(missing) = missing(step, &settings, &self.context, cx) {
            return Message::warning(TITLE, missing).show(window, cx);
        }
        self.moves.go(step);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        if let Some(missing) = missing(STEPS.len(), &settings, &self.context, cx) {
            return Message::warning(TITLE, missing).show(window, cx);
        }
        let task = task_file::data_task(&settings, self.context.registry.read(cx));
        task_file::save(
            self.file.as_deref(),
            TITLE,
            move |_| task,
            |this, path, _, cx| {
                this.file = Some(path);
                cx.notify();
            },
            window,
            cx,
        );
    }

    fn render_database(&self, which: Which, cx: &mut Context<Self>) -> impl IntoElement {
        let side = self.side(which);
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(section(
                match which {
                    Which::Source => "Source",
                    Which::Target => "Target",
                },
                cx,
            ))
            .child(field("Server:", Select::new(&side.server)))
            .child(field("Database:", Select::new(&side.database)))
    }

    fn render_rows(&self, which: Which, cx: &mut Context<Self>) -> impl IntoElement {
        let side = self.side(which);
        let id = |name: &str| SharedString::from(format!("{name}-{}", which as u8));
        let server = self.server(which, cx);
        let short = self
            .context
            .dialect(&server, cx)
            .is_some_and(|d| !d.has_schemas());
        let table = side
            .table
            .as_ref()
            .map(|(schema, table)| match short {
                true => table.clone(),
                false => format!("{schema}.{table}"),
            })
            .unwrap_or_default();
        let title = format!(
            "{}: {} › {}",
            match which {
                Which::Source => "Source",
                Which::Target => "Target",
            },
            self.context.name(&server, cx),
            picked(&side.database, cx)
        );
        let query_mode = side.query_mode;
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .child(
                RadioGroup::horizontal(id("mode"))
                    .child(Radio::new(id("table")).label("Table"))
                    .child(Radio::new(id("query")).label("Query"))
                    .selected_index(Some(query_mode as usize))
                    .on_click(cx.listener(move |this, ix: &usize, _, cx| {
                        this.side_mut(which).query_mode = *ix == 1;
                        cx.notify();
                    })),
            )
            .map(|panel| {
                if query_mode {
                    panel.child(Editor::new(&side.query).h(px(150.)).w_full())
                } else {
                    panel.child(field(
                        "Table:",
                        h_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .h_8()
                                    .px_3()
                                    .text_sm()
                                    .border_1()
                                    .border_color(cx.theme().input)
                                    .rounded(cx.theme().radius)
                                    .bg(cx.theme().muted)
                                    .child(table),
                            )
                            .child(
                                Button::new(id("pick-table"))
                                    .outline()
                                    .label("...")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.pick_table(which, window, cx)
                                    })),
                            ),
                    ))
                }
            })
            .child(field("Key columns:", Input::new(&side.key)))
            .child(field(
                "Columns:",
                h_flex()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&side.columns)))
                    .child(
                        Button::new(id("pick-columns"))
                            .outline()
                            .label("...")
                            .disabled(query_mode)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick_columns(which, window, cx)
                            })),
                    ),
            ))
            .child(field("Sort columns:", Input::new(&side.sort)))
    }

    fn render_options(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scripting = self.script.is_some();
        let script_index = match self.script {
            None => 0,
            Some(Direction::TargetLikeSource) => 1,
            Some(Direction::SourceLikeTarget) => 2,
        };
        let statement = |id: &'static str,
                         label: &'static str,
                         checked: bool,
                         set: fn(&mut Statements, bool)| {
            Checkbox::new(id)
                .label(label)
                .checked(checked)
                .disabled(!scripting)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    set(&mut this.statements, *checked);
                    cx.notify();
                }))
        };
        h_flex()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .gap_2()
                    .child(section("Results", cx))
                    .child(
                        Checkbox::new("only-different")
                            .label("Only show rows that differ")
                            .checked(self.only_different)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.only_different = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("ignore-case")
                            .label("Ignore letter case")
                            .checked(self.ignore_case)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.ignore_case = *checked;
                                cx.notify();
                            })),
                    )
                    .child(field("Max rows:", Input::new(&self.max_rows).w(px(120.)))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_2()
                    .child(section("Script", cx))
                    .child(
                        RadioGroup::vertical("script")
                            .child(Radio::new("no-script").label("No script"))
                            .child(
                                Radio::new("target-like-source")
                                    .label("Make the target like the source"),
                            )
                            .child(
                                Radio::new("source-like-target")
                                    .label("Make the source like the target"),
                            )
                            .selected_index(Some(script_index))
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.script = match ix {
                                    1 => Some(Direction::TargetLikeSource),
                                    2 => Some(Direction::SourceLikeTarget),
                                    _ => None,
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_4()
                            .child(statement(
                                "insert",
                                "INSERT",
                                self.statements.insert,
                                |s, on| s.insert = on,
                            ))
                            .child(statement(
                                "update",
                                "UPDATE",
                                self.statements.update,
                                |s, on| s.update = on,
                            ))
                            .child(statement(
                                "delete",
                                "DELETE",
                                self.statements.delete,
                                |s, on| s.delete = on,
                            )),
                    ),
            )
    }
}

fn side_has_table(side: &SidePanel) -> bool {
    side.table.is_some() && !side.query_mode
}

/// What the steps before `step` still lack.
fn missing(step: usize, settings: &Settings, context: &Services, cx: &App) -> Option<String> {
    for (side, name) in [(&settings.source, "source"), (&settings.target, "target")] {
        if step > 0 && (side.server.is_empty() || side.database.is_empty()) {
            return Some(format!("Choose the {name}'s server and database."));
        }
        if step > 0 && context.dialect(&side.server, cx).is_none() {
            return Some(format!(
                "{} cannot be compared yet.",
                context.name(&side.server, cx)
            ));
        }
        if step > 1 {
            match &side.query {
                Some(query) if query.trim().is_empty() => {
                    return Some(format!("Write the {name}'s query."));
                }
                None if side.table.is_none() => return Some(format!("Choose the {name}'s table.")),
                _ => {}
            }
        }
    }
    if step > 1 && settings.source.keys().is_empty() {
        return Some("Choose the key columns that match the rows.".into());
    }
    None
}

/// The question when the two tables' columns differ.
fn mismatch(source: &[TableColumn], target: &[TableColumn], settings: &Settings) -> Option<String> {
    if source.is_empty() || target.is_empty() || settings.source.query.is_some() {
        return None;
    }
    let names = |columns: &[TableColumn], others: &[TableColumn]| -> Vec<String> {
        columns
            .iter()
            .filter(|c| !others.iter().any(|o| o.name.eq_ignore_ascii_case(&c.name)))
            .map(|c| c.name.clone())
            .collect()
    };
    let (only_source, only_target) = (names(source, target), names(target, source));
    if only_source.is_empty() && only_target.is_empty() {
        return None;
    }
    let mut text = String::from("The two tables have different columns.");
    if !only_source.is_empty() {
        text.push_str(&format!(" Only the source has {}.", only_source.join(", ")));
    }
    if !only_target.is_empty() {
        text.push_str(&format!(" Only the target has {}.", only_target.join(", ")));
    }
    text.push_str(" Compare the columns both have?");
    Some(text)
}

/// Reads both sides and compares them.
pub fn start(
    context: &Services,
    settings: Settings,
    cx: &mut App,
) -> impl Future<Output = Result<Outcome, String>> + use<> {
    let quote = |server: &ServerId, cx: &App| {
        context
            .dialect(server, cx)
            .map(|dialect| cx.global::<Options>().quote(dialect))
    };
    let source = read(
        context,
        &settings.source,
        settings.max_rows,
        quote(&settings.source.server, cx),
        cx,
    );
    let target = read(
        context,
        &settings.target,
        settings.max_rows,
        quote(&settings.target.server, cx),
        cx,
    );
    async move {
        let (source, target) = futures::join!(source, target);
        let (source, target) = (source?, target?);
        let comparison = rows::compare(
            &source.side,
            &target.side,
            &settings.source.keys(),
            settings.ignore_case,
        )?;
        Ok(Outcome {
            settings,
            source,
            target,
            comparison,
        })
    }
}

/// Reads one side: the table's columns first, to read its binary values
/// as hexadecimal and to know which ones scripts leave out.
fn read(
    context: &Services,
    side: &SideSettings,
    max_rows: Option<usize>,
    quote: Option<wds_catalog::Quote>,
    cx: &mut App,
) -> impl Future<Output = Result<Read, String>> + use<> {
    let dialect = context.dialect(&side.server, cx);
    let name = context.name(&side.server, cx);
    let side = side.clone();
    let mut reader = context.reader(&side.server, None, cx);
    async move {
        let (Some(dialect), Some(quote)) = (dialect, quote) else {
            return Err(format!("{name} cannot be compared yet."));
        };
        let database = side.database.as_str();
        let (sql, described) = match (&side.query, &side.table) {
            (Some(query), _) => (query.clone(), Vec::new()),
            (None, Some((schema, table))) => {
                let described =
                    data_compare::described(&mut reader, dialect, database, schema, table).await?;
                let sql = rows::select(
                    dialect,
                    schema,
                    table,
                    &described,
                    &split(&side.columns),
                    &side.keys(),
                    &side.sort,
                    quote,
                )?;
                (sql, described)
            }
            (None, None) => return Err("Choose a table or write a query.".into()),
        };
        data_compare::read(&mut reader, database, sql, &described, max_rows).await
    }
}

/// Shows `outcome` in `into`, or in a new tab, and its script when the
/// settings ask for one.
pub fn show(
    context: Services,
    outcome: Outcome,
    into: Option<WeakEntity<DataCompareView>>,
    window: &mut Window,
    cx: &mut App,
) {
    let script = outcome.settings.script;
    let view = match into.and_then(|view| view.upgrade()) {
        Some(view) => {
            view.update(cx, |view, cx| view.set_outcome(outcome, window, cx));
            view
        }
        None => {
            let view = cx.new(|cx| DataCompareView::new(context.clone(), outcome, window, cx));
            let _ = context.workspace.update(cx, |workspace, cx| {
                workspace.open_document(view.clone(), window, cx)
            });
            view
        }
    };
    if let Some(direction) = script {
        view.update(cx, |view, cx| view.open_script(direction, window, cx));
    }
}

impl Render for DataCompareDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let page = match self.moves.current {
            0 => h_flex()
                .items_start()
                .gap_4()
                .child(self.render_database(Which::Source, cx))
                .child(
                    v_flex().pt(px(56.)).child(
                        Button::new("swap")
                            .outline()
                            .icon(AppIcon::ArrowRightLeft)
                            .tooltip("Swap Source and Target")
                            .on_click(cx.listener(|this, _, _, cx| {
                                std::mem::swap(&mut this.source, &mut this.target);
                                cx.notify();
                            })),
                    ),
                )
                .child(self.render_database(Which::Target, cx))
                .into_any_element(),
            1 => h_flex()
                .items_start()
                .gap_6()
                .child(self.render_rows(Which::Source, cx))
                .child(self.render_rows(Which::Target, cx))
                .into_any_element(),
            _ => self.render_options(cx).into_any_element(),
        };
        let busy = self.comparing;
        let go: wizard::Go<Self> = |this, step, window, cx| this.go(step, window, cx);
        let header = wizard::header(&STEPS, self.moves, busy, go, cx);
        let [back, next] = wizard::back_next(self.moves, STEPS.len(), busy, go, cx);
        let status = div()
            .text_sm()
            .text_color(muted)
            .truncate()
            .children(self.file.as_ref().map(|file| file.display().to_string()));
        let last = self.moves.at_last(STEPS.len());
        let buttons = vec![
            back.into_any_element(),
            next.into_any_element(),
            Button::new("save")
                .outline()
                .label("Save…")
                .min_w(px(80.))
                .disabled(busy || !last)
                .tooltip("Save as a task, to open again or run with wds task")
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                .into_any_element(),
            Button::new("compare")
                .primary()
                .label("Compare")
                .min_w(px(80.))
                .disabled(!last)
                .loading(busy)
                .on_click(cx.listener(|this, _, window, cx| this.compare(window, cx)))
                .into_any_element(),
            wizard::cancel(busy, cx).into_any_element(),
        ];
        let moves = self.moves;
        wizard::frame(
            header,
            page,
            moves,
            busy,
            status,
            buttons,
            border,
            &self.focus,
        )
    }
}

impl EventEmitter<DocumentEvent> for DataCompareDialog {}

impl Focusable for DataCompareDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for DataCompareDialog {
    fn title(&self, _: &App) -> SharedString {
        wizard::title(TITLE, self.file.as_deref())
    }

    fn has_changes(&self, _: &App) -> bool {
        self.comparing
    }

    fn discard_text(&self) -> &'static str {
        wizard::BUSY
    }

    fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    fn file_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        wizard::file_moved(&mut self.file, from, to);
        cx.notify();
    }
}
