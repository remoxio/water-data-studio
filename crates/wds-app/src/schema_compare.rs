//! Tools › Compare Tools › Schema Compare and Database Synchronization: the
//! schemas of a source and a target database, several at once, read and
//! compared in a tab of their own, which also writes the script that makes
//! the target like the source.

use std::collections::HashSet;
use std::future::Future;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::schema_script;
use wds_catalog::schema_sync::{self, Defined};
use wds_catalog::scripts::{Reads, ScriptOptions, Scripted, Verb};
use wds_catalog::table::ConstraintKind;
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Folder, Row};

use crate::data_compare::Services;
use crate::grid::tool_button;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::schema_compare_view::{self, CompareView};
use crate::script_generator::{self, READS_AT_ONCE};
use crate::servers::{ServerId, id_of, name_of};
use crate::table_form::{Choice, choice, picked};

const WIDTH: f32 = 1000.;
const BODY_HEIGHT: f32 = 640.;

/// Which of the two tools: they compare alike; Synchronization starts with
/// every difference chosen for the script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Compare,
    Synchronize,
}

impl Tool {
    pub fn title(self) -> &'static str {
        match self {
            Tool::Compare => "Schema Compare",
            Tool::Synchronize => "Database Synchronization",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Side {
    pub server: ServerId,
    pub database: String,
    /// The schemas compared; for the target, the one a single source
    /// schema is compared with, else none: the source's names.
    pub schemas: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub tool: Tool,
    pub source: Side,
    pub target: Side,
    pub folders: Vec<Folder>,
    pub options: schema_sync::Options,
}

impl Settings {
    pub fn new(tool: Tool) -> Self {
        Self {
            tool,
            source: Side::default(),
            target: Side::default(),
            folders: Vec::new(),
            options: schema_sync::Options::default(),
        }
    }

    /// Each source schema with the target schema it is compared with.
    pub fn schema_map(&self) -> Vec<(String, String)> {
        match (
            self.source.schemas.as_slice(),
            self.target.schemas.as_slice(),
        ) {
            ([one], [other]) => vec![(one.clone(), other.clone())],
            (all, _) => all.iter().map(|s| (s.clone(), s.clone())).collect(),
        }
    }

    pub fn label(&self, services: &Services, cx: &App) -> String {
        let side = |side: &Side| side.label(services, cx);
        format!("{} → {}", side(&self.source), side(&self.target))
    }
}

impl Side {
    /// `server › database`, as headings show it.
    pub fn label(&self, services: &Services, cx: &App) -> String {
        format!("{} › {}", services.name(&self.server, cx), self.database)
    }
}

/// The kinds compared: the generator's, but constraints, which come with
/// their tables.
pub fn folders(dialect: Dialect) -> Vec<Folder> {
    schema_script::folders(dialect)
        .into_iter()
        .filter(|f| *f != Folder::Constraints)
        .collect()
}

/// One database's objects as read, what they need of each other, and its
/// schemas.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub defined: Vec<Defined>,
    pub edges: Vec<(usize, usize)>,
    pub schemas: Vec<String>,
}

/// How far a read is, 0 to 100.
pub type Progress = Rc<dyn Fn(f32, &mut AsyncApp)>;

/// The objects of `folders` in the side's schemas, with their
/// definitions.
pub fn read(
    services: &Services,
    side: Side,
    dialect: Dialect,
    folders: Vec<Folder>,
    compared: &schema_sync::Options,
    progress: Progress,
    cx: &mut App,
) -> impl Future<Output = Result<Snapshot, String>> + use<> {
    let Side {
        server,
        database,
        schemas,
    } = side;
    let o = ScriptOptions {
        qualify: true,
        grants: compared.grants,
        drop_first: false,
        conditional_drop: false,
        ..crate::workspace::script_options(cx.global::<Options>(), dialect)
    };
    let single = match schemas.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    };
    let generator = script_generator::Settings::new(
        server.clone(),
        database.clone(),
        single.clone(),
        Some(dialect),
        cx,
    );
    let listing = {
        let progress = progress.clone();
        move |done: usize, total: usize, cx: &mut AsyncApp| {
            progress(10. * done as f32 / total.max(1) as f32, cx)
        }
    };
    let listed = script_generator::list(services, &generator, dialect, folders, listing, cx);
    let servers = services.servers.clone();
    let mut cx = cx.to_async();
    async move {
        let run = |reads: Reads, cx: &mut AsyncApp| {
            servers
                .update(cx, |servers, _| {
                    servers.query_all(&server, &database, reads)
                })
                .map_err(|_| "The window was closed.".to_owned())
        };
        let layout = dialect.layout();
        let wanted: HashSet<&str> = schemas.iter().map(String::as_str).collect();
        let scripts = dialect.scripts();
        // What the server made, such as extensions' objects, is left out
        // with what is on it.
        let members: HashSet<(String, String)> = match scripts.member_objects() {
            Some(sql) => run(vec![(sql, vec![])], &mut cx)?.await?[0]
                .iter()
                .map(|row| {
                    let text = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
                    (text(0), text(1))
                })
                .collect(),
            None => HashSet::new(),
        };
        let base = |name: &str| {
            name.split_once('(')
                .map_or(name, |(b, _)| b)
                .trim()
                .to_owned()
        };
        let objects: Vec<Scripted> = listed
            .await?
            .into_iter()
            .filter(|o| layout == Layout::DatabaseIsSchema || wanted.contains(o.schema.as_str()))
            .filter(|o| !members.contains(&(o.schema.clone(), base(&o.name))))
            .filter(|o| !members.contains(&(o.schema.clone(), o.table.clone())))
            .collect();
        let forms = dialect.forms();
        // Each object's reads: CREATE, DROP, and a table's definition.
        let create_verb = |o: &Scripted| {
            let replace = matches!(o.folder, Some(Folder::Functions | Folder::Procedures))
                && scripts.scripted(o.folder).contains(&Verb::CreateOrReplace);
            if replace {
                Verb::CreateOrReplace
            } else {
                Verb::Create
            }
        };
        let mut reads: Reads = Vec::new();
        let mut parts = Vec::with_capacity(objects.len());
        for object in &objects {
            let start = reads.len();
            reads.extend(scripts.reads(object, create_verb(object), &o));
            let create = start..reads.len();
            reads.extend(scripts.reads(object, Verb::Drop, &o));
            let drop = create.end..reads.len();
            let table_start = reads.len();
            if object.folder == Some(Folder::Tables) {
                reads.extend(forms.table_reads(&object.schema, &object.name));
            }
            parts.push((create, drop, table_start..reads.len()));
        }
        let total = reads.len().max(1) as f32;
        let mut rows: Vec<Vec<Row>> = Vec::with_capacity(reads.len());
        for chunk in reads.chunks(READS_AT_ONCE) {
            progress(10. + 85. * rows.len() as f32 / total, &mut cx);
            rows.extend(run(chunk.to_vec(), &mut cx)?.await?);
        }
        let mut defined: Vec<Defined> = objects
            .iter()
            .zip(&parts)
            .map(|(object, (create, drop, table))| {
                let script = |verb: Verb, range: &std::ops::Range<usize>| {
                    scripts
                        .script(object, verb, &rows[range.clone()], &o)
                        .unwrap_or_else(|err| vec![format!("-- {err}")])
                };
                Defined {
                    object: object.clone(),
                    create: script(create_verb(object), create),
                    drop: script(Verb::Drop, drop),
                    table: (object.folder == Some(Folder::Tables)).then(|| {
                        forms.table_def(&object.schema, &object.name, &rows[table.clone()])
                    }),
                }
            })
            .collect();
        // The indexes of primary keys and unique constraints come with them.
        let keys: HashSet<(String, String)> = defined
            .iter()
            .filter_map(|d| d.table.as_ref())
            .flat_map(|t| {
                t.constraints
                    .iter()
                    .filter(|c| {
                        matches!(
                            c.kind,
                            ConstraintKind::PrimaryKey
                                | ConstraintKind::Unique
                                | ConstraintKind::Exclusion
                        )
                    })
                    .map(|c| (t.schema.to_lowercase(), c.name.to_lowercase()))
            })
            .collect();
        defined.retain(|d| {
            d.object.folder != Some(Folder::Indexes)
                || !keys.contains(&(d.object.schema.to_lowercase(), d.object.name.to_lowercase()))
        });
        progress(95., &mut cx);
        let objects: Vec<Scripted> = defined.iter().map(|d| d.object.clone()).collect();
        let dependency_reads = scripts.dependency_reads(&database, single.as_deref());
        let (defined, edges) = if dependency_reads.is_empty() {
            (defined, Vec::new())
        } else {
            let rows = run(dependency_reads, &mut cx)?.await?;
            let (edges, parts) = schema_sync::dependencies(&objects, &rows);
            // Sequences of identity and serial columns come with their tables.
            schema_sync::without_parts(&defined, &edges, &parts)
        };
        let all_schemas = match layout {
            Layout::DatabaseIsSchema => vec![database.clone()],
            _ => {
                let rows = run(vec![(dialect.catalog().schemas(), vec![])], &mut cx)?.await?;
                rows[0]
                    .iter()
                    .filter_map(|row| row.first().cloned().flatten())
                    .collect()
            }
        };
        progress(100., &mut cx);
        Ok(Snapshot {
            defined,
            edges,
            schemas: all_schemas,
        })
    }
}

/// Opens the setup with `settings`; Compare shows the outcome in `into`, or
/// in a new tab.
pub fn open(
    services: Services,
    settings: Settings,
    into: Option<WeakEntity<CompareView>>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = settings.tool.title();
    let view = cx.new(|cx| SetupDialog::new(services, settings, into, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        dialog
            .title(title)
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

struct SidePanel {
    server: Choice,
    database: Choice,
    /// The database's schemas, and whether each is compared.
    schemas: Vec<(String, bool)>,
    /// The database `schemas` are of.
    schemas_of: String,
    /// The target's schema a single source schema is compared with.
    schema: Choice,
}

#[derive(Clone, Copy, PartialEq)]
enum Which {
    Source,
    Target,
}

struct SetupDialog {
    services: Services,
    settings: Settings,
    source: SidePanel,
    target: SidePanel,
    /// The dialect's kinds, and whether each is compared.
    folders: Vec<(Folder, bool)>,
    into: Option<WeakEntity<CompareView>>,
    _subscriptions: Vec<Subscription>,
}

impl SetupDialog {
    fn new(
        services: Services,
        settings: Settings,
        into: Option<WeakEntity<CompareView>>,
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
        let registry = services.registry.clone();
        let panel = |side: &Side, window: &mut Window, cx: &mut Context<Self>| {
            let one = |name: &str| -> Vec<SharedString> {
                (!name.is_empty())
                    .then(|| name.to_owned().into())
                    .into_iter()
                    .collect()
            };
            let schema = side.schemas.first().cloned().unwrap_or_default();
            SidePanel {
                server: choice(&servers, &name_of(&registry, &side.server, cx), window, cx),
                database: choice(&one(&side.database), &side.database, window, cx),
                schemas: side.schemas.iter().map(|s| (s.clone(), true)).collect(),
                schemas_of: side.database.clone(),
                schema: choice(&one(&schema), &schema, window, cx),
            }
        };
        let source = panel(&settings.source, window, cx);
        let target = panel(&settings.target, window, cx);
        let mut subscriptions = Vec::new();
        for (which, side) in [(Which::Source, &source), (Which::Target, &target)] {
            subscriptions.push(cx.subscribe_in(
                &side.server,
                window,
                move |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.load_databases(which, window, cx);
                    this.follow_dialect(cx);
                },
            ));
            subscriptions.push(cx.subscribe_in(
                &side.database,
                window,
                move |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    this.load_schemas(which, window, cx)
                },
            ));
        }
        let mut this = Self {
            services,
            source,
            target,
            folders: Vec::new(),
            into,
            settings,
            _subscriptions: subscriptions,
        };
        this.follow_dialect(cx);
        for which in [Which::Source, Which::Target] {
            if !this.server(which, cx).is_empty() {
                // Once shown, so a login prompt opens above the dialog.
                cx.defer_in(window, move |this, window, cx| {
                    this.load_databases(which, window, cx)
                });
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

    /// The server the side's list picks.
    fn server(&self, which: Which, cx: &App) -> ServerId {
        let name = picked(&self.side(which).server, cx);
        id_of(&self.services.registry, &name, cx)
    }

    fn side_mut(&mut self, which: Which) -> &mut SidePanel {
        match which {
            Which::Source => &mut self.source,
            Which::Target => &mut self.target,
        }
    }

    fn dialect(&self, which: Which, cx: &App) -> Option<Dialect> {
        self.services.dialect(&self.server(which, cx), cx)
    }

    /// The source's kinds, checked as before.
    fn follow_dialect(&mut self, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect(Which::Source, cx) else {
            self.folders.clear();
            return cx.notify();
        };
        let before: Vec<Folder> = match self.folders.is_empty() {
            true => self.settings.folders.clone(),
            false => self
                .folders
                .iter()
                .filter(|(_, on)| *on)
                .map(|(f, _)| *f)
                .collect(),
        };
        self.folders = folders(dialect)
            .into_iter()
            .map(|f| (f, before.is_empty() || before.contains(&f)))
            .collect();
        cx.notify();
    }

    /// Logs in to the side's server when needed, then lists its databases.
    fn load_databases(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server(which, cx);
        let this = cx.entity().downgrade();
        let _ = self.services.servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.read_databases(which, window, cx));
            })
        });
    }

    fn read_databases(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let server = self.server(which, cx);
        let current = picked(&self.side(which).database, cx);
        let default = self
            .services
            .registry
            .read(cx)
            .get(&server)
            .map(|reg| reg.database.clone())
            .unwrap_or_default();
        let Ok(done) = self
            .services
            .servers
            .update(cx, |servers, _| servers.databases(&server))
        else {
            return;
        };
        let title = self.settings.tool.title();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let databases = match result {
                    Ok(databases) => databases,
                    Err(err) => return Message::error(title, err).show(window, cx),
                };
                let items: Vec<SharedString> = databases.into_iter().map(Into::into).collect();
                let wanted = [current, default]
                    .into_iter()
                    .find(|name| items.iter().any(|item| item.as_ref() == name));
                let select = this.side(which).database.clone();
                select.update(cx, |select, cx| {
                    select.set_items(items, window, cx);
                    if let Some(name) = &wanted {
                        select.set_selected_value(&SharedString::from(name.clone()), window, cx);
                    }
                });
                if wanted.is_some() {
                    this.load_schemas(which, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The database's schemas, those compared before checked.
    fn load_schemas(&mut self, which: Which, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side(which);
        let (server, database) = (self.server(which, cx), picked(&side.database, cx));
        let Some(dialect) = self.dialect(which, cx) else {
            return;
        };
        if database.is_empty() || !dialect.has_schemas() {
            self.side_mut(which).schemas.clear();
            return cx.notify();
        }
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_all(
                &server,
                &database,
                vec![(dialect.catalog().schemas(), vec![])],
            )
        }) else {
            return;
        };
        // The same database's checks stay; another's are as last time, or
        // every schema.
        let last = match which {
            Which::Source => &self.settings.source,
            Which::Target => &self.settings.target,
        };
        let side = self.side(which);
        let checked: Vec<String> = if side.schemas_of == database {
            side.schemas
                .iter()
                .filter(|(_, on)| *on)
                .map(|(s, _)| s.clone())
                .collect()
        } else if last.database == database {
            last.schemas.clone()
        } else {
            Vec::new()
        };
        let every = checked.is_empty() && side.schemas_of != database;
        cx.spawn_in(window, async move |this, cx| {
            let rows = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let system = dialect.catalog().system_schemas();
                let names: Vec<String> = rows
                    .map(|rows| {
                        rows[0]
                            .iter()
                            .filter_map(|row| row.first().cloned().flatten())
                            .filter(|s| !system.contains(&s.as_str()))
                            .collect()
                    })
                    .unwrap_or_default();
                let side = this.side_mut(which);
                side.schemas_of = database.clone();
                side.schemas = names
                    .iter()
                    .map(|s| (s.clone(), every || checked.contains(s)))
                    .collect();
                let items: Vec<SharedString> = names.iter().map(|s| s.clone().into()).collect();
                let current = picked(&side.schema, cx);
                let source_one = this.single_schema();
                let wanted = [current, source_one.unwrap_or_default()]
                    .into_iter()
                    .find(|s| names.contains(s))
                    .or_else(|| names.first().cloned());
                let select = this.side(which).schema.clone();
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

    /// The only source schema checked.
    fn single_schema(&self) -> Option<String> {
        let mut checked = self.source.schemas.iter().filter(|(_, on)| *on);
        match (checked.next(), checked.next()) {
            (Some((one, _)), None) => Some(one.clone()),
            _ => None,
        }
    }

    fn read_settings(&self, cx: &App) -> Settings {
        let checked = |side: &SidePanel| -> Vec<String> {
            side.schemas
                .iter()
                .filter(|(_, on)| *on)
                .map(|(s, _)| s.clone())
                .collect()
        };
        let target_schemas = match self.single_schema() {
            Some(_) => vec![picked(&self.target.schema, cx)]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect(),
            None => Vec::new(),
        };
        Settings {
            source: Side {
                server: self.server(Which::Source, cx),
                database: picked(&self.source.database, cx),
                schemas: checked(&self.source),
            },
            target: Side {
                server: self.server(Which::Target, cx),
                database: picked(&self.target.database, cx),
                schemas: target_schemas,
            },
            folders: self
                .folders
                .iter()
                .filter(|(_, on)| *on)
                .map(|(f, _)| *f)
                .collect(),
            ..self.settings.clone()
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.read_settings(cx);
        let title = settings.tool.title();
        let warn = |text: &str, window: &mut Window, cx: &mut Context<Self>| {
            Message::warning(title, text.to_owned()).show(window, cx)
        };
        if settings.source.database.is_empty() || settings.target.database.is_empty() {
            return warn("Choose the source's and the target's database.", window, cx);
        }
        let (source, target) = (
            self.dialect(Which::Source, cx),
            self.dialect(Which::Target, cx),
        );
        let Some(dialect) = source else {
            return warn("The source's server cannot be compared yet.", window, cx);
        };
        if target != Some(dialect) {
            return warn(
                "The source and the target must be servers of the same type.",
                window,
                cx,
            );
        }
        if dialect.has_schemas() && settings.source.schemas.is_empty() {
            return warn("Check the source's schemas to compare.", window, cx);
        }
        if settings.folders.is_empty() {
            return warn("Check the kinds of objects to compare.", window, cx);
        }
        if settings.source == settings.target {
            return warn("The source and the target are the same.", window, cx);
        }
        window.close_dialog(cx);
        schema_compare_view::start(
            self.services.clone(),
            settings,
            self.into.clone(),
            window,
            cx,
        );
    }

    fn check_schemas(&mut self, which: Which, on: bool, cx: &mut Context<Self>) {
        for (_, checked) in &mut self.side_mut(which).schemas {
            *checked = on;
        }
        cx.notify();
    }

    fn render_side(&self, which: Which, cx: &mut Context<Self>) -> impl IntoElement {
        let side = self.side(which);
        let theme = cx.theme();
        let id = |name: &str| SharedString::from(format!("{name}-{}", which as u8));
        let has_schemas = self.dialect(which, cx).is_some_and(|d| d.has_schemas());
        let schemas = side.schemas.iter().enumerate().map(|(ix, (name, on))| {
            Checkbox::new((id("schema"), ix))
                .label(name.clone())
                .checked(*on)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    this.side_mut(which).schemas[ix].1 = *checked;
                    cx.notify();
                }))
        });
        let single = self.single_schema();
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(section(
                match which {
                    Which::Source => "Source",
                    Which::Target => "Target: what the script changes",
                },
                cx,
            ))
            .child(field("Server:", Select::new(&side.server)))
            .child(field("Database:", Select::new(&side.database)))
            .when(has_schemas, |panel| match which {
                Which::Source => panel.child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_1()
                                .child(div().text_sm().child("Schemas:"))
                                .child(div().flex_1())
                                .child(
                                    tool_button(id("all"), AppIcon::SelectAll, "All")
                                        .ghost()
                                        .small()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.check_schemas(which, true, cx)
                                        })),
                                )
                                .child(
                                    tool_button(id("none"), AppIcon::X, "None")
                                        .ghost()
                                        .small()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.check_schemas(which, false, cx)
                                        })),
                                ),
                        )
                        .child(
                            v_flex()
                                .id(id("schemas"))
                                .h(px(150.))
                                .p_2()
                                .gap_1()
                                .border_1()
                                .border_color(theme.border)
                                .rounded(theme.radius)
                                .overflow_y_scrollbar()
                                .children(schemas),
                        ),
                ),
                Which::Target => match single {
                    Some(schema) => panel.child(field(
                        format!("Schema for {schema}:"),
                        Select::new(&side.schema),
                    )),
                    None => panel.child(field(
                        "Schemas:",
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("The source's, by their names; those it lacks are made."),
                    )),
                },
            })
    }
}

impl Render for SetupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let source = self.render_side(Which::Source, cx).into_any_element();
        let target = self.render_side(Which::Target, cx).into_any_element();
        let option = |id: &'static str,
                      label: &'static str,
                      on: bool,
                      set: fn(&mut schema_sync::Options, bool)| {
            Checkbox::new(id)
                .label(label)
                .checked(on)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    set(&mut this.settings.options, *checked);
                    cx.notify();
                }))
        };
        let o = self.settings.options.clone();
        let kinds = self.folders.iter().enumerate().map(|(ix, (folder, on))| {
            Checkbox::new(("kind", ix))
                .label(folder.label())
                .checked(*on)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    this.folders[ix].1 = *checked;
                    cx.notify();
                }))
        });
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(source)
                    .child(
                        v_flex().pt(px(120.)).child(
                            Button::new("swap")
                                .outline()
                                .icon(AppIcon::ArrowRightLeft)
                                .tooltip("Swap Source and Target")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    std::mem::swap(&mut this.source, &mut this.target);
                                    std::mem::swap(
                                        &mut this.settings.source,
                                        &mut this.settings.target,
                                    );
                                    for which in [Which::Source, Which::Target] {
                                        this.load_schemas(which, window, cx);
                                    }
                                    this.follow_dialect(cx);
                                })),
                        ),
                    )
                    .child(target),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_2()
                            .child(section("Objects", cx))
                            .child(h_flex().flex_wrap().gap_x_4().gap_y_2().children(kinds)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_2()
                            .child(section("Compared", cx))
                            .child(option(
                                "whitespace",
                                "Ignore whitespace in definitions",
                                o.ignore_whitespace,
                                |o, on| o.ignore_whitespace = on,
                            ))
                            .child(option(
                                "case",
                                "Ignore letter case in definitions",
                                o.ignore_case,
                                |o, on| o.ignore_case = on,
                            ))
                            .child(option("comments", "Comments", o.comments, |o, on| {
                                o.comments = on
                            }))
                            .child(option(
                                "grants",
                                "Permissions (GRANT)",
                                o.grants,
                                |o, on| o.grants = on,
                            ))
                            .child(option("owners", "Owners", o.owners, |o, on| o.owners = on))
                            .child(option(
                                "storage",
                                "Storage: tablespaces, filegroups, parameters",
                                o.storage,
                                |o, on| o.storage = on,
                            ))
                            .child(option(
                                "column-order",
                                "The order of table columns",
                                o.column_order,
                                |o, on| o.column_order = on,
                            )),
                    ),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(div().flex_1())
                    .child(
                        Button::new("compare")
                            .primary()
                            .label("Compare")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.compare(window, cx))),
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
