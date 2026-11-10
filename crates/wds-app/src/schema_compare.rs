//! Tools › Schema Compare: steps that choose a source and a target database,
//! their schemas and kinds of objects, and what is compared; the compare
//! runs in a tab of its own, which also writes the script that makes the
//! target like the source. The steps save as a task file.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::schema_sync;
use wds_catalog::{Dialect, Folder};
use wds_service::schema_compare;
pub use wds_service::schema_compare::{Side, Snapshot, folders};

use crate::data_compare::Services;
use crate::grid::tool_button;
use crate::icons::AppIcon;
use crate::message::Message;
use crate::options::Options;
use crate::register_dialog::{field, section};
use crate::schema_compare_view::{self, CompareView};
use crate::servers::{ServerId, id_of, name_of};
use crate::table_form::{Choice, choice, picked};
use crate::task_file;
use crate::wizard::{self, Card, Moves};
use crate::work_area::{Document, DocumentEvent};

pub const TITLE: &str = "Schema Compare";

const STEPS: [Card; 3] = [
    Card {
        title: "Databases",
        purpose: "Choose the source and the target",
        picture: AppIcon::Database,
    },
    Card {
        title: "Objects",
        purpose: "Choose the schemas and kinds",
        picture: AppIcon::Layers,
    },
    Card {
        title: "Options",
        purpose: "Set what is compared",
        picture: AppIcon::Settings,
    },
];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    pub source: Side,
    pub target: Side,
    /// None: every kind.
    pub folders: Vec<Folder>,
    pub options: schema_sync::Options,
    /// Every difference checked for the script when the results show.
    pub check_all: bool,
}

impl Settings {
    /// Each source schema with the target schema it is compared with.
    pub fn schema_map(&self, dialect: Dialect) -> Vec<(String, String)> {
        schema_compare::schema_map(dialect, &self.source, &self.target)
    }

    pub fn label(&self, services: &Services, cx: &App) -> String {
        let side = |side: &Side| side_label(side, services, cx);
        format!("{} → {}", side(&self.source), side(&self.target))
    }
}

/// `server › database`, as headings show it.
pub fn side_label(side: &Side, services: &Services, cx: &App) -> String {
    format!("{} › {}", services.name(&side.server, cx), side.database)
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
    let options = crate::workspace::script_options(cx.global::<Options>(), dialect);
    let compared = compared.clone();
    let mut reader = services.reader(&side.server, None, cx);
    let mut cx = cx.to_async();
    async move {
        let mut progress = |percent: f32| progress(percent, &mut cx);
        schema_compare::snapshot(
            &mut reader,
            &side,
            dialect,
            &folders,
            &compared,
            &options,
            &mut progress,
        )
        .await
    }
}

/// Opens the steps with `settings`, saved in `file` when they came from
/// one; Compare shows the outcome in `into`, or in a new tab.
pub fn open(
    services: Services,
    settings: Settings,
    into: Option<WeakEntity<CompareView>>,
    file: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    let workspace = services.workspace.clone();
    let view = cx.new(|cx| SetupDialog::new(services, settings, into, file, window, cx));
    wizard::open(workspace, view, window, cx);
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
    /// The task file the steps came from or were saved in.
    file: Option<PathBuf>,
    moves: Moves,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl SetupDialog {
    fn new(
        services: Services,
        settings: Settings,
        into: Option<WeakEntity<CompareView>>,
        file: Option<PathBuf>,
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
            file,
            moves: Moves::default(),
            focus: cx.focus_handle(),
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

    /// What the steps before `step` still lack.
    fn missing(&self, step: usize, settings: &Settings, cx: &App) -> Option<&'static str> {
        if step > 0 {
            if settings.source.database.is_empty() || settings.target.database.is_empty() {
                return Some("Choose the source's and the target's database.");
            }
            let source = self.dialect(Which::Source, cx);
            let Some(dialect) = source else {
                return Some("The source's server cannot be compared yet.");
            };
            if self.dialect(Which::Target, cx) != Some(dialect) {
                return Some("The source and the target must be servers of the same type.");
            }
        }
        if step > 1 {
            let has_schemas = self
                .dialect(Which::Source, cx)
                .is_some_and(|d| d.has_schemas());
            if has_schemas && settings.source.schemas.is_empty() {
                return Some("Check the source's schemas to compare.");
            }
            if settings.folders.is_empty() {
                return Some("Check the kinds of objects to compare.");
            }
        }
        None
    }

    fn go(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.read_settings(cx);
        if let Some(text) = self.missing(step, &settings, cx) {
            return Message::warning(TITLE, text).show(window, cx);
        }
        self.moves.go(step);
        cx.notify();
    }

    /// The settings, once every step has what it needs.
    fn ready(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Settings> {
        let settings = self.read_settings(cx);
        if let Some(text) = self.missing(STEPS.len(), &settings, cx) {
            Message::warning(TITLE, text).show(window, cx);
            return None;
        }
        if settings.source == settings.target {
            Message::warning(TITLE, "The source and the target are the same.").show(window, cx);
            return None;
        }
        Some(settings)
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.ready(window, cx) else {
            return;
        };
        schema_compare_view::start(
            self.services.clone(),
            settings,
            self.into.clone(),
            window,
            cx,
        );
        let shown = self.into.as_ref().map(|view| view.entity_id());
        wizard::done(&self.services.workspace, shown, window, cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = self.ready(window, cx) else {
            return;
        };
        let task = task_file::schema_task(&settings, self.services.registry.read(cx));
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

    fn check_schemas(&mut self, which: Which, on: bool, cx: &mut Context<Self>) {
        for (_, checked) in &mut self.side_mut(which).schemas {
            *checked = on;
        }
        cx.notify();
    }

    fn render_databases(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let side = |which: Which, title: &'static str| {
            let side = self.side(which);
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(section(title, cx))
                .child(field("Server:", Select::new(&side.server)))
                .child(field("Database:", Select::new(&side.database)))
        };
        h_flex()
            .items_start()
            .gap_4()
            .child(side(Which::Source, "Source"))
            .child(
                v_flex().pt(px(56.)).child(
                    Button::new("swap")
                        .outline()
                        .icon(AppIcon::ArrowRightLeft)
                        .tooltip("Swap Source and Target")
                        .on_click(cx.listener(|this, _, window, cx| {
                            std::mem::swap(&mut this.source, &mut this.target);
                            std::mem::swap(&mut this.settings.source, &mut this.settings.target);
                            for which in [Which::Source, Which::Target] {
                                this.load_schemas(which, window, cx);
                            }
                            this.follow_dialect(cx);
                        })),
                ),
            )
            .child(side(Which::Target, "Target: what the script changes"))
    }

    fn render_objects(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, radius, muted) = (theme.border, theme.radius, theme.muted_foreground);
        let has_schemas = self
            .dialect(Which::Source, cx)
            .is_some_and(|d| d.has_schemas());
        let schemas = self
            .source
            .schemas
            .iter()
            .enumerate()
            .map(|(ix, (name, on))| {
                Checkbox::new(("schema", ix))
                    .label(name.clone())
                    .checked(*on)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.source.schemas[ix].1 = *checked;
                        cx.notify();
                    }))
            });
        let kinds = self.folders.iter().enumerate().map(|(ix, (folder, on))| {
            Checkbox::new(("kind", ix))
                .label(folder.label())
                .checked(*on)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    this.folders[ix].1 = *checked;
                    cx.notify();
                }))
        });
        let schemas = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_1()
                    .child(section("Source schemas", cx).flex_1())
                    .child(
                        tool_button("all", AppIcon::SelectAll, "All")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.check_schemas(Which::Source, true, cx)
                            })),
                    )
                    .child(
                        tool_button("none", AppIcon::X, "None")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.check_schemas(Which::Source, false, cx)
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("schemas")
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_1()
                    .border_1()
                    .border_color(border)
                    .rounded(radius)
                    .overflow_y_scrollbar()
                    .children(schemas),
            )
            .child(match self.single_schema() {
                Some(schema) => field(
                    format!("Target for {schema}:"),
                    Select::new(&self.target.schema),
                ),
                None => field(
                    "Target schemas:",
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("The source's, by their names; those it lacks are made."),
                ),
            });
        h_flex()
            .size_full()
            .items_start()
            .gap_4()
            .when(has_schemas, |page| page.child(schemas))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(section("Kinds of objects", cx))
                    .child(h_flex().flex_wrap().gap_x_4().gap_y_2().children(kinds)),
            )
    }

    fn render_options(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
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
        h_flex()
            .items_start()
            .gap_4()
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
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap_2()
                    .child(section("Results", cx))
                    .child(
                        Checkbox::new("check-all")
                            .label("Check every difference for the script")
                            .checked(self.settings.check_all)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.settings.check_all = *checked;
                                cx.notify();
                            })),
                    )
                    .child(div().text_sm().text_color(muted).child(
                        "Then Synchronize makes the script of them all at once; \
                         else check those it makes.",
                    )),
            )
    }
}

impl Render for SetupDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let page = match self.moves.current {
            0 => self.render_databases(cx).into_any_element(),
            1 => self.render_objects(cx).into_any_element(),
            _ => self.render_options(cx).into_any_element(),
        };
        let go: wizard::Go<Self> = |this, step, window, cx| this.go(step, window, cx);
        let header = wizard::header(&STEPS, self.moves, false, go, cx);
        let [back, next] = wizard::back_next(self.moves, STEPS.len(), false, go, cx);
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
                .disabled(!last)
                .tooltip("Save as a task, to open again or run with wds task")
                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
                .into_any_element(),
            Button::new("compare")
                .primary()
                .label("Compare")
                .min_w(px(80.))
                .disabled(!last)
                .on_click(cx.listener(|this, _, window, cx| this.compare(window, cx)))
                .into_any_element(),
            wizard::cancel(false, cx).into_any_element(),
        ];
        let moves = self.moves;
        wizard::frame(
            header,
            page,
            moves,
            false,
            status,
            buttons,
            border,
            &self.focus,
        )
    }
}

impl EventEmitter<DocumentEvent> for SetupDialog {}

impl Focusable for SetupDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for SetupDialog {
    fn title(&self, _: &App) -> SharedString {
        wizard::title(TITLE, self.file.as_deref())
    }

    fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    fn file_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        wizard::file_moved(&mut self.file, from, to);
        cx.notify();
    }
}
