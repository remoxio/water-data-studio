//! Tools › Schema Script Generator: steps that choose a database's objects
//! and how they are scripted. The script opens in a tab of its own, which
//! opens the steps again to change them and script anew.

use std::collections::HashSet;
use std::future::Future;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{
    ActiveTheme, Disableable, Selectable, Sizable, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::schema_script;
use wds_catalog::scripts::Scripted;
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Expand, Folder, Node};

use crate::data_compare::Services;
use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::script_generator_view::ScriptView;
use crate::table_form::{Choice, choice, picked};

const TITLE: &str = "Schema Script Generator";
const WIDTH: f32 = 960.;
const BODY_HEIGHT: f32 = 560.;
const ALL_SCHEMAS: &str = "All schemas";

/// An object as the generator keeps it out: its folder, schema and name.
pub type Key = (Folder, String, String);

/// What a script is of and holds.
#[derive(Clone)]
pub struct Settings {
    pub server: String,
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
}

impl Settings {
    /// For `server`, with the Scripting Options as they are.
    pub fn new(
        server: String,
        database: String,
        schema: Option<String>,
        dialect: Option<Dialect>,
        cx: &App,
    ) -> Self {
        let defaults = dialect.map(|d| crate::workspace::script_options(cx.global::<Options>(), d));
        Self {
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
        }
    }

    /// `server › database › schema` for titles.
    pub fn label(&self) -> String {
        match &self.schema {
            Some(schema) if schema != &self.database => {
                format!("{} › {} › {schema}", self.server, self.database)
            }
            _ => format!("{} › {}", self.server, self.database),
        }
    }
}

/// The objects of `folders`, as the tree lists them.
fn list(
    services: &Services,
    settings: &Settings,
    dialect: Dialect,
    folders: Vec<Folder>,
    cx: &mut App,
) -> impl Future<Output = Result<Vec<Scripted>, String>> + use<> {
    let servers = services.servers.clone();
    let (server, database) = (settings.server.clone(), settings.database.clone());
    let chosen = settings.schema.clone();
    let mut cx = cx.to_async();
    async move {
        let run = |db: String, sql: &'static str, params: Vec<String>, cx: &mut AsyncApp| {
            servers
                .update(cx, |servers, _| {
                    servers.query_all(&server, &db, vec![(sql, params)])
                })
                .map_err(|_| "The window was closed.".to_owned())
        };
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
        for schema in &schemas {
            for &folder in &folders {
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
        }
        Ok(objects)
    }
}

/// The script of `settings`: their objects read, ordered and scripted.
pub fn generate(
    services: &Services,
    settings: Settings,
    cx: &mut App,
) -> impl Future<Output = Result<String, String>> + use<> {
    let dialect = services.dialect(&settings.server, cx);
    let options = cx.global::<Options>().clone();
    let servers = services.servers.clone();
    let listed =
        dialect.map(|dialect| list(services, &settings, dialect, settings.folders.clone(), cx));
    let mut cx = cx.to_async();
    async move {
        let (Some(dialect), Some(listed)) = (dialect, listed) else {
            return Err(format!("{} cannot be scripted yet.", settings.server));
        };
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
        let generate = schema_script::Settings {
            create: settings.create,
            drop: settings.drop,
            full_tables: settings.full_tables,
        };
        let schema = match dialect.layout() {
            Layout::DatabaseIsSchema => Some(settings.database.as_str()),
            _ => settings.schema.as_deref(),
        };
        let plan =
            schema_script::plan(dialect, &objects, &generate, &o, &settings.database, schema);
        let rows = servers
            .update(&mut cx, |servers, _| {
                servers.query_all(&settings.server, &settings.database, plan.reads.clone())
            })
            .map_err(|_| "The window was closed.".to_owned())?
            .await?;
        let statements = plan.statements(dialect, &o, &rows);
        let mut text = String::new();
        if settings.header {
            text.push_str(&format!("-- Schema script of {}\n", settings.label()));
            let kinds: Vec<&str> = settings.folders.iter().map(|f| f.label()).collect();
            text.push_str(&format!("-- {}\n", kinds.join(", ")));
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

fn key(object: &Scripted) -> Key {
    (
        object.folder.unwrap_or(Folder::Tables),
        object.schema.clone(),
        object.name.clone(),
    )
}

/// Opens the steps with `settings`; Generate shows the script in `into`, or
/// in a new tab.
pub fn open(
    services: Services,
    settings: Settings,
    into: Option<WeakEntity<ScriptView>>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| GeneratorDialog::new(services, settings, into, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title(TITLE)
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Source,
    Objects,
    Options,
}

const STEPS: [(Step, &str); 3] = [
    (Step::Source, "Source"),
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
    server: Choice,
    database: Choice,
    schema: Choice,
    /// The dialect's folders, and whether each is scripted.
    folders: Vec<(Folder, bool)>,
    /// The objects of every folder, once read for the source they are of.
    listed: Vec<Listed>,
    listed_for: Option<(String, String, Option<String>)>,
    excluded: HashSet<Key>,
    listing: bool,
    filter: Entity<InputState>,
    grid: Entity<GridState>,
    settings: Settings,
    generating: bool,
    into: Option<WeakEntity<ScriptView>>,
    _subscriptions: Vec<Subscription>,
}

impl GeneratorDialog {
    fn new(
        services: Services,
        settings: Settings,
        into: Option<WeakEntity<ScriptView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let servers: Vec<SharedString> = services
            .registry
            .read(cx)
            .servers()
            .iter()
            .filter(|reg| crate::servers::dialect(&reg.server_type).is_some())
            .map(|reg| reg.name.clone().into())
            .collect();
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
        let server = choice(&servers, &settings.server, window, cx);
        let database = choice(&one(&settings.database), &settings.database, window, cx);
        let schemas = choice(&one(&schema), &schema, window, cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let subscriptions = vec![
            cx.subscribe_in(
                &server,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.folders = this.dialect_folders(cx);
                    this.load_databases(window, cx);
                },
            ),
            cx.subscribe_in(
                &database,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.load_schemas(window, cx);
                },
            ),
            cx.subscribe(&filter, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        let mut this = Self {
            services,
            step: Step::Source,
            server,
            database,
            schema: schemas,
            folders: Vec::new(),
            listed: Vec::new(),
            listed_for: None,
            excluded: settings.excluded.clone(),
            listing: false,
            filter,
            grid: cx.new(GridState::new),
            settings,
            generating: false,
            into,
            _subscriptions: subscriptions,
        };
        this.folders = this.dialect_folders(cx);
        if !picked(&this.server, cx).is_empty() {
            this.load_databases(window, cx);
        }
        this
    }

    fn dialect(&self, cx: &App) -> Option<Dialect> {
        self.services.dialect(&picked(&self.server, cx), cx)
    }

    /// The dialect's folders, checked as the settings have them, all when
    /// they name none.
    fn dialect_folders(&self, cx: &App) -> Vec<(Folder, bool)> {
        let Some(dialect) = self.dialect(cx) else {
            return Vec::new();
        };
        let wanted = &self.settings.folders;
        schema_script::folders(dialect)
            .into_iter()
            .map(|f| (f, wanted.is_empty() || wanted.contains(&f)))
            .collect()
    }

    fn has_schemas(&self, cx: &App) -> bool {
        self.dialect(cx)
            .is_some_and(|d| d.layout() != Layout::DatabaseIsSchema)
    }

    fn load_databases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = picked(&self.server, cx);
        let current = picked(&self.database, cx);
        let default = self
            .services
            .registry
            .read(cx)
            .find(&server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default();
        let Ok(done) = self
            .services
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
                    Err(_) => {
                        let text =
                            format!("Log in to {server} first: expand it in the Servers panel.");
                        return Message::warning(TITLE, text).show(window, cx);
                    }
                };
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
        let (server, database) = (picked(&self.server, cx), picked(&self.database, cx));
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        if dialect.layout() == Layout::DatabaseIsSchema || database.is_empty() {
            return cx.notify();
        }
        let current = picked(&self.schema, cx);
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_all(
                &server,
                &database,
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
                cx.notify();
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
        Settings {
            server: picked(&self.server, cx),
            database: picked(&self.database, cx),
            schema: (self.has_schemas(cx) && schema != ALL_SCHEMAS && !schema.is_empty())
                .then_some(schema),
            folders: self
                .folders
                .iter()
                .filter(|(_, on)| *on)
                .map(|(f, _)| *f)
                .collect(),
            excluded,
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
        );
        if self.listed_for.as_ref() == Some(&source) || self.listing {
            return;
        }
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        self.excluded = settings.excluded.clone();
        let all: Vec<Folder> = self.folders.iter().map(|(f, _)| *f).collect();
        let done = list(&self.services, &settings, dialect, all, cx);
        self.listing = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.listing = false;
                match result {
                    Ok(objects) => {
                        this.listed = objects
                            .into_iter()
                            .map(|object| Listed {
                                checked: !this.excluded.contains(&key(&object)),
                                object,
                            })
                            .collect();
                        this.listed_for = Some(source);
                    }
                    Err(err) => Message::error(TITLE, err).show(window, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if step != Step::Source {
            let settings = self.read_settings(cx);
            if settings.server.is_empty() || settings.database.is_empty() {
                let text = "Choose the server and database first.";
                return Message::warning(TITLE, text).show(window, cx);
            }
            self.list_objects(window, cx);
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
        if self.generating {
            return;
        }
        let settings = self.read_settings(cx);
        if settings.server.is_empty() || settings.database.is_empty() {
            let text = "Choose the server and database first.";
            return Message::warning(TITLE, text).show(window, cx);
        }
        if settings.folders.is_empty() || !(settings.create || settings.drop) {
            let text = "Choose what to script: a kind of object, and CREATE or DROP.";
            return Message::warning(TITLE, text).show(window, cx);
        }
        self.generating = true;
        cx.notify();
        let done = generate(&self.services, settings.clone(), cx);
        let (services, into) = (self.services.clone(), self.into.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.generating = false;
                cx.notify();
                match result {
                    Ok(script) => {
                        window.close_dialog(cx);
                        let last = settings.clone();
                        let _ = services
                            .workspace
                            .update(cx, |workspace, _| workspace.remember_script(last));
                        show(services, settings, script, into, window, cx);
                    }
                    Err(err) => Message::error(TITLE, err).show(window, cx),
                }
            });
        })
        .detach();
    }

    fn render_steps(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_1()
            .children(STEPS.iter().enumerate().map(|(ix, (step, title))| {
                let current = *step == self.step;
                let step = *step;
                h_flex()
                    .gap_1()
                    .when(ix > 0, |row| {
                        row.child(div().text_color(theme.muted_foreground).child("›"))
                    })
                    .child(
                        Button::new(("step", ix))
                            .ghost()
                            .small()
                            .label(format!("{}. {title}", ix + 1))
                            .selected(current)
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.go(step, window, cx)),
                            ),
                    )
            }))
    }

    fn render_source(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let schemas = self.has_schemas(cx);
        v_flex()
            .gap_2()
            .child(section("Source", cx))
            .child(field("Server:", Select::new(&self.server)))
            .child(field("Database:", Select::new(&self.database)))
            .when(schemas, |step| {
                step.child(field("Schema:", Select::new(&self.schema)))
            })
    }

    fn render_objects(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let types = self.folders.iter().enumerate().map(|(ix, (folder, on))| {
            Checkbox::new(("type", ix))
                .label(folder.label())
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
                    Cell::text(row.object.folder.map_or("", |f| f.singular())),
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
        h_flex()
            .flex_1()
            .min_h_0()
            .items_start()
            .gap_4()
            .child(
                v_flex()
                    .w(px(220.))
                    .flex_none()
                    .gap_2()
                    .child(section("Kinds", cx))
                    .children(types),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_2()
                    .child(section("Objects", cx))
                    .child(Input::new(&self.filter).small())
                    .when(self.listing, |step| {
                        step.child(div().text_sm().child("Reading the objects…"))
                    })
                    .child(grid.flex_1()),
            )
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
            Step::Source => self.render_source(cx).into_any_element(),
            Step::Objects => self.render_objects(cx).into_any_element(),
            Step::Options => self.render_options(cx).into_any_element(),
        };
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(self.render_steps(cx))
            .child(v_flex().flex_1().min_h_0().child(body))
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(div().flex_1())
                    .child(
                        Button::new("back")
                            .outline()
                            .label("Back")
                            .min_w(px(80.))
                            .disabled(ix == 0)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.go(STEPS[ix.saturating_sub(1)].0, window, cx)
                            })),
                    )
                    .child(
                        Button::new("next")
                            .outline()
                            .label("Next")
                            .min_w(px(80.))
                            .disabled(ix + 1 == STEPS.len())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.go(STEPS[(ix + 1).min(STEPS.len() - 1)].0, window, cx)
                            })),
                    )
                    .child(
                        Button::new("generate")
                            .primary()
                            .label("Generate")
                            .min_w(px(80.))
                            .loading(self.generating)
                            .on_click(cx.listener(|this, _, window, cx| this.generate(window, cx))),
                    )
                    .child(
                        Button::new("cancel")
                            .outline()
                            .label("Cancel")
                            .min_w(px(80.))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
