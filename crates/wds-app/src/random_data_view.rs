//! Tools › Random Table and Data Generator: random rows for the tables
//! chosen, and random tables to hold some, written to the database, to a
//! script in a Query Analyzer, or to CSV files.

use std::path::{Path, PathBuf};
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::random_data::{self, Rng, UserType};
use wds_catalog::scripts::Scripted;
use wds_catalog::table::TableDef;
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Folder, Quote, Row};

use crate::data_compare::Services;
use crate::data_masking::Near;
use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::output_text::OutputText;
use crate::register_dialog::section;
use crate::script_generator::{self, Settings};
use crate::servers::{ServerId, id_of, name_of};
use crate::table_form::{Choice, choice, picked};
use crate::work_area::{Document, DocumentEvent};

const TITLE: &str = "Random Table and Data Generator";
/// INSERTs run in one transaction; a chunk that fails runs row by row.
const CHUNK: usize = 50;
/// A foreign key's keys read at most.
const KEYS_READ: usize = 1000;

/// Where the rows go.
#[derive(Clone, PartialEq)]
enum Output {
    Database,
    Script,
    Files(PathBuf),
}

/// Opens the generator on `server`, at the database and schema `near`.
pub fn open(
    services: Services,
    server: Option<ServerId>,
    near: Option<Near>,
    window: &mut Window,
    cx: &mut App,
) {
    let servers: Vec<SharedString> = services
        .registry
        .read(cx)
        .servers()
        .iter()
        .filter(|reg| crate::servers::dialect(&reg.server_type).is_some())
        .map(|reg| reg.name.clone().into())
        .collect();
    let Some(first) = servers.first() else {
        return Message::warning(TITLE, "Register a server first.").show(window, cx);
    };
    let first = id_of(&services.registry, first, cx);
    let offered = |id: &ServerId| servers.contains(&name_of(&services.registry, id, cx).into());
    let (server, near) = match server.filter(offered) {
        Some(server) => (server, near),
        None => (first, None),
    };
    let workspace = services.workspace.clone();
    let view = cx.new(|cx| RandomDataView::new(services, &servers, server, near, window, cx));
    // The workspace may be the one asking.
    window.defer(cx, move |window, cx| {
        let _ = workspace.update(cx, |workspace, cx| {
            workspace.open_document(view, window, cx)
        });
    });
}

/// A whole number of an input, or `default`.
fn number(input: &Entity<InputState>, default: i64, cx: &App) -> i64 {
    input.read(cx).value().trim().parse().unwrap_or(default)
}

pub struct RandomDataView {
    services: Services,
    servers: Choice,
    server: ServerId,
    near: Option<Near>,
    database: Choice,
    schema: Choice,
    /// Random tables are made, and filled.
    create: bool,
    fill_new: bool,
    table_prefix: Entity<InputState>,
    column_prefix: Entity<InputState>,
    min_tables: Entity<InputState>,
    max_tables: Entity<InputState>,
    min_columns: Entity<InputState>,
    max_columns: Entity<InputState>,
    /// The tables there are, rows added to.
    tables: Vec<Scripted>,
    tables_grid: Entity<GridState>,
    min_rows: Entity<InputState>,
    max_rows: Entity<InputState>,
    /// Dates and times are made; else left NULL.
    times: bool,
    log: Vec<(String, bool)>,
    status: OutputText,
    running: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl RandomDataView {
    fn new(
        services: Services,
        servers: &[SharedString],
        server: ServerId,
        near: Option<Near>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |value: &str, window: &mut Window, cx: &mut Context<Self>| {
            let value = value.to_owned();
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        let servers = choice(
            servers,
            &name_of(&services.registry, &server, cx),
            window,
            cx,
        );
        let database = choice(&[], "", window, cx);
        let schema = choice(&[], "", window, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &servers,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    let server = id_of(&this.services.registry, &picked(&this.servers, cx), cx);
                    if server != this.server {
                        this.server = server;
                        this.near = None;
                        this.tables.clear();
                        this.log_in(window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &database,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.tables.clear();
                    this.load_schemas(window, cx)
                },
            ),
            cx.subscribe_in(
                &schema,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, _, cx| {
                    this.tables.clear();
                    cx.notify();
                },
            ),
        ];
        // Once shown, so a login prompt opens above it.
        cx.defer_in(window, |this, window, cx| this.log_in(window, cx));
        Self {
            services,
            servers,
            server,
            near,
            database,
            schema,
            create: false,
            fill_new: true,
            table_prefix: input("RND_", window, cx),
            column_prefix: input("COL_", window, cx),
            min_tables: input("1", window, cx),
            max_tables: input("3", window, cx),
            min_columns: input("2", window, cx),
            max_columns: input("8", window, cx),
            tables: Vec::new(),
            tables_grid: cx.new(GridState::new),
            min_rows: input("10", window, cx),
            max_rows: input("20", window, cx),
            times: true,
            log: Vec::new(),
            status: OutputText::new(window, cx),
            running: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn dialect(&self, cx: &App) -> Option<Dialect> {
        self.services.dialect(&self.server, cx)
    }

    fn has_schemas(&self, cx: &App) -> bool {
        self.dialect(cx)
            .is_some_and(|d| d.layout() != Layout::DatabaseIsSchema)
    }

    /// The schema the tables are in, as the catalog names it.
    fn schema_name(&self, cx: &App) -> String {
        match self.has_schemas(cx) {
            true => picked(&self.schema, cx),
            false => picked(&self.database, cx),
        }
    }

    fn say(&mut self, line: impl Into<String>, error: bool, window: &mut Window, cx: &mut App) {
        self.log.push((line.into(), error));
        self.status.set(&self.log, window, cx);
    }

    fn log_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server.clone();
        let this = cx.entity().downgrade();
        let _ = self.services.servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.load_databases(window, cx));
            })
        });
    }

    fn load_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server.clone();
        let Ok(done) = self
            .services
            .servers
            .update(cx, |servers, _| servers.databases_as(&server, None))
        else {
            return;
        };
        let registered = self
            .services
            .registry
            .read(cx)
            .get(&server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default();
        let near = self.near.as_ref().map(|(db, _)| db.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(databases) => {
                    let items: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
                    let wanted = [near.as_deref(), Some(registered.as_str())]
                        .into_iter()
                        .flatten()
                        .find_map(|name| items.iter().find(|item| item.as_ref() == name))
                        .or_else(|| items.first())
                        .cloned();
                    this.database.update(cx, |select, cx| {
                        select.set_items(items, window, cx);
                        if let Some(wanted) = wanted {
                            select.set_selected_value(&wanted, window, cx);
                        }
                    });
                    this.load_schemas(window, cx);
                }
                Err(err) => Message::error(TITLE, err).show(window, cx),
            });
        })
        .detach();
    }

    fn load_schemas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = picked(&self.database, cx);
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        if database.is_empty() || !self.has_schemas(cx) {
            return cx.notify();
        }
        let server = self.server.clone();
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_all_as(
                &server,
                &database,
                None,
                vec![(dialect.catalog().schemas(), Vec::new())],
            )
        }) else {
            return;
        };
        let near = self
            .near
            .as_ref()
            .filter(|(db, _)| *db == database)
            .and_then(|(_, schema)| schema.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(rows) => {
                    let system = dialect.catalog().system_schemas();
                    let items: Vec<SharedString> = rows[0]
                        .iter()
                        .map(|row| row.first().cloned().flatten().unwrap_or_default())
                        .filter(|schema| !system.contains(&schema.as_str()))
                        .map(Into::into)
                        .collect();
                    let default = dialect.completion().default_schema;
                    let wanted = [near.as_deref(), Some(default)]
                        .into_iter()
                        .flatten()
                        .find_map(|name| items.iter().find(|item| item.eq_ignore_ascii_case(name)))
                        .or_else(|| items.first())
                        .cloned();
                    this.schema.update(cx, |select, cx| {
                        select.set_items(items, window, cx);
                        if let Some(wanted) = wanted {
                            select.set_selected_value(&wanted, window, cx);
                        }
                    });
                    cx.notify();
                }
                Err(err) => Message::error(TITLE, err).show(window, cx),
            });
        })
        .detach();
    }

    /// Lists the schema's tables to choose from.
    fn add_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        let database = picked(&self.database, cx);
        if database.is_empty() {
            return Message::warning(TITLE, "Choose the database first.").show(window, cx);
        }
        let schema =
            Some(picked(&self.schema, cx)).filter(|s| self.has_schemas(cx) && !s.is_empty());
        let settings = Settings {
            folders: vec![Folder::Tables],
            ..Settings::new(self.server.clone(), database, schema, Some(dialect), cx)
        };
        let done = script_generator::list(
            &self.services,
            &settings,
            dialect,
            settings.folders.clone(),
            |_, _, _| {},
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(tables) => this.pick_tables(tables, window, cx),
                Err(err) => Message::error(TITLE, err).show(window, cx),
            });
        })
        .detach();
    }

    fn pick_tables(&mut self, tables: Vec<Scripted>, window: &mut Window, cx: &mut Context<Self>) {
        let chosen: Vec<bool> = tables
            .iter()
            .map(|t| {
                self.tables
                    .iter()
                    .any(|c| c.schema == t.schema && c.name == t.name)
            })
            .collect();
        let this = cx.entity().downgrade();
        let picker = cx.new(|cx| TablePicker {
            tables,
            chosen,
            grid: cx.new(GridState::new),
            done: Box::new(move |tables, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.tables = tables;
                    cx.notify();
                });
            }),
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("Add Tables")
                .width(px(520.))
                .overlay_closable(false)
                .child(picker.clone())
        });
    }

    /// Asks for the folder of the CSV files, then generates.
    fn generate_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.generate(Output::Files(folder), window, cx)
                });
            }
        })
        .detach();
    }

    fn generate(&mut self, output: Output, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        let database = picked(&self.database, cx);
        if database.is_empty() {
            return Message::warning(TITLE, "Choose the database first.").show(window, cx);
        }
        if self.tables.is_empty() && !self.create {
            let text = "Add the tables to fill, or make random tables.";
            return Message::warning(TITLE, text).show(window, cx);
        }
        let range = |low: &Entity<InputState>, high: &Entity<InputState>, default: (i64, i64)| {
            let low = number(low, default.0, cx).max(0);
            (low, number(high, default.1, cx).max(low))
        };
        let job = Job {
            server: self.server.clone(),
            database,
            schema: self.schema_name(cx),
            dialect,
            output,
            tables: self.tables.clone(),
            create: self.create,
            fill_new: self.fill_new,
            table_prefix: self.table_prefix.read(cx).value().trim().to_owned(),
            column_prefix: self.column_prefix.read(cx).value().trim().to_owned(),
            tables_count: range(&self.min_tables, &self.max_tables, (1, 3)),
            columns_count: range(&self.min_columns, &self.max_columns, (2, 8)),
            rows_count: range(&self.min_rows, &self.max_rows, (10, 20)),
            times: self.times,
            separator: cx.global::<Options>().separator(dialect),
        };
        self.running = true;
        self.log.clear();
        let started = Instant::now();
        let name = self.services.name(&job.server, cx);
        self.say(format!("Connecting to {name}…"), false, window, cx);
        cx.notify();
        let servers = self.services.servers.clone();
        let workspace = self.services.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let say = |cx: &mut AsyncWindowContext, line: String, error: bool| {
                let _ = this.update_in(cx, |this, window, cx| this.say(line, error, window, cx));
            };
            let result = run(&job, &servers, cx, &say).await;
            let seconds = started.elapsed().as_secs_f32();
            match result {
                Ok(Some(script)) => {
                    say(
                        cx,
                        format!("Done in {seconds:.1}s; the script is in a Query Analyzer."),
                        false,
                    );
                    let schema = (job.dialect.layout() != Layout::DatabaseIsSchema)
                        .then(|| job.schema.clone());
                    let _ = cx.update(|window, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.open_query(
                                &job.server,
                                job.database.clone(),
                                schema,
                                &script,
                                window,
                                cx,
                            )
                        });
                    });
                }
                Ok(None) => say(cx, format!("Done in {seconds:.1}s."), false),
                Err(err) => say(cx, err, true),
            }
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                cx.notify();
            });
        })
        .detach();
    }
}

/// What one Generate does.
struct Job {
    server: ServerId,
    database: String,
    schema: String,
    dialect: Dialect,
    output: Output,
    tables: Vec<Scripted>,
    create: bool,
    fill_new: bool,
    table_prefix: String,
    column_prefix: String,
    tables_count: (i64, i64),
    columns_count: (i64, i64),
    rows_count: (i64, i64),
    times: bool,
    separator: String,
}

type Servers = WeakEntity<crate::connections::Connections>;
type Say<'a> = &'a dyn Fn(&mut AsyncWindowContext, String, bool);

/// Runs `sql`, its rows at most `max`.
async fn query(
    servers: &Servers,
    job: &Job,
    sql: String,
    max: usize,
    cx: &mut AsyncWindowContext,
) -> Result<Vec<Row>, String> {
    let done = servers
        .update(cx, |servers, _| {
            servers.query_table(&job.server, &job.database, sql, Some(max))
        })
        .map_err(|_| "The window was closed.".to_owned())?;
    Ok(done.await?.rows)
}

async fn execute(
    servers: &Servers,
    job: &Job,
    statements: Vec<String>,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    let done = servers
        .update(cx, |servers, _| {
            servers.execute_all(&job.server, &job.database, statements)
        })
        .map_err(|_| "The window was closed.".to_owned())?;
    done.await
}

/// The generation; the script made, when one is.
async fn run(
    job: &Job,
    servers: &Servers,
    cx: &mut AsyncWindowContext,
    say: Say<'_>,
) -> Result<Option<String>, String> {
    let (dialect, quote) = (job.dialect, Quote::Needed);
    let forms = dialect.forms();
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    let mut rng = Rng::new(seed);
    let mut script: Vec<String> = Vec::new();
    let types: Vec<UserType> = match forms.user_types() {
        Some(sql) => {
            random_data::user_types(&query(servers, job, sql.to_owned(), usize::MAX, cx).await?)
        }
        None => Vec::new(),
    };
    // The tables there are.
    let mut defs: Vec<(TableDef, bool)> = Vec::new();
    for table in &job.tables {
        let reads = forms.table_reads(&table.schema, &table.name);
        let done = servers
            .update(cx, |servers, _| {
                servers.query_all_as(&job.server, &job.database, None, reads)
            })
            .map_err(|_| "The window was closed.".to_owned())?;
        let rows = done.await?;
        defs.push((forms.table_def(&table.schema, &table.name, &rows), true));
    }
    // Random tables.
    if job.create {
        let samples = forms.sample_types();
        if samples.is_empty() {
            say(
                cx,
                "Random tables are not made on this server.".into(),
                true,
            );
        } else {
            let count = rng.between(job.tables_count.0, job.tables_count.1);
            let base = rng.between(100, 899);
            for n in 0..count {
                let name = unquoted(dialect, &format!("{}{}", job.table_prefix, base + n));
                let columns = rng.between(job.columns_count.0, job.columns_count.1) as usize;
                let def = random_data::random_table(
                    &job.schema,
                    &name,
                    &unquoted(dialect, &job.column_prefix),
                    columns,
                    samples,
                    job.times,
                    &mut rng,
                );
                let statements = forms.create_table(&def, quote);
                let made = match &job.output {
                    Output::Database => match execute(servers, job, statements, cx).await {
                        Ok(()) => {
                            say(
                                cx,
                                format!("Made the table {name} of {columns} columns."),
                                false,
                            );
                            true
                        }
                        Err(err) => {
                            say(cx, format!("{name} was not made: {err}"), true);
                            false
                        }
                    },
                    Output::Script => {
                        script.extend(statements);
                        true
                    }
                    Output::Files(_) => true,
                };
                if made && job.fill_new {
                    let exists = job.output == Output::Database;
                    defs.push((def, exists));
                }
            }
        }
    }
    // Rows, each table after those it refers to.
    let order = random_data::order(&defs.iter().map(|(def, _)| def.clone()).collect::<Vec<_>>());
    let (mut tables, mut rows_total) = (0, 0);
    for ix in order {
        let (def, exists) = &defs[ix];
        let plan = match random_data::plan(def, dialect, quote, &types, job.times, *exists) {
            Ok(plan) => plan,
            Err(err) => {
                say(cx, format!("Skipped {err}"), true);
                continue;
            }
        };
        let mut read = Vec::with_capacity(plan.reads().len());
        for sql in plan.reads() {
            read.push(match sql.is_empty() {
                true => Vec::new(),
                false => query(servers, job, sql.clone(), KEYS_READ, cx).await?,
            });
        }
        let count = rng.between(job.rows_count.0, job.rows_count.1) as usize;
        let rows = match plan.rows(&read, count, &mut rng) {
            Ok(rows) => rows,
            Err(err) => {
                say(cx, format!("Skipped {err}"), true);
                continue;
            }
        };
        let made = match &job.output {
            Output::Database => {
                let mut went = 0;
                let mut first_error = None;
                for chunk in plan.inserts(&rows, quote).chunks(CHUNK) {
                    if execute(servers, job, chunk.to_vec(), cx).await.is_ok() {
                        went += chunk.len();
                        continue;
                    }
                    // Row by row, to keep those that go in.
                    for sql in chunk {
                        match execute(servers, job, vec![sql.clone()], cx).await {
                            Ok(()) => went += 1,
                            Err(err) => {
                                first_error.get_or_insert(err);
                            }
                        }
                    }
                }
                if let Some(err) = first_error {
                    say(
                        cx,
                        format!(
                            "{}: {} of {} rows were turned down: {err}",
                            plan.table,
                            rows.len() - went,
                            rows.len()
                        ),
                        true,
                    );
                }
                went
            }
            Output::Script => {
                script.extend(plan.inserts(&rows, quote));
                rows.len()
            }
            Output::Files(folder) => {
                let path = folder.join(format!("{}.csv", def.name));
                std::fs::write(&path, plan.csv(&rows))
                    .map_err(|err| format!("{} could not be saved: {err}", path.display()))?;
                rows.len()
            }
        };
        say(cx, format!("{}: {made} rows.", plan.table), false);
        tables += 1;
        rows_total += made;
    }
    let total = format!("{rows_total} rows in {tables} tables.");
    match &job.output {
        Output::Script => {
            say(cx, total, false);
            Ok(Some(wds_catalog::script(&script, &job.separator)))
        }
        Output::Files(folder) => {
            say(
                cx,
                format!("{total} The files are in {}.", display(folder)),
                false,
            );
            Ok(None)
        }
        Output::Database => {
            say(cx, total, false);
            Ok(None)
        }
    }
}

/// `name` in the case the server needs no quotes for, if there is one.
fn unquoted(dialect: Dialect, name: &str) -> String {
    [name.to_owned(), name.to_lowercase(), name.to_uppercase()]
        .into_iter()
        .find(|n| dialect.name(n, Quote::Needed) == *n)
        .unwrap_or_else(|| name.to_owned())
}

fn display(path: &Path) -> String {
    path.display().to_string()
}

/// Chooses tables of a list.
struct TablePicker {
    tables: Vec<Scripted>,
    chosen: Vec<bool>,
    grid: Entity<GridState>,
    done: Picked,
}

/// What gets the tables chosen.
type Picked = Box<dyn Fn(Vec<Scripted>, &mut App)>;

impl Render for TablePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let rows: Vec<Vec<Cell>> = self
            .tables
            .iter()
            .enumerate()
            .map(|(ix, table)| {
                let this = this.clone();
                vec![
                    Cell::check(
                        ("pick-table", ix),
                        self.chosen[ix],
                        false,
                        move |on: &bool, _: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                this.chosen[ix] = *on;
                                cx.notify();
                            });
                        },
                    ),
                    Cell::text(table.schema.clone()),
                    Cell::text(table.name.clone()),
                ]
            })
            .collect();
        let check_all = |on: bool| {
            cx.listener(move |this: &mut Self, _, _, cx| {
                this.chosen.iter_mut().for_each(|c| *c = on);
                cx.notify();
            })
        };
        let grid = EditGrid::new("pick-tables", &self.grid)
            .column("", 40.)
            .column("Schema", 140.)
            .column("Table", 260.)
            .rows(rows)
            .editable(false)
            .tool(
                tool_button("tables-all", AppIcon::SelectAll, "All")
                    .ghost()
                    .small()
                    .on_click(check_all(true)),
            )
            .tool(
                tool_button("tables-none", AppIcon::X, "None")
                    .ghost()
                    .small()
                    .on_click(check_all(false)),
            );
        v_flex()
            .w_full()
            .h(px(420.))
            .gap_2()
            .child(grid.flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1())
                    .child(
                        Button::new("pick-ok")
                            .primary()
                            .label("OK")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let tables = this
                                    .tables
                                    .iter()
                                    .zip(&this.chosen)
                                    .filter(|(_, on)| **on)
                                    .map(|(t, _)| t.clone())
                                    .collect();
                                window.close_dialog(cx);
                                (this.done)(tables, cx);
                            })),
                    )
                    .child(
                        Button::new("pick-cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}

impl EventEmitter<DocumentEvent> for RandomDataView {}

impl Focusable for RandomDataView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for RandomDataView {
    fn title(&self, cx: &App) -> SharedString {
        format!("Random Data: {}", self.services.name(&self.server, cx)).into()
    }

    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }
}

impl Render for RandomDataView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let busy = self.running;
        let labelled = |label: &'static str, control: AnyElement| {
            h_flex()
                .gap_2()
                .child(div().text_sm().w(px(120.)).flex_none().child(label))
                .child(control)
        };
        let field = |input: &Entity<InputState>, width: f32| {
            div()
                .w(px(width))
                .child(Input::new(input).small())
                .into_any_element()
        };
        let span = |low: &Entity<InputState>, high: &Entity<InputState>| {
            h_flex()
                .gap_2()
                .child(field(low, 70.))
                .child(div().text_sm().child("to"))
                .child(field(high, 70.))
                .into_any_element()
        };
        let pick = |label: &'static str, select: &Choice| {
            h_flex()
                .gap_2()
                .child(div().text_sm().flex_none().child(label))
                .child(div().w(px(220.)).child(Select::new(select)))
        };
        let this = cx.entity().downgrade();
        let rows: Vec<Vec<Cell>> = self
            .tables
            .iter()
            .map(|t| vec![Cell::text(t.schema.clone()), Cell::text(t.name.clone())])
            .collect();
        let grid = EditGrid::new("random-tables", &self.tables_grid)
            .column("Schema", 160.)
            .column("Table", 320.)
            .rows(rows)
            .on_add("Add Tables", {
                let this = this.clone();
                move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.add_tables(window, cx));
                }
            })
            .on_remove("Remove Table", {
                let this = this.clone();
                move |ix: &usize, _, cx| {
                    let ix = *ix;
                    let _ = this.update(cx, |this, cx| {
                        if ix < this.tables.len() {
                            this.tables.remove(ix);
                        }
                        this.tables_grid.update(cx, |grid, cx| grid.clear(cx));
                        cx.notify();
                    });
                }
            })
            .remove_question("Remove the selected table from the list?");
        let check = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Self, bool)| {
            Checkbox::new(id)
                .label(label)
                .checked(on)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    set(this, *checked);
                    cx.notify();
                }))
        };
        let create = self.create;
        let form = v_flex()
            .id("random-form")
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .overflow_y_scrollbar()
            .child(section("Source", cx))
            .child(
                h_flex()
                    .gap_4()
                    .child(pick("Server:", &self.servers))
                    .child(pick("Database:", &self.database))
                    .when(self.has_schemas(cx), |row| {
                        row.child(pick("Schema:", &self.schema))
                    }),
            )
            .child(section("New Tables", cx))
            .child(
                h_flex()
                    .gap_6()
                    .child(check("create", "Make random tables", create, |t, on| {
                        t.create = on
                    }))
                    .child(
                        check("fill-new", "Fill them with rows", self.fill_new, |t, on| {
                            t.fill_new = on
                        })
                        .disabled(!create),
                    ),
            )
            .child(
                h_flex()
                    .gap_6()
                    .child(labelled("Table prefix:", field(&self.table_prefix, 160.)))
                    .child(labelled("Column prefix:", field(&self.column_prefix, 160.))),
            )
            .child(
                h_flex()
                    .gap_6()
                    .child(labelled(
                        "Tables:",
                        span(&self.min_tables, &self.max_tables),
                    ))
                    .child(labelled(
                        "Columns:",
                        span(&self.min_columns, &self.max_columns),
                    )),
            )
            .child(section("Existing Tables", cx))
            .child(grid.h(px(220.)))
            .child(section("Rows", cx))
            .child(
                h_flex()
                    .gap_6()
                    .child(labelled(
                        "Rows per table:",
                        span(&self.min_rows, &self.max_rows),
                    ))
                    .child(check("times", "Dates and times", self.times, |t, on| {
                        t.times = on
                    })),
            )
            .child(section("Status", cx))
            .child(
                div()
                    .h(px(180.))
                    .flex_none()
                    .border_1()
                    .border_color(border)
                    .rounded(cx.theme().radius)
                    .overflow_hidden()
                    .child(Editor::new(&self.status.editor).readonly(true).size_full()),
            );
        let button = |id: &'static str, label: &'static str| {
            Button::new(id).outline().label(label).disabled(busy)
        };
        v_flex()
            .size_full()
            .min_w_0()
            .track_focus(&self.focus)
            .child(form)
            .child(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        button("to-database", "Generate to Database")
                            .loading(busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.generate(Output::Database, window, cx)
                            })),
                    )
                    .child(button("to-script", "Generate Script").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.generate(Output::Script, window, cx)
                        }),
                    ))
                    .child(button("to-files", "Generate CSV Files").on_click(
                        cx.listener(|this, _, window, cx| this.generate_files(window, cx)),
                    ))
                    .child(
                        Button::new("close")
                            .outline()
                            .label("Close")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::Close))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child("Rows a table turns down are told in Status."),
                    ),
            )
    }
}
