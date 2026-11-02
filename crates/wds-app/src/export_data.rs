//! Tools › Export Data: the rows of tables and views written to files, a
//! file each or all in one, as the steps chose. Its tab shows how far each
//! has got, and exports again or opens the steps to change what it does.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use wds_catalog::data_compare::{self, DataColumn, TableColumn, ValueKind, table_columns};
use wds_catalog::schema_script::{self, Scripts};
use wds_catalog::scripts::{ScriptOptions, Scripted};
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Folder, Quote, Row};
use wds_jdbc::{Column, Connection, ResultTable, StatementResult};

use crate::connections::error_text;
use crate::data_compare::Services;
use crate::export::{self, Format, SqlTable, TableWriter};
use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::options::Options;
use crate::script_generator::{self as setup, READS_AT_ONCE, Settings, Tab};
use crate::servers::{Registration, ServerId};
use crate::work_area::{Document, DocumentEvent};

const TITLE: &str = "Export Data";
/// Where Options keeps the choices.
const KEPT: &str = "export_data";
/// The rows fetched and written at a time.
const CHUNK: usize = 5000;

/// The choices kept for the next export.
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub settings: export::Settings,
    pub one_file: bool,
    pub to_query: bool,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            settings: export::Settings {
                format: Format::Sql,
                ..export::Settings::default()
            },
            one_file: false,
            to_query: false,
        }
    }
}

pub fn kept(cx: &App) -> Kept {
    cx.global::<Options>()
        .kept(KEPT)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

fn keep(settings: &Settings, cx: &mut App) {
    let kept = Kept {
        settings: settings.export.clone(),
        one_file: settings.one_file,
        to_query: settings.to_query,
    };
    if let Ok(value) = serde_json::to_value(&kept) {
        cx.update_global::<Options, _>(|options, _| {
            options.keep(KEPT, value);
            let _ = options.save();
        });
    }
}

/// The folder exported to last, else home.
pub fn folder(settings: &export::Settings) -> PathBuf {
    settings
        .folder
        .clone()
        .filter(|folder| folder.is_dir())
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// A folder as typed: `~` is the home folder.
pub fn expand(text: &str) -> PathBuf {
    let home = dirs::home_dir();
    match (text, text.strip_prefix("~/"), home) {
        ("~", _, Some(home)) => home,
        (_, Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(text),
    }
}

/// The objects are of more than one schema, so their names say which.
fn several_schemas(objects: &[Scripted]) -> bool {
    objects.iter().any(|o| o.schema != objects[0].schema)
}

/// An object's name in the files.
fn label(object: &Scripted, several: bool) -> String {
    match several && !object.schema.is_empty() {
        true => format!("{}.{}", object.schema, object.name),
        false => object.name.clone(),
    }
}

/// `name` as a file's: what file systems do not take as `_`.
fn file_safe(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect()
}

fn one_file_name(settings: &Settings, objects: usize) -> String {
    let extension = settings.export.format.extension_for(objects);
    match settings.file_name.trim() {
        "" => {
            let base = match &settings.schema {
                Some(schema) if schema != &settings.database => {
                    format!("{}.{schema}", settings.database)
                }
                _ => settings.database.clone(),
            };
            format!("{}.{extension}", file_safe(&base))
        }
        name if Path::new(name).extension().is_some() => file_safe(name),
        name => format!("{}.{extension}", file_safe(name)),
    }
}

/// The files the export writes: one an object, or the one; none for a
/// Query Analyzer.
pub fn targets(settings: &Settings, objects: &[Scripted]) -> Vec<PathBuf> {
    if settings.to_query {
        return Vec::new();
    }
    let folder = folder(&settings.export);
    if settings.one_file {
        return vec![folder.join(one_file_name(settings, objects.len()))];
    }
    let several = several_schemas(objects);
    let extension = settings.export.format.extension();
    objects
        .iter()
        .map(|o| folder.join(format!("{}.{extension}", file_safe(&label(o, several)))))
        .collect()
}

/// Exports `objects` as `settings` say, in the tab `into` or a new one.
pub fn start(
    services: Services,
    settings: Settings,
    objects: Vec<Scripted>,
    into: Option<WeakEntity<ExportView>>,
    window: &mut Window,
    cx: &mut App,
) {
    keep(&settings, cx);
    let last = settings.clone();
    let _ = services
        .workspace
        .update(cx, |workspace, _| workspace.remember_script(last));
    let view = match into.and_then(|view| view.upgrade()) {
        Some(view) => {
            view.update(cx, |view, cx| view.set(settings, objects, cx));
            view
        }
        None => {
            let view = cx.new(|cx| ExportView::new(services.clone(), settings, objects, cx));
            let opened = view.clone();
            let _ = services.workspace.update(cx, |workspace, cx| {
                workspace.open_document(opened, window, cx)
            });
            view
        }
    };
    view.update(cx, |view, cx| view.run(window, cx));
}

#[derive(Clone, PartialEq)]
enum State {
    Waiting,
    Exporting,
    Done,
    Failed(String),
    Stopped,
}

struct Exported {
    object: Scripted,
    state: State,
    rows: usize,
    file: Option<PathBuf>,
}

enum Failure {
    Stopped,
    Error(String),
}

enum Event {
    Started(usize),
    Rows(usize, usize),
    Done(usize, Option<PathBuf>),
    Failed(usize, Failure),
    /// True when some characters had no place in the encoding.
    Finished(Result<bool, String>),
    /// The INSERTs, for a new Query Analyzer.
    Query(String),
}

/// What the export thread needs.
struct Job {
    reg: Registration,
    dialect: Dialect,
    quote: Quote,
    separator: String,
    settings: Settings,
    objects: Vec<Scripted>,
    targets: Vec<PathBuf>,
    /// The tables' CREATE statements: the dialect's preamble, then each
    /// table's own and those that follow its rows.
    scripts: Option<(Vec<String>, Vec<Scripts>)>,
}

pub struct ExportView {
    services: Services,
    settings: Settings,
    objects: Vec<Exported>,
    grid: Entity<GridState>,
    /// While it runs: what stops it.
    cancel: Option<Arc<AtomicBool>>,
    started: Option<Instant>,
    took: Option<Duration>,
    /// What stopped it before the tables: the login, the definitions.
    error: Option<String>,
    lost: bool,
    focus: FocusHandle,
}

impl ExportView {
    fn new(
        services: Services,
        settings: Settings,
        objects: Vec<Scripted>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            services,
            settings: settings.clone(),
            objects: Vec::new(),
            grid: cx.new(GridState::new),
            cancel: None,
            started: None,
            took: None,
            error: None,
            lost: false,
            focus: cx.focus_handle(),
        };
        view.set(settings, objects, cx);
        view
    }

    fn set(&mut self, settings: Settings, objects: Vec<Scripted>, cx: &mut Context<Self>) {
        self.settings = settings;
        self.objects = objects
            .into_iter()
            .map(|object| Exported {
                object,
                state: State::Waiting,
                rows: 0,
                file: None,
            })
            .collect();
        cx.notify();
    }

    fn running(&self) -> bool {
        self.cancel.is_some()
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        for exported in &mut self.objects {
            exported.state = State::Waiting;
            exported.rows = 0;
            exported.file = None;
        }
        (self.error, self.lost, self.took) = (None, false, None);
        self.started = Some(Instant::now());
        let settings = self.settings.clone();
        let (server, database) = (settings.server.clone(), settings.database.clone());
        let name = self.services.name(&server, cx);
        let Some(dialect) = self.services.dialect(&server, cx) else {
            return self.finish(Err(format!("{name} cannot be exported from yet.")), cx);
        };
        let reg = self
            .services
            .servers
            .update(cx, |servers, _| {
                servers.registration_with(&server, &database, settings.login.as_ref())
            })
            .ok()
            .flatten();
        let Some(reg) = reg else {
            let text = format!("Not connected to {name}; expand it in the Servers panel first.");
            return self.finish(Err(text), cx);
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        let options = cx.global::<Options>().clone();
        let tables: Vec<Scripted> = self
            .objects
            .iter()
            .map(|o| o.object.clone())
            .filter(|o| o.folder == Some(Folder::Tables))
            .collect();
        let sql = settings.export.format == Format::Sql;
        let scripts = (sql && settings.export.sql.create && !tables.is_empty())
            .then(|| read_scripts(&self.services, &settings, tables, dialect, &options, cx));
        let quote = options.quote(dialect);
        // A Query Analyzer splits a script as Options say.
        let separator = match settings.to_query {
            true => options.separator(dialect),
            false => settings
                .export
                .sql
                .separator
                .text(options.separator(dialect)),
        };
        cx.spawn_in(window, async move |this, cx| {
            let scripts = match scripts {
                Some(read) => match read.await {
                    Ok(scripts) => Some(scripts),
                    Err(err) => {
                        let _ = this.update(cx, |this, cx| this.finish(Err(err), cx));
                        return;
                    }
                },
                None => None,
            };
            let job = this.update(cx, |this, _| {
                // Tables go in the order their CREATEs run.
                if let Some((_, parts)) = &scripts {
                    let at = |o: &Scripted| {
                        parts
                            .iter()
                            .position(|p| p.object.schema == o.schema && p.object.name == o.name)
                            .unwrap_or(usize::MAX)
                    };
                    this.objects.sort_by_key(|e| at(&e.object));
                }
                let objects: Vec<Scripted> =
                    this.objects.iter().map(|e| e.object.clone()).collect();
                Job {
                    reg,
                    dialect,
                    quote,
                    separator,
                    targets: targets(&this.settings, &objects),
                    settings: this.settings.clone(),
                    objects,
                    scripts,
                }
            });
            let Ok(job) = job else {
                return;
            };
            let (sent, mut events) = mpsc::unbounded();
            let stop = cancel.clone();
            let spawned = std::thread::Builder::new()
                .name("wds-export".into())
                .spawn(move || export(job, &sent, &stop));
            if let Err(err) = spawned {
                let text = format!("The export could not start: {err}");
                let _ = this.update(cx, |this, cx| this.finish(Err(text), cx));
                return;
            }
            // Its elapsed time goes on while nothing else changes.
            let ticking = this.clone();
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let going = ticking
                        .update(cx, |this, cx| {
                            cx.notify();
                            this.running()
                        })
                        .unwrap_or(false);
                    if !going {
                        break;
                    }
                }
            })
            .detach();
            while let Some(event) = events.next().await {
                let heard = this.update_in(cx, |this, window, cx| this.event(event, window, cx));
                if heard.is_err() {
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Query(text) => {
                let settings = &self.settings;
                let (server, database) = (settings.server.clone(), settings.database.clone());
                let schema = settings.schema.clone();
                let _ = self.services.workspace.update(cx, |workspace, cx| {
                    workspace.open_query(&server, database, schema, &text, window, cx)
                });
            }
            Event::Started(ix) => self.objects[ix].state = State::Exporting,
            Event::Rows(ix, rows) => self.objects[ix].rows = rows,
            Event::Done(ix, file) => {
                self.objects[ix].state = State::Done;
                self.objects[ix].file = file;
            }
            Event::Failed(ix, Failure::Stopped) => self.objects[ix].state = State::Stopped,
            Event::Failed(ix, Failure::Error(err)) => self.objects[ix].state = State::Failed(err),
            Event::Finished(result) => self.finish(result, cx),
        }
        cx.notify();
    }

    fn finish(&mut self, result: Result<bool, String>, cx: &mut Context<Self>) {
        let stopped = self
            .cancel
            .take()
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed));
        self.took = self.started.map(|started| started.elapsed());
        match result {
            Ok(lost) => self.lost = lost,
            Err(err) => self.error = Some(err),
        }
        if stopped || self.error.is_some() {
            for exported in &mut self.objects {
                if matches!(exported.state, State::Waiting | State::Exporting) {
                    exported.state = State::Stopped;
                }
            }
        }
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        setup::open(
            self.services.clone(),
            self.settings.clone(),
            true,
            Some(Tab::Export(cx.entity().downgrade())),
            window,
            cx,
        );
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) {
        cx.open_with_system(&folder(&self.settings.export));
    }

    fn summary(&self) -> String {
        let total = self.objects.len();
        let done = self
            .objects
            .iter()
            .filter(|o| o.state == State::Done)
            .count();
        let rows: usize = self.objects.iter().map(|o| o.rows).sum();
        let time = self
            .took
            .or_else(|| self.started.map(|s| s.elapsed()))
            .unwrap_or_default();
        let time = format!("{}:{:02}", time.as_secs() / 60, time.as_secs() % 60);
        let failed = self
            .objects
            .iter()
            .filter(|o| matches!(o.state, State::Failed(_)))
            .count();
        let objects = if total == 1 { "object" } else { "objects" };
        match (self.running(), &self.error) {
            (true, _) => {
                let current = self
                    .objects
                    .iter()
                    .find(|o| o.state == State::Exporting)
                    .map(|o| format!("Exporting {}… ", o.object.name))
                    .unwrap_or_default();
                format!("{current}{done} of {total} {objects}, {rows} rows, {time}")
            }
            (false, Some(err)) => format!("Not exported: {err}"),
            (false, None) => {
                let mut text =
                    format!("Exported {done} of {total} {objects}, {rows} rows, in {time}.");
                if failed > 0 {
                    text.push_str(&format!(" {failed} failed."));
                }
                text
            }
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.running();
        let total = self.objects.len().max(1) as f32;
        let finished = self
            .objects
            .iter()
            .filter(|o| !matches!(o.state, State::Waiting | State::Exporting))
            .count() as f32;
        h_flex()
            .flex_wrap()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                tool_button("edit", AppIcon::SlidersHorizontal, "Change")
                    .ghost()
                    .small()
                    .disabled(running)
                    .on_click(cx.listener(|this, _, window, cx| this.change(window, cx))),
            )
            .child(
                tool_button("again", AppIcon::RefreshCw, "Export Again")
                    .ghost()
                    .small()
                    .disabled(running)
                    .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
            )
            .child(
                tool_button("stop", AppIcon::PlayerStop, "Stop")
                    .ghost()
                    .small()
                    .disabled(!running)
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
            .child(
                tool_button("folder", AppIcon::FolderOpen, "Open Folder")
                    .ghost()
                    .small()
                    .disabled(self.settings.to_query)
                    .on_click(cx.listener(|this, _, _, cx| this.open_folder(cx))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .ml_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .when(running, |status| {
                        status.child(
                            Bar::new("exporting")
                                .small()
                                .w(px(160.))
                                .value(100. * finished / total),
                        )
                    })
                    .child(self.summary()),
            )
    }

    fn render_objects(&self) -> EditGrid {
        let several = several_schemas(
            &self
                .objects
                .iter()
                .map(|o| o.object.clone())
                .collect::<Vec<_>>(),
        );
        let rows: Vec<Vec<Cell>> = self
            .objects
            .iter()
            .map(|exported| {
                let kind = exported.object.folder.map_or("", |f| f.singular());
                let state = match &exported.state {
                    State::Waiting => "Waiting".to_owned(),
                    State::Exporting => "Exporting".to_owned(),
                    State::Done => "Done".to_owned(),
                    State::Failed(err) => format!("Failed: {}", err.lines().next().unwrap_or("")),
                    State::Stopped => "Stopped".to_owned(),
                };
                let file = match (&exported.file, self.settings.to_query) {
                    (Some(file), _) => file.display().to_string(),
                    (None, true) if exported.state == State::Done => "Query Analyzer".into(),
                    (None, _) => String::new(),
                };
                vec![
                    Cell::text(kind),
                    Cell::text(label(&exported.object, several)),
                    Cell::text(exported.rows.to_string()),
                    Cell::text(state),
                    Cell::text(file),
                ]
            })
            .collect();
        EditGrid::new("export-objects", &self.grid)
            .column("Type", 80.)
            .column("Name", 240.)
            .column("Rows", 100.)
            .column("Status", 260.)
            .column("File", 420.)
            .rows(rows)
            .editable(false)
    }
}

impl Drop for ExportView {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// The tables' CREATE statements, each table's apart, in the order they
/// run.
fn read_scripts(
    services: &Services,
    settings: &Settings,
    tables: Vec<Scripted>,
    dialect: Dialect,
    options: &Options,
    cx: &mut App,
) -> impl std::future::Future<Output = Result<(Vec<String>, Vec<Scripts>), String>> + use<> {
    let o = ScriptOptions {
        qualify: settings.export.sql.qualify,
        ..crate::workspace::script_options(options, dialect)
    };
    let schema = match dialect.layout() {
        Layout::DatabaseIsSchema => Some(settings.database.clone()),
        _ => settings.schema.clone(),
    };
    let generate = schema_script::Settings {
        create: true,
        drop: false,
        full_tables: true,
    };
    let plan = schema_script::plan(
        dialect,
        &tables,
        &generate,
        &o,
        &settings.database,
        schema.as_deref(),
    );
    let servers = services.servers.clone();
    let (server, database, login) = (
        settings.server.clone(),
        settings.database.clone(),
        settings.login.clone(),
    );
    let mut cx = cx.to_async();
    async move {
        let mut rows = Vec::with_capacity(plan.reads.len());
        for reads in plan.reads.chunks(READS_AT_ONCE) {
            rows.extend(
                servers
                    .update(&mut cx, |servers, _| {
                        servers.query_all_as(&server, &database, login.as_ref(), reads.to_vec())
                    })
                    .map_err(|_| "The window was closed.".to_owned())?
                    .await?,
            );
        }
        Ok(plan.by_object(dialect, &o, &rows))
    }
}

/// Runs on a thread of its own, with a connection of its own.
fn export(job: Job, events: &mpsc::UnboundedSender<Event>, cancel: &AtomicBool) {
    let send = |event: Event| {
        let _ = events.unbounded_send(event);
    };
    let mut conn = None;
    if let Err(err) = crate::session::connect(&mut conn, &job.reg) {
        return send(Event::Finished(Err(error_text(&err.to_string()))));
    }
    let conn = conn.expect("connected above");
    let result = export_all(&job, &conn, &send, cancel);
    send(Event::Finished(result));
}

fn export_all(
    job: &Job,
    conn: &Connection,
    send: &dyn Fn(Event),
    cancel: &AtomicBool,
) -> Result<bool, String> {
    let sql = job.settings.export.format == Format::Sql;
    let separator = job.separator.as_str();
    let (preamble, parts) = match &job.scripts {
        Some((preamble, parts)) => (preamble.as_slice(), parts.as_slice()),
        None => (&[][..], &[][..]),
    };
    let mut lost = false;
    let several = job.objects.len() > 1;
    let mut one = match (
        job.settings.to_query,
        job.settings.one_file,
        job.targets.first(),
    ) {
        (true, ..) => Some(TableWriter::in_memory(&job.settings.export, several)),
        (false, true, Some(path)) => {
            Some(TableWriter::create(path, &job.settings.export, several)?)
        }
        _ => None,
    };
    if let (true, Some(writer)) = (sql, &mut one) {
        let own: Vec<String> = preamble
            .iter()
            .cloned()
            .chain(parts.iter().flat_map(|p| p.own.clone()))
            .collect();
        writer.statements(&own, separator)?;
    }
    for (ix, object) in job.objects.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        send(Event::Started(ix));
        let part = parts
            .iter()
            .find(|p| p.object.schema == object.schema && p.object.name == object.name);
        let done = export_object(job, conn, ix, one.as_mut(), part, send, cancel);
        match done {
            Ok(missing) => {
                lost |= missing;
                send(Event::Done(
                    ix,
                    job.targets
                        .get(ix.min(job.targets.len().saturating_sub(1)))
                        .cloned(),
                ));
            }
            Err(failure) => send(Event::Failed(ix, failure)),
        }
    }
    if let Some(mut writer) = one {
        if sql {
            let linked: Vec<String> = parts.iter().flat_map(|p| p.linked.clone()).collect();
            writer.statements(&linked, separator)?;
        }
        match job.settings.to_query {
            true => {
                let text = writer.finish_text()?;
                if !cancel.load(Ordering::Relaxed) {
                    send(Event::Query(text));
                }
            }
            false => lost |= writer.finish()?,
        }
    }
    Ok(lost)
}

/// The rows as Data Masking shows them, and the columns' names.
pub(crate) fn masked(
    reg: &Registration,
    sql: &str,
    columns: &[Column],
    rows: Vec<Row>,
) -> (Vec<Column>, Vec<Row>) {
    let mut results = [StatementResult::Rows(ResultTable {
        columns: columns.to_vec(),
        rows,
        truncated: false,
    })];
    wds_service::masking::apply(reg, sql, &mut results);
    match results {
        [StatementResult::Rows(table)] => (table.columns, table.rows),
        _ => unreachable!("rows stay rows"),
    }
}

/// What INSERTs into the object need.
fn sql_table(
    job: &Job,
    object: &Scripted,
    described: &[TableColumn],
    columns: &[Column],
) -> SqlTable {
    let dialect = job.dialect;
    let table = match job.settings.export.sql.qualify && !object.schema.is_empty() {
        true => dialect.qualified(&object.schema, &object.name, job.quote),
        false => dialect.name(&object.name, job.quote),
    };
    let columns = columns
        .iter()
        .map(|column| {
            let about = described
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(&column.name));
            DataColumn {
                name: column.name.clone(),
                kind: match about.is_some_and(|c| c.hex) {
                    true => ValueKind::Binary,
                    false => ValueKind::of_sql_type(column.sql_type),
                },
                identity: column.auto_increment,
                generated: about.is_some_and(|c| c.generated),
            }
        })
        .collect();
    SqlTable {
        dialect,
        table,
        columns,
        quote: job.quote,
        separator: job.separator.clone(),
    }
}

/// One object's rows, into the one file or a file of its own; true when
/// some characters had no place in the encoding.
fn export_object(
    job: &Job,
    conn: &Connection,
    ix: usize,
    mut one: Option<&mut TableWriter>,
    part: Option<&Scripts>,
    send: &dyn Fn(Event),
    cancel: &AtomicBool,
) -> Result<bool, Failure> {
    let failed = |err: String| Failure::Error(err);
    let object = &job.objects[ix];
    let dialect = job.dialect;
    let sql_format = job.settings.export.format == Format::Sql;
    let several = several_schemas(&job.objects);
    let name = label(object, several);
    let described = conn
        .query(dialect.data_columns(), &[&object.schema, &object.name])
        .map_err(|err| failed(error_text(&err.to_string())))?;
    let described = table_columns(&described.rows);
    if described.is_empty() {
        return Err(failed("Its columns could not be read.".into()));
    }
    let key = data_compare::primary_key(&described);
    let select = data_compare::select(
        dialect,
        &object.schema,
        &object.name,
        &described,
        &[],
        &key,
        "",
        job.quote,
    )
    .map_err(failed)?;
    // PostgreSQL's driver fetches a chunk at a time only in a transaction;
    // SQL Server reads memory-optimized tables only outside one.
    // It reads only: rolled back when dropped.
    let transaction = match dialect {
        Dialect::Postgres => conn.transaction().ok(),
        _ => None,
    };
    let file_of_its_own = one.is_none();
    let mut own: Option<TableWriter> = None;
    let (mut begun, mut stopped) = (false, false);
    let mut rows = 0;
    let mut error = None;
    let fetched = conn.query_chunks(&select, CHUNK, |columns, chunk| {
        if cancel.load(Ordering::Relaxed) {
            stopped = true;
            return false;
        }
        let count = chunk.len();
        let step = || -> Result<(), String> {
            let (shown, chunk) = masked(&job.reg, &select, columns, chunk);
            let writer = match one.as_deref_mut() {
                Some(writer) => writer,
                None => {
                    if own.is_none() {
                        let mut writer =
                            TableWriter::create(&job.targets[ix], &job.settings.export, false)?;
                        if let (true, Some((preamble, _))) = (sql_format, &job.scripts) {
                            let statements: Vec<String> = preamble
                                .iter()
                                .chain(part.map_or(&[][..], |p| &p.own))
                                .cloned()
                                .collect();
                            writer.statements(&statements, &job.separator)?;
                        }
                        own = Some(writer);
                    }
                    own.as_mut().expect("made above")
                }
            };
            if !begun {
                let sql = sql_format.then(|| sql_table(job, object, &described, columns));
                writer.begin(&name, &shown, sql)?;
                begun = true;
            }
            writer.rows(chunk)
        };
        match step() {
            Ok(()) => {
                rows += count;
                send(Event::Rows(ix, rows));
                true
            }
            Err(err) => {
                error = Some(err);
                false
            }
        }
    });
    drop(transaction);
    let linked = match (one.is_some(), part) {
        (false, Some(part)) => part.linked.as_slice(),
        _ => &[],
    };
    let mut ended = Ok(());
    if begun {
        let writer = match one {
            Some(writer) => Some(writer),
            None => own.as_mut(),
        };
        if let Some(writer) = writer {
            ended = writer.end_table(linked, &job.separator);
        }
    }
    let made = own.is_some();
    let finished = own.map_or(Ok(false), TableWriter::finish);
    let outcome = match (error, fetched, ended, finished) {
        (Some(err), ..) => Err(failed(err)),
        (_, Err(err), ..) => Err(failed(error_text(&err.to_string()))),
        (_, _, Err(err), _) | (.., Err(err)) => Err(failed(err)),
        _ if stopped => Err(Failure::Stopped),
        (.., Ok(lost)) => Ok(lost),
    };
    // Half a table's file is not left to be taken for all of it.
    if outcome.is_err() && file_of_its_own && made {
        let _ = std::fs::remove_file(&job.targets[ix]);
    }
    outcome
}

impl EventEmitter<DocumentEvent> for ExportView {}

impl Focusable for ExportView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for ExportView {
    fn title(&self, cx: &App) -> SharedString {
        format!("{TITLE}: {}", self.settings.label(&self.services, cx)).into()
    }

    fn server(&self) -> Option<&ServerId> {
        Some(&self.settings.server)
    }

    fn has_changes(&self, _: &App) -> bool {
        self.running()
    }

    fn discard_text(&self) -> &'static str {
        "Closing the tab stops the export."
    }
}

impl Render for ExportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lost = (self.lost && !self.running()).then(|| {
            format!(
                "Some characters have no place in {}; they were written as ?.",
                self.settings.export.encoding
            )
        });
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(self.render_toolbar(cx))
            .when_some(lost, |view, note| {
                view.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(cx.theme().warning)
                        .child(note),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .child(self.render_objects().flex_1()),
            )
    }
}
