//! Tools › Schema Script Generator, Server Script Generator, ER Diagram
//! Generator and Export Data: steps that choose a database's objects, or
//! the server's own, and how they are scripted, drawn or exported. The
//! script, diagram or export opens in a tab of its own, which opens the
//! steps again to change them and make it anew.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::animation::ease_in_out_cubic;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress as Bar;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IndexPath, Sizable, StyledExt, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::scripts::{Reads, Scripted};
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Expand, Folder, Node};
use wds_catalog::{Row, schema_script, server_script};

use crate::connections::LoginAs;
use crate::data_compare::Services;
use crate::er_view::{self, ErView};
use crate::export::{self, Format, Listed as _};
use crate::export_data::{self, ExportView};
use crate::format_options::{self, FormatOptions};
use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::script_generator_view::ScriptView;
use crate::server_tree::{Picked, ServerTree};
use crate::servers::ServerId;
use crate::table_form::{Choice, choice, input, picked};

const WIDTH: f32 = 960.;
const BODY_HEIGHT: f32 = 630.;
/// How far a step's card points onwards.
const ARROW: f32 = 18.;
const ALL_SCHEMAS: &str = "All schemas";
/// A session with no role.
const NORMAL: &str = "Normal";
/// Definitions read per round trip, between progress reports.
pub(crate) const READS_AT_ONCE: usize = 8;

/// How far a script is: what is being done, and the percent done.
#[derive(Clone)]
pub struct Progress {
    pub doing: String,
    pub percent: f32,
}

pub(crate) type Report = Rc<dyn Fn(Progress, &mut AsyncApp)>;

/// The statements, from the rows of the reads.
type Write = Box<dyn FnOnce(&[Vec<Row>]) -> Vec<String>>;

pub(crate) fn report(report: &Report, doing: impl Into<String>, percent: f32, cx: &mut AsyncApp) {
    let doing = doing.into();
    report(Progress { doing, percent }, cx);
}

/// An object as the generator keeps it out: its folder, schema and name.
pub type Key = (Folder, String, String);

/// What the steps make: a script of a database's objects or of the
/// server's own, a diagram of a database's tables, or files of their rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generator {
    Schema,
    Server,
    Er,
    Data,
}

/// The tab Generate shows its work in again.
#[derive(Clone)]
pub enum Tab {
    Script(WeakEntity<ScriptView>),
    Diagram(WeakEntity<ErView>),
    Export(WeakEntity<ExportView>),
}

/// What a script is of and holds.
#[derive(Clone)]
pub struct Settings {
    pub generator: Generator,
    pub server: ServerId,
    pub database: String,
    /// `None`: every schema.
    pub schema: Option<String>,
    pub folders: Vec<Folder>,
    /// Objects of those folders left out; any made since are scripted.
    pub excluded: HashSet<Key>,
    pub create: bool,
    pub drop: bool,
    pub conditional_drop: bool,
    pub full_tables: bool,
    pub grants: bool,
    pub qualify: bool,
    pub header: bool,
    /// A diagram's boxes show the columns' types, and only the key columns.
    pub types: bool,
    pub keys_only: bool,
    /// Another login than the server's own.
    pub login: Option<LoginAs>,
    /// The one object of its kind checked when the steps open, the rest of
    /// the kind left out.
    pub only: Option<(Folder, String)>,
    /// Export Data's: how rows are written, and into what.
    pub export: export::Settings,
    pub one_file: bool,
    /// The one file's name; empty names it after the database.
    pub file_name: String,
    /// The INSERTs go in a new Query Analyzer, not a file.
    pub to_query: bool,
}

impl Settings {
    /// For `server`, with the Scripting Options as they are.
    pub fn new(
        server: ServerId,
        database: String,
        schema: Option<String>,
        dialect: Option<Dialect>,
        cx: &App,
    ) -> Self {
        let defaults = dialect.map(|d| crate::workspace::script_options(cx.global::<Options>(), d));
        Self {
            generator: Generator::Schema,
            server,
            database,
            schema,
            folders: Vec::new(),
            excluded: HashSet::new(),
            create: true,
            drop: false,
            conditional_drop: defaults.as_ref().is_some_and(|o| o.conditional_drop),
            full_tables: true,
            grants: defaults.as_ref().is_some_and(|o| o.grants),
            qualify: true,
            header: true,
            types: true,
            keys_only: false,
            login: None,
            only: None,
            export: export::Settings::default(),
            one_file: false,
            file_name: String::new(),
            to_query: false,
        }
    }

    /// The server's own objects of `server`.
    pub fn of_server(server: ServerId, dialect: Option<Dialect>, cx: &App) -> Self {
        Self {
            generator: Generator::Server,
            grants: true,
            ..Self::new(server, String::new(), None, dialect, cx)
        }
    }

    /// A diagram of the tables of `server`'s `database`.
    pub fn of_diagram(
        server: ServerId,
        database: String,
        schema: Option<String>,
        dialect: Option<Dialect>,
        cx: &App,
    ) -> Self {
        Self {
            generator: Generator::Er,
            folders: vec![Folder::Tables],
            qualify: false,
            ..Self::new(server, database, schema, dialect, cx)
        }
    }

    /// The rows of the tables and views of `server`'s `database`, written
    /// as they were last.
    pub fn of_export(
        server: ServerId,
        database: String,
        schema: Option<String>,
        dialect: Option<Dialect>,
        cx: &App,
    ) -> Self {
        let kept = export_data::kept(cx);
        Self {
            generator: Generator::Data,
            folders: vec![Folder::Tables, Folder::Views],
            export: kept.settings,
            one_file: kept.one_file,
            to_query: kept.to_query,
            ..Self::new(server, database, schema, dialect, cx)
        }
    }

    pub fn title(&self) -> &'static str {
        match self.generator {
            Generator::Schema => "Schema Script Generator",
            Generator::Server => "Server Script Generator",
            Generator::Er => "ER Diagram Generator",
            Generator::Data => "Export Data",
        }
    }

    /// `server › database › schema` for titles; the server alone for its
    /// own objects.
    pub fn label(&self, services: &Services, cx: &App) -> String {
        let server = services.name(&self.server, cx);
        if self.generator == Generator::Server {
            return server;
        }
        match &self.schema {
            Some(schema) if schema != &self.database => {
                format!("{server} › {} › {schema}", self.database)
            }
            _ => format!("{server} › {}", self.database),
        }
    }
}

/// The objects of `folders`, as the tree lists them; `listing` hears of each
/// folder read, and how many there are.
pub(crate) fn list<F: Fn(usize, usize, &mut AsyncApp) + 'static>(
    services: &Services,
    settings: &Settings,
    dialect: Dialect,
    folders: Vec<Folder>,
    listing: F,
    cx: &mut App,
) -> impl Future<Output = Result<Vec<Scripted>, String>> + use<F> {
    let servers = services.servers.clone();
    let generator = settings.generator;
    let (server, database) = (
        settings.server.clone(),
        source_database(services, settings, cx),
    );
    let (chosen, login) = (settings.schema.clone(), settings.login.clone());
    let mut cx = cx.to_async();
    async move {
        let run = |db: String, sql: &'static str, params: Vec<String>, cx: &mut AsyncApp| {
            servers
                .update(cx, |servers, _| {
                    servers.query_all_as(&server, &db, login.as_ref(), vec![(sql, params)])
                })
                .map_err(|_| "The window was closed.".to_owned())
        };
        if generator == Generator::Server {
            let mut objects = Vec::new();
            for (ix, &folder) in folders.iter().enumerate() {
                listing(ix, folders.len(), &mut cx);
                let Some(kind) = server_script::kind(dialect, folder) else {
                    continue;
                };
                let rows = run(database.clone(), kind.list, Vec::new(), &mut cx)?.await?;
                let text =
                    |row: &Row, ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
                objects.extend(rows[0].iter().map(|row| Scripted {
                    folder: Some(folder),
                    schema: text(row, 0),
                    name: text(row, 1),
                    table: String::new(),
                }));
            }
            return Ok(objects);
        }
        let schemas = match (dialect.layout(), &chosen) {
            (Layout::DatabaseIsSchema, _) => vec![database.clone()],
            (Layout::Folders, _) => vec![dialect.completion().default_schema.to_owned()],
            (_, Some(schema)) => vec![schema.clone()],
            (_, None) => {
                let rows = run(
                    database.clone(),
                    dialect.catalog().schemas(),
                    vec![],
                    &mut cx,
                )?
                .await?;
                let system = dialect.catalog().system_schemas();
                rows[0]
                    .iter()
                    .map(|row| row.first().cloned().flatten().unwrap_or_default())
                    .filter(|schema| !system.contains(&schema.as_str()))
                    .collect()
            }
        };
        let mut objects = Vec::new();
        let total = schemas.len() * folders.len();
        for (ix, (schema, &folder)) in schemas
            .iter()
            .flat_map(|schema| folders.iter().map(move |folder| (schema, folder)))
            .enumerate()
        {
            listing(ix, total, &mut cx);
            let node = Node::Folder {
                db: database.clone(),
                schema: schema.clone(),
                folder,
            };
            let Expand::Query(query) = dialect.expand(&node) else {
                continue;
            };
            let db = query.database.clone().unwrap_or_else(|| database.clone());
            let rows = run(db, query.sql, query.params.clone(), &mut cx)?.await?;
            for child in query.children.list(&node, &rows[0]) {
                if let Node::Object {
                    schema,
                    name,
                    table,
                    ..
                } = child.node
                {
                    // SQL Server's folders list every schema.
                    if chosen.as_ref().is_some_and(|c| c != &schema)
                        && dialect.layout() == Layout::Folders
                    {
                        continue;
                    }
                    objects.push(Scripted {
                        folder: Some(folder),
                        schema,
                        name,
                        table,
                    });
                }
            }
        }
        Ok(objects)
    }
}

/// The script of `settings`: their objects read, ordered and scripted, with
/// `progress` told how far it is.
pub fn generate<F: Fn(Progress, &mut AsyncApp) + 'static>(
    services: &Services,
    settings: Settings,
    progress: F,
    cx: &mut App,
) -> impl Future<Output = Result<String, String>> + use<F> {
    let progress: Report = Rc::new(progress);
    let dialect = services.dialect(&settings.server, cx);
    let label = settings.label(services, cx);
    let name = services.name(&settings.server, cx);
    let database = source_database(services, &settings, cx);
    let options = cx.global::<Options>().clone();
    let servers = services.servers.clone();
    let listing = {
        let progress = progress.clone();
        move |done: usize, total: usize, cx: &mut AsyncApp| {
            let percent = 20. * done as f32 / total.max(1) as f32;
            report(&progress, "Listing the objects…", percent, cx);
        }
    };
    let listed = dialect.map(|dialect| {
        list(
            services,
            &settings,
            dialect,
            settings.folders.clone(),
            listing,
            cx,
        )
    });
    let mut cx = cx.to_async();
    async move {
        let (Some(dialect), Some(listed)) = (dialect, listed) else {
            return Err(format!("{name} cannot be scripted yet."));
        };
        if matches!(settings.generator, Generator::Er | Generator::Data) {
            return Err("Only scripts are generated here.".into());
        }
        let objects: Vec<Scripted> = listed
            .await?
            .into_iter()
            .filter(|o| !settings.excluded.contains(&key(o)))
            .collect();
        let o = wds_catalog::scripts::ScriptOptions {
            qualify: settings.qualify,
            conditional_drop: settings.conditional_drop,
            grants: settings.grants,
            ..crate::workspace::script_options(&options, dialect)
        };
        let (reads, write): (Reads, Write) = match settings.generator {
            Generator::Schema => {
                let generate = schema_script::Settings {
                    create: settings.create,
                    drop: settings.drop,
                    full_tables: settings.full_tables,
                };
                let schema = match dialect.layout() {
                    Layout::DatabaseIsSchema => Some(settings.database.as_str()),
                    _ => settings.schema.as_deref(),
                };
                let plan = schema_script::plan(dialect, &objects, &generate, &o, &database, schema);
                let o = o.clone();
                (
                    plan.reads.clone(),
                    Box::new(move |rows| plan.statements(dialect, &o, rows)),
                )
            }
            Generator::Server => {
                let generate = server_script::Settings {
                    create: settings.create,
                    drop: settings.drop,
                    grants: settings.grants,
                };
                let plan = server_script::plan(dialect, &objects, &generate, &o);
                let (o, objects) = (o.clone(), objects.clone());
                (
                    plan.reads.clone(),
                    Box::new(move |rows| plan.statements(dialect, &objects, &generate, &o, rows)),
                )
            }
            Generator::Er | Generator::Data => unreachable!("not a script"),
        };
        let doing = format!("Reading the definitions of {} objects…", objects.len());
        let total = reads.len().max(1) as f32;
        let mut rows = Vec::with_capacity(reads.len());
        for reads in reads.chunks(READS_AT_ONCE) {
            let percent = 20. + 75. * rows.len() as f32 / total;
            report(&progress, doing.as_str(), percent, &mut cx);
            rows.extend(
                servers
                    .update(&mut cx, |servers, _| {
                        let (server, login) = (&settings.server, settings.login.as_ref());
                        servers.query_all_as(server, &database, login, reads.to_vec())
                    })
                    .map_err(|_| "The window was closed.".to_owned())?
                    .await?,
            );
        }
        report(&progress, "Ordering and writing the script…", 95., &mut cx);
        let statements = write(&rows);
        let mut text = String::new();
        if settings.header {
            let (of, kinds): (&str, Vec<&str>) = match settings.generator {
                Generator::Schema | Generator::Er | Generator::Data => (
                    "Schema",
                    settings.folders.iter().map(|f| f.label()).collect(),
                ),
                Generator::Server => (
                    "Server",
                    settings
                        .folders
                        .iter()
                        .filter_map(|f| server_script::kind(dialect, *f).map(|k| k.label))
                        .collect(),
                ),
            };
            text.push_str(&format!("-- {of} script of {label}\n"));
            text.push_str(&format!("-- {}\n", kinds.join(", ")));
            if statements
                .iter()
                .any(|sql| sql.contains(server_script::PASSWORD))
            {
                text.push_str(&format!(
                    "-- Users log in with {}: replace it before running.\n",
                    server_script::PASSWORD
                ));
            }
            text.push_str(&format!(
                "-- Made by Water Data Studio on {}\n\n",
                chrono::Local::now().format("%Y-%m-%d %H:%M")
            ));
        }
        text.push_str(&wds_catalog::script(
            &statements,
            &options.separator(dialect),
        ));
        Ok(text)
    }
}

/// The database the steps read in: the one chosen, or for the server's own
/// objects the one the server is registered with.
fn source_database(services: &Services, settings: &Settings, cx: &App) -> String {
    match settings.generator {
        Generator::Schema | Generator::Er | Generator::Data => settings.database.clone(),
        Generator::Server => services
            .registry
            .read(cx)
            .get(&settings.server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default(),
    }
}

/// What sessions on `server` can connect as: [`NORMAL`], then its type's
/// roles.
fn roles(services: &Services, server: &ServerId, cx: &App) -> Vec<SharedString> {
    let roles = services
        .registry
        .read(cx)
        .get(server)
        .and_then(|reg| crate::servers::by_name(&reg.server_type))
        .and_then(|ty| ty.naming.as_ref())
        .map_or(&[][..], |naming| naming.roles);
    std::iter::once(NORMAL)
        .chain(roles.iter().copied())
        .map(SharedString::from)
        .collect()
}

fn step_index(step: Step) -> usize {
    STEPS.iter().position(|(s, _)| *s == step).unwrap_or(0)
}

/// What a step is for, and its picture.
fn about(step: Step, generator: Generator) -> (&'static str, AppIcon) {
    match (step, generator) {
        (Step::Server, _) => ("Select the database server", AppIcon::Database),
        (Step::Objects, Generator::Er | Generator::Data) => {
            ("Choose tables and views", AppIcon::Layers)
        }
        (Step::Objects, _) => ("Choose the objects to script", AppIcon::Layers),
        (Step::Options, Generator::Er) => ("Set what the boxes show", AppIcon::Settings),
        (Step::Options, Generator::Data) => ("Set where and how rows go", AppIcon::FileOutput),
        (Step::Options, _) => ("Set how the script is written", AppIcon::Settings),
    }
}

/// A step's card behind its content: its right side an arrow, its left
/// side `notched` to take the arrow of the card before.
fn arrow_panel(notched: bool, fill: Option<Hsla>, edge: Option<Hsla>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (left, right) = (bounds.left(), bounds.right());
            let (top, bottom, middle) = (bounds.top(), bounds.bottom(), bounds.center().y);
            let arrow = px(ARROW);
            let mut points = vec![
                point(left, top),
                point(right - arrow, top),
                point(right, middle),
                point(right - arrow, bottom),
                point(left, bottom),
            ];
            if notched {
                points.push(point(left + arrow, middle));
            }
            let paths = [
                fill.map(|color| (PathBuilder::fill(), color)),
                edge.map(|color| (PathBuilder::stroke(px(1.)), color)),
            ];
            for (mut path, color) in paths.into_iter().flatten() {
                path.add_polygon(&points, true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

pub(crate) fn key(object: &Scripted) -> Key {
    (
        object.folder.unwrap_or(Folder::Tables),
        object.schema.clone(),
        object.name.clone(),
    )
}

/// Opens the steps with `settings`, at the objects when the server is
/// `chosen`; Generate shows its work in `into`, or in a new tab.
pub fn open(
    services: Services,
    settings: Settings,
    chosen: bool,
    into: Option<Tab>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = settings.title();
    let view = cx.new(|cx| GeneratorDialog::new(services, settings, chosen, into, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        let busy = view.read(cx).progress.is_some();
        dialog
            .title(title)
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .close_button(!busy)
            .keyboard(!busy)
            .child(view.clone())
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Server,
    Objects,
    Options,
}

const STEPS: [(Step, &str); 3] = [
    (Step::Server, "Server"),
    (Step::Objects, "Objects"),
    (Step::Options, "Options"),
];

struct Listed {
    object: Scripted,
    checked: bool,
}

struct GeneratorDialog {
    services: Services,
    step: Step,
    server: ServerId,
    servers: Entity<ServerTree>,
    /// Whether another login than the server's own is used.
    another: bool,
    login: Entity<InputState>,
    password: Entity<InputState>,
    role: Choice,
    /// The server and login the databases were read as.
    databases_for: Option<(ServerId, Option<LoginAs>)>,
    database: Choice,
    schema: Choice,
    /// The dialect's folders, and whether each is scripted.
    folders: Vec<(Folder, bool)>,
    /// The objects of every folder, once read for the source they are of.
    listed: Vec<Listed>,
    listed_for: Option<(ServerId, String, Option<String>, Option<LoginAs>)>,
    excluded: HashSet<Key>,
    /// While the objects are read: the percent read.
    listing: Option<f32>,
    filter: Entity<InputState>,
    grid: Entity<GridState>,
    settings: Settings,
    /// While a script is generated: how far it is.
    progress: Option<Progress>,
    /// See [`Settings::only`]; applied once the objects are read.
    only: Option<(Folder, String)>,
    /// Export Data's choices of the file.
    export: Option<FormatOptions>,
    folder: Entity<InputState>,
    file_name: Entity<InputState>,
    /// The step left last, and how many moves there were: each move
    /// slides the highlight over and the page in.
    moved_from: Step,
    moves: usize,
    into: Option<Tab>,
    _subscriptions: Vec<Subscription>,
}

impl GeneratorDialog {
    fn new(
        services: Services,
        mut settings: Settings,
        chosen: bool,
        into: Option<Tab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let offered: fn(&crate::servers::Registration) -> bool = match settings.generator {
            Generator::Schema | Generator::Er | Generator::Data => {
                |reg| crate::servers::dialect(&reg.server_type).is_some()
            }
            Generator::Server => |reg| {
                crate::servers::dialect(&reg.server_type)
                    .is_some_and(|d| !server_script::kinds(d).is_empty())
            },
        };
        let servers =
            cx.new(|cx| ServerTree::new(services.registry.clone(), offered, &settings.server, cx));
        let only = settings.only.take();
        let one = |name: &str| -> Vec<SharedString> {
            (!name.is_empty())
                .then(|| name.to_owned().into())
                .into_iter()
                .collect()
        };
        let schema = settings
            .schema
            .clone()
            .unwrap_or_else(|| ALL_SCHEMAS.into());
        let database = choice(&one(&settings.database), &settings.database, window, cx);
        let schemas = choice(&one(&schema), &schema, window, cx);
        let given = settings.login.clone().unwrap_or(LoginAs {
            login: String::new(),
            password: String::new(),
            role: String::new(),
        });
        let login = cx.new(|cx| InputState::new(window, cx).default_value(given.login));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .default_value(given.password)
        });
        let role = match given.role.as_str() {
            "" => NORMAL,
            role => role,
        };
        let role = choice(&roles(&services, &settings.server, cx), role, window, cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let export = (settings.generator == Generator::Data).then(|| {
            let mut options = FormatOptions::new(settings.export.clone(), Format::ALL, window, cx);
            options.query = settings.to_query;
            options
        });
        let folder = export_data::folder(&settings.export);
        let folder = input(&folder.display().to_string(), window, cx);
        let file_name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Named after the database")
                .default_value(settings.file_name.clone())
        });
        let mut subscriptions = vec![
            cx.subscribe_in(&servers, window, |this, _, picked: &Picked, window, cx| {
                if this.server != picked.0 {
                    this.server = picked.0.clone();
                    this.folders = this.dialect_folders(cx);
                    for select in [&this.database, &this.schema] {
                        select.update(cx, |select, cx| select.set_items(vec![], window, cx));
                    }
                    let roles = roles(&this.services, &this.server, cx);
                    this.role.update(cx, |select, cx| {
                        select.set_items(roles, window, cx);
                        select.set_selected_value(&SharedString::from(NORMAL), window, cx);
                    });
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &database,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.load_schemas(window, cx);
                },
            ),
            cx.subscribe_in(
                &schemas,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.list_objects(window, cx);
                },
            ),
            cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        if let Some(export) = &export {
            subscriptions.push(cx.subscribe_in(
                &export.format,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.format_changed(window, cx)
                },
            ));
        }
        let mut this = Self {
            services,
            step: Step::Server,
            server: settings.server.clone(),
            servers,
            another: settings.login.is_some(),
            login,
            password,
            role,
            databases_for: None,
            database,
            schema: schemas,
            folders: Vec::new(),
            listed: Vec::new(),
            listed_for: None,
            excluded: settings.excluded.clone(),
            listing: None,
            filter,
            grid: cx.new(GridState::new),
            settings,
            progress: None,
            only,
            export,
            folder,
            file_name,
            moved_from: Step::Server,
            moves: 0,
            into,
            _subscriptions: subscriptions,
        };
        this.folders = this.dialect_folders(cx);
        if chosen && this.dialect(cx).is_some() {
            this.step = Step::Objects;
            // Once shown, so a login prompt opens above the steps.
            cx.defer_in(window, |this, window, cx| this.load_databases(window, cx));
        }
        this
    }

    /// The login the steps have, when it is not the server's own.
    fn login_as(&self, cx: &App) -> Option<LoginAs> {
        self.another.then(|| {
            let role = picked(&self.role, cx);
            LoginAs {
                login: self.login.read(cx).value().trim().to_owned(),
                password: self.password.read(cx).value().to_string(),
                role: if role == NORMAL { String::new() } else { role },
            }
        })
    }

    fn dialect(&self, cx: &App) -> Option<Dialect> {
        self.services.dialect(&self.server, cx)
    }

    /// The dialect's folders, checked as the settings have them.
    fn dialect_folders(&self, cx: &App) -> Vec<(Folder, bool)> {
        let Some(dialect) = self.dialect(cx) else {
            return Vec::new();
        };
        let wanted = &self.settings.folders;
        let folders = match self.settings.generator {
            Generator::Schema => schema_script::folders(dialect),
            Generator::Server => server_script::kinds(dialect)
                .iter()
                .map(|k| k.folder)
                .collect(),
            Generator::Er | Generator::Data => schema_script::folders(dialect)
                .into_iter()
                .filter(|f| matches!(f, Folder::Tables | Folder::Views))
                .collect(),
        };
        folders
            .into_iter()
            .map(|f| (f, wanted.contains(&f)))
            .collect()
    }

    fn server_objects(&self) -> bool {
        self.settings.generator == Generator::Server
    }

    /// The kind as the steps list it, and one of it.
    fn kind_labels(&self, folder: Folder, cx: &App) -> (&'static str, &'static str) {
        let kind = self
            .dialect(cx)
            .filter(|_| self.server_objects())
            .and_then(|d| server_script::kind(d, folder));
        match kind {
            Some(kind) => (kind.label, kind.singular),
            None => (folder.label(), folder.singular()),
        }
    }

    fn has_schemas(&self, cx: &App) -> bool {
        !self.server_objects()
            && self
                .dialect(cx)
                .is_some_and(|d| d.layout() != Layout::DatabaseIsSchema)
    }

    /// Logs in to the server when needed, then lists its databases.
    fn load_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.another {
            return self.read_databases(window, cx);
        }
        let server = self.server.clone();
        let this = cx.entity().downgrade();
        let _ = self.services.servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.read_databases(window, cx));
            })
        });
    }

    fn read_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (server, login) = (self.server.clone(), self.login_as(cx));
        // The server's own objects are read in its registered database.
        if self.server_objects() {
            self.databases_for = Some((server, login));
            return self.list_objects(window, cx);
        }
        let current = picked(&self.database, cx);
        let default = self
            .services
            .registry
            .read(cx)
            .get(&server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default();
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.databases_as(&server, login.as_ref())
        }) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let databases = match result {
                    Ok(databases) => databases,
                    Err(err) => {
                        // A login of the steps' own is fixed on the first.
                        if login.is_some() {
                            this.step = Step::Server;
                            cx.notify();
                        }
                        return Message::error(this.settings.title(), err).show(window, cx);
                    }
                };
                this.databases_for = Some((server, login));
                let items: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
                let wanted = [current, default]
                    .into_iter()
                    .find(|name| items.iter().any(|item| item.as_ref() == name))
                    .or_else(|| items.first().map(|item| item.to_string()));
                this.database.update(cx, |select, cx| {
                    select.set_items(items, window, cx);
                    if let Some(name) = wanted {
                        select.set_selected_value(&SharedString::from(name), window, cx);
                    }
                });
                this.load_schemas(window, cx);
            });
        })
        .detach();
    }

    fn load_schemas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (server, database) = (self.server.clone(), picked(&self.database, cx));
        let login = self.login_as(cx);
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        if database.is_empty() {
            return cx.notify();
        }
        if dialect.layout() == Layout::DatabaseIsSchema {
            return self.list_objects(window, cx);
        }
        let current = picked(&self.schema, cx);
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_all_as(
                &server,
                &database,
                login.as_ref(),
                vec![(dialect.catalog().schemas(), vec![])],
            )
        }) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let rows = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut items: Vec<SharedString> = vec![ALL_SCHEMAS.into()];
                let system = dialect.catalog().system_schemas();
                if let Ok(rows) = rows {
                    items.extend(
                        rows[0]
                            .iter()
                            .map(|row| row.first().cloned().flatten().unwrap_or_default())
                            .filter(|schema| !system.contains(&schema.as_str()))
                            .map(Into::into),
                    );
                }
                let wanted = if items.iter().any(|item| item.as_ref() == current) {
                    current
                } else {
                    ALL_SCHEMAS.to_owned()
                };
                this.schema.update(cx, |select, cx| {
                    select.set_items(items, window, cx);
                    select.set_selected_value(&SharedString::from(wanted), window, cx);
                });
                this.list_objects(window, cx);
            });
        })
        .detach();
    }

    /// The settings as the steps have them.
    fn read_settings(&self, cx: &App) -> Settings {
        let schema = picked(&self.schema, cx);
        let mut excluded = self.excluded.clone();
        for row in &self.listed {
            let key = key(&row.object);
            if row.checked {
                excluded.remove(&key);
            } else {
                excluded.insert(key);
            }
        }
        let mut export = self.settings.export.clone();
        if let Some(options) = &self.export {
            export = options.read(cx);
            let folder = self.folder.read(cx).value().trim().to_owned();
            export.folder = (!folder.is_empty()).then(|| export_data::expand(&folder));
            if self.settings.to_query {
                export.format = Format::Sql;
            }
        }
        Settings {
            export,
            file_name: self.file_name.read(cx).value().trim().to_owned(),
            server: self.server.clone(),
            database: if self.server_objects() {
                String::new()
            } else {
                picked(&self.database, cx)
            },
            schema: (self.has_schemas(cx) && schema != ALL_SCHEMAS && !schema.is_empty())
                .then_some(schema),
            folders: self
                .folders
                .iter()
                .filter(|(_, on)| *on)
                .map(|(f, _)| *f)
                .collect(),
            excluded,
            login: self.login_as(cx),
            ..self.settings.clone()
        }
    }

    /// Reads every folder's objects when the source changed since.
    fn list_objects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.read_settings(cx);
        let source = (
            settings.server.clone(),
            settings.database.clone(),
            settings.schema.clone(),
            settings.login.clone(),
        );
        if (settings.database.is_empty() && !self.server_objects())
            || self.listed_for.as_ref() == Some(&source)
            || self.listing.is_some()
        {
            return;
        }
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        self.excluded = settings.excluded.clone();
        let all: Vec<Folder> = self.folders.iter().map(|(f, _)| *f).collect();
        let this = cx.entity().downgrade();
        let listing = move |done: usize, total: usize, cx: &mut AsyncApp| {
            let _ = this.update(cx, |this, cx| {
                this.listing = Some(100. * done as f32 / total.max(1) as f32);
                cx.notify();
            });
        };
        let done = list(&self.services, &settings, dialect, all, listing, cx);
        self.listing = Some(0.);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.listing = None;
                match result {
                    Ok(objects) => {
                        let only = this.only.take();
                        this.listed = objects
                            .into_iter()
                            .map(|object| Listed {
                                checked: match &only {
                                    Some((folder, name)) if object.folder == Some(*folder) => {
                                        &object.name == name
                                    }
                                    _ => !this.excluded.contains(&key(&object)),
                                },
                                object,
                            })
                            .collect();
                        this.listed_for = Some(source);
                        // The source may have changed meanwhile.
                        this.list_objects(window, cx);
                    }
                    Err(err) => {
                        // A login of the steps' own is fixed on the first.
                        if this.another && this.settings.generator == Generator::Server {
                            this.step = Step::Server;
                            this.databases_for = None;
                        }
                        Message::error(this.settings.title(), err).show(window, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn go(&mut self, mut step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if step != Step::Server && self.dialect(cx).is_none() {
            return Message::warning(self.settings.title(), "Choose the server first.")
                .show(window, cx);
        }
        let login = self.login_as(cx);
        if step != Step::Server && login.as_ref().is_some_and(|l| l.login.is_empty()) {
            return Message::warning(self.settings.title(), "Enter the login name first.")
                .show(window, cx);
        }
        if step != Step::Server && self.databases_for != Some((self.server.clone(), login)) {
            self.load_databases(window, cx);
            step = Step::Objects;
        }
        if step == Step::Options && !self.server_objects() && picked(&self.database, cx).is_empty()
        {
            return Message::warning(self.settings.title(), "Choose the database first.")
                .show(window, cx);
        }
        if step != Step::Server {
            self.list_objects(window, cx);
        }
        if step != self.step {
            self.moved_from = self.step;
            self.moves += 1;
        }
        self.step = step;
        cx.notify();
    }

    /// The rows the Objects step shows: of the checked folders, matching the
    /// filter.
    fn shown(&self, cx: &App) -> Vec<usize> {
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let on: HashSet<Folder> = self
            .folders
            .iter()
            .filter(|(_, on)| *on)
            .map(|(f, _)| *f)
            .collect();
        self.listed
            .iter()
            .enumerate()
            .filter(|(_, row)| row.object.folder.is_some_and(|f| on.contains(&f)))
            .filter(|(_, row)| {
                filter.is_empty() || row.object.name.to_lowercase().contains(&filter)
            })
            .map(|(ix, _)| ix)
            .collect()
    }

    fn check_shown(&mut self, set: fn(bool) -> bool, cx: &mut Context<Self>) {
        for ix in self.shown(cx) {
            let row = &mut self.listed[ix];
            row.checked = set(row.checked);
        }
        cx.notify();
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.progress.is_some() {
            return;
        }
        let settings = self.read_settings(cx);
        if settings.server.is_empty() || (settings.database.is_empty() && !self.server_objects()) {
            let text = "Choose the server and database first.";
            return Message::warning(self.settings.title(), text).show(window, cx);
        }
        if settings.generator == Generator::Er {
            if settings.folders.is_empty() {
                let text = "Choose what to draw: tables, views or both.";
                return Message::warning(self.settings.title(), text).show(window, cx);
            }
            return self.draw(settings, window, cx);
        }
        if settings.generator == Generator::Data {
            return self.export(settings, window, cx);
        }
        if settings.folders.is_empty() || !(settings.create || settings.drop) {
            let text = "Choose what to script: a kind of object, and CREATE or DROP.";
            return Message::warning(self.settings.title(), text).show(window, cx);
        }
        self.progress = Some(Progress {
            doing: "Starting…".into(),
            percent: 0.,
        });
        cx.notify();
        let this = cx.entity().downgrade();
        let progress = move |progress: Progress, cx: &mut AsyncApp| {
            let _ = this.update(cx, |this, cx| {
                this.progress = Some(progress);
                cx.notify();
            });
        };
        let done = generate(&self.services, settings.clone(), progress, cx);
        let (services, into) = (self.services.clone(), self.into.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.progress = None;
                cx.notify();
                match result {
                    Ok(script) => {
                        window.close_dialog(cx);
                        let last = settings.clone();
                        let _ = services
                            .workspace
                            .update(cx, |workspace, _| workspace.remember_script(last));
                        let into = match into {
                            Some(Tab::Script(view)) => Some(view),
                            _ => None,
                        };
                        show(services, settings, script, into, window, cx);
                    }
                    Err(err) => Message::error(this.settings.title(), err).show(window, cx),
                }
            });
        })
        .detach();
    }

    /// The checked objects of the checked kinds, as listed.
    fn chosen_objects(&self, settings: &Settings) -> Vec<Scripted> {
        self.listed
            .iter()
            .filter(|row| row.checked)
            .filter(|row| {
                row.object
                    .folder
                    .is_some_and(|f| settings.folders.contains(&f))
            })
            .map(|row| row.object.clone())
            .collect()
    }

    /// Starts the export in its tab, once replacing the files there is
    /// agreed to.
    fn export(&mut self, settings: Settings, window: &mut Window, cx: &mut Context<Self>) {
        let title = settings.title();
        let objects = self.chosen_objects(&settings);
        if objects.is_empty() {
            let text = "Check the tables and views to export.";
            return Message::warning(title, text).show(window, cx);
        }
        let folder = settings.export.folder.clone().unwrap_or_default();
        if !settings.to_query {
            if folder.as_os_str().is_empty() {
                let text = "Choose the folder to export to.";
                return Message::warning(title, text).show(window, cx);
            }
            if folder.exists() && !folder.is_dir() {
                let text = format!("{} is not a folder.", folder.display());
                return Message::warning(title, text).show(window, cx);
            }
        }
        let existing: Vec<PathBuf> = export_data::targets(&settings, &objects)
            .into_iter()
            .filter(|path| path.exists())
            .collect();
        let (services, into) = (self.services.clone(), self.into.clone());
        let start = move |window: &mut Window, cx: &mut App| {
            window.close_dialog(cx);
            let into = match into {
                Some(Tab::Export(view)) => Some(view),
                _ => None,
            };
            export_data::start(services, settings, objects, into, window, cx);
        };
        match existing.as_slice() {
            [] => start(window, cx),
            [one] => Message::question(
                title,
                format!("{} already exists. Replace it?", one.display()),
            )
            .buttons(&["Replace", "Cancel"], 1)
            .ask(window, cx, move |answer, window, cx| {
                if answer == Some(0) {
                    start(window, cx);
                }
            }),
            many => Message::question(
                title,
                format!(
                    "{} of the files already exist in {}. Replace them?",
                    many.len(),
                    folder.display()
                ),
            )
            .buttons(&["Replace", "Cancel"], 1)
            .ask(window, cx, move |answer, window, cx| {
                if answer == Some(0) {
                    start(window, cx);
                }
            }),
        }
    }

    /// A file name typed with the format's extension takes the new one's.
    fn format_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(options) = &self.export else {
            return;
        };
        let format = options.format(cx);
        let name = self.file_name.read(cx).value().trim().to_owned();
        let path = PathBuf::from(&name);
        if !name.is_empty() && Format::of_path(&path).is_some() {
            let renamed = path
                .with_extension(format.extension_for(2))
                .display()
                .to_string();
            self.file_name
                .update(cx, |input, cx| input.set_value(renamed, window, cx));
        }
        cx.notify();
    }

    fn browse_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    let text = path.display().to_string();
                    this.folder
                        .update(cx, |input, cx| input.set_value(text, window, cx));
                });
            }
        })
        .detach();
    }

    /// A Query Analyzer takes INSERT statements only.
    fn set_destination(&mut self, to_query: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.to_query = to_query;
        if let Some(options) = &mut self.export {
            options.query = to_query;
            if to_query {
                let ix = Format::ALL.iter().position(|f| *f == Format::Sql);
                options.format.update(cx, |select, cx| {
                    select.set_selected_index(ix.map(IndexPath::new), window, cx)
                });
            }
        }
        cx.notify();
    }

    fn render_export(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(options) = &self.export else {
            return div().into_any_element();
        };
        let format = options.format(cx);
        let (one_file, to_query) = (self.settings.one_file, self.settings.to_query);
        let note = match (format, one_file) {
            (Format::Csv, true) => Some("All in one file is a zip of a CSV file each table."),
            (Format::Excel, true) => Some("A sheet each table."),
            (Format::Sql, true) => {
                Some("The tables in an order that runs: CREATE first, rows next, keys last.")
            }
            (_, false) => Some("Each file is named after its table."),
            _ => None,
        };
        let muted = cx.theme().muted_foreground;
        let files = v_flex()
            .gap_2()
            .child(field(
                "Files:",
                RadioGroup::horizontal("export-files")
                    .child(Radio::new("each").label("A file each table"))
                    .child(Radio::new("one").label("All in one file"))
                    .selected_index(Some(one_file as usize))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.settings.one_file = *ix == 1;
                        cx.notify();
                    })),
            ))
            .child(field(
                "Folder:",
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.folder)))
                    .child(
                        Button::new("browse-folder")
                            .outline()
                            .label("Browse…")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.browse_folder(window, cx)),
                            ),
                    ),
            ))
            .when(one_file, |options| {
                options.child(field("File name:", Input::new(&self.file_name)))
            })
            .when_some(note, |options, note| {
                options.child(field("", div().text_sm().text_color(muted).child(note)))
            })
            .child(options.render_encoding(format));
        let query = format!(
            "The INSERT statements open in a new Query Analyzer on {} › {}.",
            self.services.name(&self.server, cx),
            picked(&self.database, cx)
        );
        v_flex()
            .id("export-options")
            .size_full()
            // Clear of the scrollbar.
            .pr_4()
            .gap_2()
            .overflow_y_scrollbar()
            .child(section("Save To", cx))
            .child(field(
                "Destination:",
                RadioGroup::horizontal("export-destination")
                    .child(Radio::new("files").label("Files"))
                    .child(Radio::new("query").label("A new Query Analyzer"))
                    .selected_index(Some(to_query as usize))
                    .on_click(cx.listener(|this, ix: &usize, window, cx| {
                        this.set_destination(*ix == 1, window, cx)
                    })),
            ))
            .child(field(
                "Format:",
                Select::new(&options.format).disabled(to_query),
            ))
            .map(|page| match to_query {
                true => page.child(field("", div().text_sm().text_color(muted).child(query))),
                false => page.child(files),
            })
            .child(section(format_options::title(format), cx))
            .child(options.render(format, true, cx, |this: &mut Self| {
                this.export.as_mut().expect("Export Data's options")
            }))
            .into_any_element()
    }

    /// Reads the diagram of `settings` and shows it.
    fn draw(&mut self, settings: Settings, window: &mut Window, cx: &mut Context<Self>) {
        self.progress = Some(Progress {
            doing: "Starting…".into(),
            percent: 0.,
        });
        cx.notify();
        let this = cx.entity().downgrade();
        let progress = move |progress: Progress, cx: &mut AsyncApp| {
            let _ = this.update(cx, |this, cx| {
                this.progress = Some(progress);
                cx.notify();
            });
        };
        let done = er_view::read(&self.services, settings.clone(), progress, cx);
        let (services, into) = (self.services.clone(), self.into.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.progress = None;
                cx.notify();
                match result {
                    Ok(diagram) => {
                        window.close_dialog(cx);
                        let last = settings.clone();
                        let _ = services
                            .workspace
                            .update(cx, |workspace, _| workspace.remember_script(last));
                        let into = match into {
                            Some(Tab::Diagram(view)) => Some(view),
                            _ => None,
                        };
                        er_view::show(services, settings, diagram, into, window, cx);
                    }
                    Err(err) => Message::error(this.settings.title(), err).show(window, cx),
                }
            });
        })
        .detach();
    }

    /// The steps across the top: a mark on a line, then a card with the
    /// step's picture, title, purpose and state; the cards of the steps done
    /// and the current one point onwards.
    fn render_steps(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = STEPS.iter().position(|(s, _)| *s == self.step).unwrap_or(0);
        let busy = self.progress.is_some();
        let theme = cx.theme();
        let (primary, on_primary) = (theme.primary, theme.primary_foreground);
        let (secondary, border) = (theme.secondary, theme.border);
        let (muted, radius) = (theme.muted_foreground, theme.radius_lg);
        let bar = |color: Hsla| div().flex_1().h(px(3.)).bg(color);
        // The current card's highlight, sliding from the step left.
        let (from, to) = (step_index(self.moved_from) as f32, current as f32);
        let share = 1. / STEPS.len() as f32;
        let highlight = div()
            .absolute()
            .top(px(20.))
            .h(px(100.))
            .w(relative(share))
            .left(relative(to * share))
            .child(arrow_panel(
                current > 0,
                Some(primary.opacity(0.12)),
                Some(primary.opacity(0.7)),
            ))
            .with_animation(
                ("step-highlight", self.moves),
                Animation::new(Duration::from_millis(250)).with_easing(ease_in_out_cubic),
                move |highlight, delta| {
                    highlight.left(relative((from + (to - from) * delta) * share))
                },
            );
        let steps = h_flex()
            .w_full()
            .items_start()
            .children(STEPS.iter().enumerate().map(|(ix, (step, title))| {
                let state = ix.cmp(&current);
                let (purpose, picture) = about(*step, self.settings.generator);
                let step = *step;
                let dot = div()
                    .size_full()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .font_semibold()
                    .map(|dot| match state {
                        Ordering::Less => dot
                            .bg(primary)
                            .text_color(on_primary)
                            .child(Icon::new(AppIcon::Check).small()),
                        Ordering::Equal => dot
                            .bg(primary)
                            .text_color(on_primary)
                            .child((ix + 1).to_string()),
                        Ordering::Greater => dot
                            .bg(secondary)
                            .border_1()
                            .border_color(border)
                            .text_color(muted)
                            .child((ix + 1).to_string()),
                    });
                let mark = div()
                    .size(px(40.))
                    .flex_none()
                    .p(px(4.))
                    .rounded_full()
                    .when(state == Ordering::Equal, |ring| {
                        ring.bg(primary.opacity(0.25))
                    })
                    .child(dot);
                // Lit as far as the card's top edge goes, over the steps done
                // and the current one; the arrow's part leads on to the next.
                let lit = state != Ordering::Greater;
                let line = h_flex()
                    .flex_1()
                    .ml_2()
                    .child(bar(if lit { primary } else { border }))
                    .child(bar(border).flex_none().w(px(ARROW)));
                let tag = match state {
                    Ordering::Less => Tag::success().child("Done"),
                    Ordering::Equal => Tag::primary().child("Current"),
                    Ordering::Greater => Tag::secondary().child("Pending"),
                };
                let tile = div()
                    .size(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(match state {
                        Ordering::Equal => primary.opacity(0.15),
                        _ => secondary,
                    })
                    .child(Icon::new(picture).size(px(24.)).text_color(match state {
                        Ordering::Greater => muted,
                        _ => primary,
                    }));
                let (fill, edge) = match state {
                    Ordering::Less => (Some(secondary.opacity(0.7)), None),
                    // Drawn by the highlight.
                    Ordering::Equal | Ordering::Greater => (None, None),
                };
                let card = div()
                    .relative()
                    .h(px(100.))
                    .child(arrow_panel(ix > 0, fill, edge))
                    .child(
                        h_flex()
                            .size_full()
                            .items_start()
                            .pt(px(18.))
                            .gap_4()
                            .pl(px(if ix == 0 { 16. } else { 16. + ARROW }))
                            .pr(px(ARROW + 8.))
                            .child(tile)
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .items_start()
                                    .child(
                                        div().font_semibold().child(format!("{}. {title}", ix + 1)),
                                    )
                                    .child(div().text_sm().text_color(muted).child(purpose))
                                    .child(div().pt_1p5().child(tag)),
                            ),
                    );
                // The card starts at the line, so the marks sit on its edge.
                div()
                    .id(("step", ix))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .pt(px(20.))
                    .child(card)
                    .child(
                        h_flex()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .items_center()
                            .child(mark)
                            .child(line),
                    )
                    .when(!busy && state != Ordering::Equal, |column| {
                        column.cursor_pointer().on_click(
                            cx.listener(move |this, _, window, cx| this.go(step, window, cx)),
                        )
                    })
            }));
        div().relative().w_full().child(highlight).child(steps)
    }

    /// The step's page, coming in from the side it was moved to.
    fn sliding(&self, page: AnyElement) -> impl IntoElement {
        let forward = step_index(self.step) >= step_index(self.moved_from);
        let side = if forward { 1. } else { -1. };
        let moved = self.moves > 0;
        div().relative().size_full().child(page).with_animation(
            ("step-page", self.moves),
            Animation::new(Duration::from_millis(220)).with_easing(ease_in_out_cubic),
            move |page, delta| match moved {
                true => page.opacity(delta).left(px(side * 32. * (1. - delta))),
                false => page,
            },
        )
    }

    fn render_server(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let another = self.another;
        let roles = roles(&self.services, &self.server, cx).len() > 1;
        let labelled = |label: &'static str, control: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(control)
        };
        h_flex()
            .size_full()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_2()
                    .child(section("Server", cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .border_1()
                            .border_color(theme.border)
                            .rounded(theme.radius)
                            .overflow_hidden()
                            .child(self.servers.clone()),
                    ),
            )
            .child(
                v_flex()
                    .w(px(280.))
                    .flex_none()
                    .gap_3()
                    .child(section("Login", cx))
                    .child(
                        RadioGroup::vertical("login")
                            .child(Radio::new("own").label("Registered login"))
                            .child(Radio::new("another").label("Another login"))
                            .selected_index(Some(another as usize))
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.another = *ix == 1;
                                cx.notify();
                            })),
                    )
                    .child(
                        v_flex()
                            .pl_6()
                            .gap_3()
                            .child(labelled(
                                "Login Name:",
                                Input::new(&self.login)
                                    .disabled(!another)
                                    .into_any_element(),
                            ))
                            .child(labelled(
                                "Password:",
                                Input::new(&self.password)
                                    .mask_toggle()
                                    .disabled(!another)
                                    .into_any_element(),
                            ))
                            .when(roles, |fields| {
                                fields.child(labelled(
                                    "Role:",
                                    Select::new(&self.role)
                                        .disabled(!another)
                                        .into_any_element(),
                                ))
                            }),
                    ),
            )
    }

    fn check_kinds(&mut self, on: bool, cx: &mut Context<Self>) {
        for (_, checked) in &mut self.folders {
            *checked = on;
        }
        cx.notify();
    }

    fn render_objects(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let labels: Vec<(&str, &str)> = self
            .folders
            .iter()
            .map(|(folder, _)| self.kind_labels(*folder, cx))
            .collect();
        let singular = |folder: Option<Folder>| {
            folder
                .and_then(|f| self.folders.iter().position(|(k, _)| *k == f))
                .map_or("", |ix| labels[ix].1)
        };
        let types = self.folders.iter().enumerate().map(|(ix, (_, on))| {
            Checkbox::new(("type", ix))
                .label(labels[ix].0)
                .checked(*on)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    this.folders[ix].1 = *checked;
                    cx.notify();
                }))
        });
        let schemas = self.has_schemas(cx);
        let rows: Vec<Vec<Cell>> = self
            .shown(cx)
            .into_iter()
            .map(|ix| {
                let row = &self.listed[ix];
                let this = this.clone();
                let mut cells = vec![
                    Cell::check(
                        ("object", ix),
                        row.checked,
                        false,
                        move |checked: &bool, _: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                this.listed[ix].checked = *checked;
                                cx.notify();
                            });
                        },
                    ),
                    Cell::text(singular(row.object.folder)),
                ];
                if schemas {
                    cells.push(Cell::text(row.object.schema.clone()));
                }
                cells.push(Cell::text(if row.object.table.is_empty() {
                    row.object.name.clone()
                } else {
                    format!("{} [{}]", row.object.name, row.object.table)
                }));
                cells
            })
            .collect();
        let mut grid = EditGrid::new("generator-objects", &self.grid)
            .column("", 40.)
            .column("Type", 140.);
        if schemas {
            grid = grid.column("Schema", 140.);
        }
        let grid = grid
            .column("Name", 360.)
            .rows(rows)
            .editable(false)
            .tool(
                tool_button("all", AppIcon::SelectAll, "All")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.check_shown(|_| true, cx))),
            )
            .tool(
                tool_button("none", AppIcon::X, "None")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.check_shown(|_| false, cx))),
            )
            .tool(
                tool_button("invert", AppIcon::ArrowRightLeft, "Invert")
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.check_shown(|on| !on, cx))),
            );
        let pick = |label: &'static str, select: &Choice| {
            h_flex()
                .w(px(440.))
                .gap_2()
                .child(div().text_sm().flex_none().child(label))
                .child(div().flex_1().min_w_0().child(Select::new(select)))
        };
        let columns = h_flex()
            .flex_1()
            .min_h_0()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .w(px(220.))
                    .h_full()
                    .flex_none()
                    .gap_2()
                    .child(section("Object Types", cx))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                tool_button("kinds-all", AppIcon::SelectAll, "All")
                                    .ghost()
                                    .small()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.check_kinds(true, cx)),
                                    ),
                            )
                            .child(
                                tool_button("kinds-none", AppIcon::X, "None")
                                    .ghost()
                                    .small()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.check_kinds(false, cx)),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("types")
                            .flex_1()
                            .min_h_0()
                            .gap_2()
                            .overflow_y_scrollbar()
                            .children(types),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_2()
                    .child(section("Objects", cx))
                    .child(Input::new(&self.filter).small())
                    .when_some(self.listing, |step, percent| {
                        step.child(
                            v_flex()
                                .gap_1()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Reading the objects…")
                                .child(Bar::new("listing").small().value(percent)),
                        )
                    })
                    .child(grid.flex_1()),
            );
        let source = !self.server_objects();
        v_flex()
            .size_full()
            .gap_2()
            .when(source, |step| {
                step.child(section("Source", cx)).child(
                    h_flex()
                        .gap_4()
                        .child(pick("Database:", &self.database))
                        .when(schemas, |row| row.child(pick("Schema:", &self.schema))),
                )
            })
            .child(columns)
    }

    fn render_options(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let option =
            |id: &'static str, label: &'static str, on: bool, set: fn(&mut Settings, bool)| {
                Checkbox::new(id)
                    .label(label)
                    .checked(on)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        set(&mut this.settings, *checked);
                        cx.notify();
                    }))
            };
        let s = &self.settings;
        if s.generator == Generator::Data {
            return self.render_export(cx);
        }
        if s.generator == Generator::Er {
            let schemas = self.has_schemas(cx);
            return v_flex()
                .gap_2()
                .child(section("Columns", cx))
                .child(option("types", "Their data types", s.types, |s, on| {
                    s.types = on
                }))
                .child(option(
                    "keys-only",
                    "Only the key columns: primary and foreign",
                    s.keys_only,
                    |s, on| s.keys_only = on,
                ))
                .when(schemas, |options| {
                    options.child(section("Tables", cx)).child(option(
                        "qualify",
                        "Names with their schema",
                        s.qualify,
                        |s, on| s.qualify = on,
                    ))
                })
                .into_any_element();
        }
        if self.server_objects() {
            return v_flex()
                .gap_2()
                .child(section("Statements", cx))
                .child(option("create", "CREATE the objects", s.create, |s, on| {
                    s.create = on
                }))
                .child(option(
                    "drop",
                    "DROP them first, in the reverse order",
                    s.drop,
                    |s, on| s.drop = on,
                ))
                .child(section("Contents", cx))
                .child(option(
                    "grants",
                    "The grants and role memberships of users and roles",
                    s.grants,
                    |s, on| s.grants = on,
                ))
                .child(option(
                    "header",
                    "A comment at the top saying what it is",
                    s.header,
                    |s, on| s.header = on,
                ))
                .into_any_element();
        }
        v_flex()
            .gap_2()
            .child(section("Statements", cx))
            .child(option("create", "CREATE the objects", s.create, |s, on| {
                s.create = on
            }))
            .child(option(
                "drop",
                "DROP them first, in the reverse order",
                s.drop,
                |s, on| s.drop = on,
            ))
            .child(
                div().pl_6().child(
                    option(
                        "conditional-drop",
                        "Only those that exist (IF EXISTS)",
                        s.conditional_drop,
                        |s, on| s.conditional_drop = on,
                    )
                    .disabled(!s.drop),
                ),
            )
            .child(section("Contents", cx))
            .child(option(
                "full-tables",
                "Tables with their indexes and triggers",
                s.full_tables,
                |s, on| s.full_tables = on,
            ))
            .child(option(
                "grants",
                "Permissions (GRANT)",
                s.grants,
                |s, on| s.grants = on,
            ))
            .child(option(
                "qualify",
                "Names with their schema",
                s.qualify,
                |s, on| s.qualify = on,
            ))
            .child(option(
                "header",
                "A comment at the top saying what it is",
                s.header,
                |s, on| s.header = on,
            ))
            .into_any_element()
    }
}

/// Shows `script` in `into`, or in a new tab.
pub fn show(
    services: Services,
    settings: Settings,
    script: String,
    into: Option<WeakEntity<ScriptView>>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(view) = into.and_then(|view| view.upgrade()) {
        return view.update(cx, |view, cx| view.set_script(settings, script, window, cx));
    }
    let view = cx.new(|cx| ScriptView::new(services.clone(), settings, &script, window, cx));
    let _ = services.workspace.update(cx, |workspace, cx| {
        workspace.open_document(view, window, cx)
    });
}

impl Render for GeneratorDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let ix = STEPS.iter().position(|(s, _)| *s == self.step).unwrap_or(0);
        let body = match self.step {
            Step::Server => self.render_server(cx).into_any_element(),
            Step::Objects => self.render_objects(cx).into_any_element(),
            Step::Options => self.render_options(cx).into_any_element(),
        };
        let busy = self.progress.is_some();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_4()
            .child(self.render_steps(cx))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.sliding(body))
                    // Nothing changes while the script is made.
                    .when(busy, |body| {
                        body.child(div().id("busy").absolute().inset_0().occlude())
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(v_flex().flex_1().min_w_0().gap_1().pr_4().when_some(
                        self.progress.clone(),
                        |status, progress| {
                            status
                                .child(div().text_sm().text_color(muted).child(progress.doing))
                                .child(Bar::new("generating").small().value(progress.percent))
                        },
                    ))
                    .child(
                        Button::new("back")
                            .outline()
                            .label("Back")
                            .min_w(px(80.))
                            .disabled(busy || ix == 0)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.go(STEPS[ix.saturating_sub(1)].0, window, cx)
                            })),
                    )
                    .child(
                        Button::new("next")
                            .outline()
                            .label("Next")
                            .min_w(px(80.))
                            .disabled(busy || ix + 1 == STEPS.len())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.go(STEPS[(ix + 1).min(STEPS.len() - 1)].0, window, cx)
                            })),
                    )
                    .child(
                        Button::new("generate")
                            .primary()
                            .label(match self.settings.generator {
                                Generator::Data => "Export",
                                _ => "Generate",
                            })
                            .min_w(px(80.))
                            .loading(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.generate(window, cx))),
                    )
                    .child(
                        Button::new("cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .disabled(busy)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
