//! Tools › Data Masking: each server's rules that show a table column's
//! values in query results as a text of their own, or as NULL. The rules
//! are kept with the server's registration.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use wds_catalog::masking::{self, Target, Told};
use wds_catalog::scripts::Scripted;
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Folder};
use wds_jdbc::StatementResult;

use crate::data_compare::Services;
use crate::er_view;
use crate::grid::{Cell, EditGrid, GridState, tool_button};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::register_dialog::section;
use crate::script_generator::{self, Settings};
use crate::servers::Registration;
use crate::table_form::{Choice, choice, picked};

const TITLE: &str = "Data Masking";
const WIDTH: f32 = 900.;
const BODY_HEIGHT: f32 = 540.;
const ADD_TITLE: &str = "Add Masking Rules";
const ADD_WIDTH: f32 = 760.;
const ADD_HEIGHT: f32 = 500.;
/// What a masked column's header gets.
const MASKED: &str = " (masked)";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Masking {
    pub enabled: bool,
    /// Masked columns' headers say so.
    pub mark_headers: bool,
    pub rules: Vec<MaskRule>,
}

impl Masking {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskRule {
    pub enabled: bool,
    pub database: String,
    pub schema: String,
    pub table: String,
    pub column: String,
    /// Shown instead of the values; empty shows NULL.
    pub with: String,
}

impl MaskRule {
    pub(crate) fn same_column(&self, other: &MaskRule) -> bool {
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        same(&self.database, &other.database)
            && same(&self.schema, &other.schema)
            && same(&self.table, &other.table)
            && same(&self.column, &other.column)
    }
}

/// Masks what `sql` gave on the server of `reg`, as its rules say.
pub fn apply(reg: &Registration, sql: &str, results: &mut [StatementResult]) {
    let masking = &reg.masking;
    let rules: Vec<&MaskRule> = masking.rules.iter().filter(|r| r.enabled).collect();
    if !masking.enabled || rules.is_empty() {
        return;
    }
    let targets: Vec<Target> = rules
        .iter()
        .map(|rule| Target {
            database: &rule.database,
            schema: &rule.schema,
            table: &rule.table,
            column: &rule.column,
        })
        .collect();
    let told: Vec<Vec<Told>> = results
        .iter()
        .filter_map(|result| match result {
            StatementResult::Rows(table) => Some(
                table
                    .columns
                    .iter()
                    .map(|column| Told {
                        label: column.name.clone(),
                        catalog: column.source.catalog.clone(),
                        schema: column.source.schema.clone(),
                        table: column.source.table.clone(),
                        column: column.source.column.clone(),
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    let found = masking::masked(sql, &reg.database, &told, &targets);
    let tables = results.iter_mut().filter_map(|result| match result {
        StatementResult::Rows(table) => Some(table),
        _ => None,
    });
    for (table, found) in tables.zip(found) {
        for (ix, target) in found.into_iter().enumerate() {
            let Some(target) = target else {
                continue;
            };
            let with = Some(rules[target].with.clone()).filter(|with| !with.is_empty());
            for row in &mut table.rows {
                if let Some(cell) = row.get_mut(ix) {
                    *cell = with.clone();
                }
            }
            if masking.mark_headers {
                table.columns[ix].name.push_str(MASKED);
            }
        }
    }
}

/// The servers the tool offers: those of a known type.
fn offered(services: &Services, cx: &App) -> Vec<SharedString> {
    services
        .registry
        .read(cx)
        .servers()
        .iter()
        .filter(|reg| crate::servers::dialect(&reg.server_type).is_some())
        .map(|reg| reg.name.clone().into())
        .collect()
}

/// A database, and maybe a schema in it, rules are added for first.
pub type Near = (String, Option<String>);

/// Opens the rules of `server`, or of the first server; rules are added for
/// tables `near` first.
pub fn open(
    services: Services,
    server: Option<String>,
    near: Option<Near>,
    window: &mut Window,
    cx: &mut App,
) {
    let servers = offered(&services, cx);
    let Some(first) = servers.first().cloned() else {
        let text = "Register a server first: its rules are kept with it.";
        return Message::warning(TITLE, text).show(window, cx);
    };
    let (server, near) = match server.filter(|name| servers.iter().any(|s| s.as_ref() == name)) {
        Some(server) => (server, near),
        None => (first.to_string(), None),
    };
    let view = cx.new(|cx| MaskingDialog::new(services, &servers, server, near, window, cx));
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

struct MaskingDialog {
    services: Services,
    servers: Choice,
    server: String,
    /// Where the first server's rules are added for first.
    near: Option<(String, Near)>,
    /// Each server's rules as edited, saved together.
    edits: HashMap<String, Masking>,
    /// The Mask With of each of the server's rules.
    withs: Vec<Entity<InputState>>,
    grid: Entity<GridState>,
    _server: Subscription,
    _withs: Vec<Subscription>,
}

impl MaskingDialog {
    fn new(
        services: Services,
        servers: &[SharedString],
        server: String,
        near: Option<Near>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let near = near.map(|near| (server.clone(), near));
        let choice = choice(servers, &server, window, cx);
        let subscription = cx.subscribe_in(
            &choice,
            window,
            |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                let server = picked(&this.servers, cx);
                if server != this.server {
                    this.server = server;
                    this.show_rules(window, cx);
                }
            },
        );
        let mut this = Self {
            services,
            servers: choice,
            server,
            near,
            edits: HashMap::new(),
            withs: Vec::new(),
            grid: cx.new(GridState::new),
            _server: subscription,
            _withs: Vec::new(),
        };
        this.show_rules(window, cx);
        this
    }

    fn masking(&mut self, cx: &App) -> &mut Masking {
        let registry = self.services.registry.read(cx);
        self.edits.entry(self.server.clone()).or_insert_with(|| {
            registry
                .find(&self.server)
                .map(|reg| reg.masking.clone())
                .unwrap_or_default()
        })
    }

    /// The Mask With inputs for the server's rules as they are.
    fn show_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let withs: Vec<String> = self
            .masking(cx)
            .rules
            .iter()
            .map(|r| r.with.clone())
            .collect();
        self.withs = withs
            .into_iter()
            .map(|with| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("NULL")
                        .default_value(with)
                })
            })
            .collect();
        self._withs = self
            .withs
            .iter()
            .enumerate()
            .map(|(ix, input)| {
                cx.subscribe(input, move |this, input, event: &InputEvent, cx| {
                    if let InputEvent::Change = event {
                        let with = input.read(cx).value().to_string();
                        if let Some(rule) = this.masking(cx).rules.get_mut(ix) {
                            rule.with = with;
                        }
                    }
                })
            })
            .collect();
        self.grid.update(cx, |grid, cx| grid.clear(cx));
        cx.notify();
    }

    fn add_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let done = move |rules: Vec<MaskRule>, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                let masking = this.masking(cx);
                for rule in rules {
                    match masking.rules.iter_mut().find(|r| r.same_column(&rule)) {
                        Some(existing) => *existing = rule,
                        None => masking.rules.push(rule),
                    }
                }
                this.show_rules(window, cx);
            });
        };
        let near = self
            .near
            .as_ref()
            .filter(|(server, _)| *server == self.server)
            .map(|(_, near)| near.clone());
        open_add(
            self.services.clone(),
            self.server.clone(),
            near,
            Rc::new(done),
            window,
            cx,
        );
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let registry = self.services.registry.clone();
        let saved = registry.update(cx, |registry, cx| {
            for (server, masking) in &self.edits {
                let Some(reg) = registry.find(server).cloned() else {
                    continue;
                };
                if reg.masking == *masking {
                    continue;
                }
                let reg = Registration {
                    masking: masking.clone(),
                    ..reg
                };
                registry.save(Some(server), reg)?;
            }
            cx.notify();
            Ok::<(), String>(())
        });
        match saved {
            Ok(()) => window.close_dialog(cx),
            Err(err) => Message::error(TITLE, err).show(window, cx),
        }
    }
}

impl Render for MaskingDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let masking = self.masking(cx).clone();
        let this = cx.entity().downgrade();
        let rows: Vec<Vec<Cell>> = masking
            .rules
            .iter()
            .enumerate()
            .map(|(ix, rule)| {
                let this = this.clone();
                vec![
                    Cell::check(
                        ("rule", ix),
                        rule.enabled,
                        false,
                        move |on: &bool, _: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                if let Some(rule) = this.masking(cx).rules.get_mut(ix) {
                                    rule.enabled = *on;
                                }
                                cx.notify();
                            });
                        },
                    ),
                    Cell::text(rule.database.clone()),
                    Cell::text(rule.schema.clone()),
                    Cell::text(rule.table.clone()),
                    Cell::text(rule.column.clone()),
                    match self.withs.get(ix) {
                        Some(with) => Cell::input(with, false, cx),
                        None => Cell::empty(),
                    },
                ]
            })
            .collect();
        let enable_all = |on: bool| {
            cx.listener(move |this: &mut Self, _, _, cx| {
                for rule in &mut this.masking(cx).rules {
                    rule.enabled = on;
                }
                cx.notify();
            })
        };
        let grid = EditGrid::new("masking-rules", &self.grid)
            .column("", 40.)
            .column("Database", 130.)
            .column("Schema", 120.)
            .column("Table or View", 170.)
            .column("Column", 150.)
            .column("Mask With", 200.)
            .rows(rows)
            .on_add("Add Rules", {
                let this = this.clone();
                move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.add_rules(window, cx));
                }
            })
            .on_remove("Remove Rule", {
                let this = this.clone();
                move |ix: &usize, window, cx| {
                    let ix = *ix;
                    let _ = this.update(cx, |this, cx| {
                        let rules = &mut this.masking(cx).rules;
                        if ix < rules.len() {
                            rules.remove(ix);
                        }
                        this.show_rules(window, cx);
                    });
                }
            })
            .remove_question("Remove the selected rule?")
            .tool(
                tool_button("enable-all", AppIcon::SelectAll, "All")
                    .ghost()
                    .small()
                    .on_click(enable_all(true)),
            )
            .tool(
                tool_button("enable-none", AppIcon::X, "None")
                    .ghost()
                    .small()
                    .on_click(enable_all(false)),
            );
        let option =
            |id: &'static str, label: &'static str, on: bool, set: fn(&mut Masking, bool)| {
                Checkbox::new(id)
                    .label(label)
                    .checked(on)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        set(this.masking(cx), *checked);
                        cx.notify();
                    }))
            };
        let border = cx.theme().border;
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child("Server:"))
                    .child(div().w(px(320.)).child(Select::new(&self.servers))),
            )
            .child(option(
                "masking-enabled",
                "Mask the data in this server's query results",
                masking.enabled,
                |m, on| m.enabled = on,
            ))
            .child(option(
                "masking-headers",
                "Mark the masked columns in the result headers",
                masking.mark_headers,
                |m, on| m.mark_headers = on,
            ))
            .child(section("Rules", cx))
            .child(grid.flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("An empty Mask With shows NULL."),
                    )
                    .child(
                        Button::new("save")
                            .primary()
                            .label("Save")
                            .min_w(px(80.))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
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

type Added = Rc<dyn Fn(Vec<MaskRule>, &mut Window, &mut App)>;

fn open_add(
    services: Services,
    server: String,
    near: Option<Near>,
    done: Added,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(dialect) = services.dialect(&server, cx) else {
        return;
    };
    let view = cx.new(|cx| AddRules::new(services, server, dialect, near, done, window, cx));
    window.open_dialog(cx, move |dialog, window, _| {
        let free = window.viewport_size().height - px(ADD_HEIGHT + 80.);
        dialog
            .title(ADD_TITLE)
            .width(px(ADD_WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
    });
}

struct ColumnRow {
    name: String,
    data_type: String,
    checked: bool,
    with: Entity<InputState>,
}

/// Picks a table or view, and which of its columns are masked with what.
struct AddRules {
    services: Services,
    server: String,
    dialect: Dialect,
    near: Option<Near>,
    database: Choice,
    schema: Choice,
    table: Choice,
    /// The tables and views of the schema.
    tables: Vec<Scripted>,
    columns: Vec<ColumnRow>,
    /// While a list is read.
    reading: bool,
    grid: Entity<GridState>,
    done: Added,
    _subscriptions: Vec<Subscription>,
}

impl AddRules {
    fn new(
        services: Services,
        server: String,
        dialect: Dialect,
        near: Option<Near>,
        done: Added,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let database = choice(&[], "", window, cx);
        let schema = choice(&[], "", window, cx);
        let table = choice(&[], "", window, cx);
        let changed = |load: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            move |this: &mut Self,
                  _: &Choice,
                  _: &SelectEvent<Vec<SharedString>>,
                  window: &mut Window,
                  cx: &mut Context<Self>| load(this, window, cx)
        };
        let subscriptions = vec![
            cx.subscribe_in(&database, window, changed(Self::load_schemas)),
            cx.subscribe_in(&schema, window, changed(Self::load_tables)),
            cx.subscribe_in(&table, window, changed(Self::load_columns)),
        ];
        // Once shown, so a login prompt opens above it.
        cx.defer_in(window, |this, window, cx| this.log_in(window, cx));
        Self {
            services,
            server,
            dialect,
            near,
            database,
            schema,
            table,
            tables: Vec::new(),
            columns: Vec::new(),
            reading: true,
            grid: cx.new(GridState::new),
            done,
            _subscriptions: subscriptions,
        }
    }

    fn has_schemas(&self) -> bool {
        self.dialect.layout() != Layout::DatabaseIsSchema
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

    fn fail(&mut self, err: String, window: &mut Window, cx: &mut Context<Self>) {
        self.reading = false;
        cx.notify();
        Message::error(ADD_TITLE, err).show(window, cx);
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
            .find(&server)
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
                Err(err) => this.fail(err, window, cx),
            });
        })
        .detach();
    }

    fn load_schemas(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = picked(&self.database, cx);
        if database.is_empty() {
            return;
        }
        if !self.has_schemas() {
            return self.load_tables(window, cx);
        }
        let (server, dialect) = (self.server.clone(), self.dialect);
        let near = self
            .near
            .as_ref()
            .filter(|(db, _)| *db == database)
            .and_then(|(_, schema)| schema.clone());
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
        self.reading = true;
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
                    this.load_tables(window, cx);
                }
                Err(err) => this.fail(err, window, cx),
            });
        })
        .detach();
    }

    fn load_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = picked(&self.database, cx);
        let schema = Some(picked(&self.schema, cx)).filter(|s| self.has_schemas() && !s.is_empty());
        let settings = Settings {
            folders: vec![Folder::Tables, Folder::Views],
            ..Settings::new(
                self.server.clone(),
                database,
                schema,
                Some(self.dialect),
                cx,
            )
        };
        let done = script_generator::list(
            &self.services,
            &settings,
            self.dialect,
            settings.folders.clone(),
            |_, _, _| {},
            cx,
        );
        self.reading = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(tables) => {
                    let items: Vec<SharedString> =
                        tables.iter().map(|t| t.name.clone().into()).collect();
                    this.tables = tables;
                    let first = items.first().cloned();
                    this.table.update(cx, |select, cx| {
                        select.set_items(items, window, cx);
                        if let Some(first) = first {
                            select.set_selected_value(&first, window, cx);
                        }
                    });
                    this.load_columns(window, cx);
                }
                Err(err) => this.fail(err, window, cx),
            });
        })
        .detach();
    }

    /// The table or view picked.
    fn picked_table(&self, cx: &App) -> Option<&Scripted> {
        let name = picked(&self.table, cx);
        self.tables.iter().find(|table| table.name == name)
    }

    fn load_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let database = picked(&self.database, cx);
        let Some(table) = self.picked_table(cx).cloned() else {
            self.columns.clear();
            self.reading = false;
            return cx.notify();
        };
        let (db, reads) =
            er_view::columns_read(self.dialect, &database, &table.schema, &table.name);
        let server = self.server.clone();
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_all_as(&server, &db, None, reads)
        }) else {
            return;
        };
        self.reading = true;
        cx.notify();
        let dialect = self.dialect;
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(rows) => {
                    let columns =
                        er_view::columns_of(dialect, &database, &table.schema, &table.name, &rows);
                    this.columns = columns
                        .into_iter()
                        .map(|(name, data_type)| ColumnRow {
                            name,
                            data_type,
                            checked: false,
                            with: cx.new(|cx| InputState::new(window, cx).placeholder("NULL")),
                        })
                        .collect();
                    this.reading = false;
                    this.grid.update(cx, |grid, cx| grid.clear(cx));
                    cx.notify();
                }
                Err(err) => this.fail(err, window, cx),
            });
        })
        .detach();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.picked_table(cx).cloned() else {
            return;
        };
        let database = picked(&self.database, cx);
        let schema = match self.has_schemas() {
            true => table.schema.clone(),
            false => String::new(),
        };
        let rules: Vec<MaskRule> = self
            .columns
            .iter()
            .filter(|column| column.checked)
            .map(|column| MaskRule {
                enabled: true,
                database: database.clone(),
                schema: schema.clone(),
                table: table.name.clone(),
                column: column.name.clone(),
                with: column.with.read(cx).value().to_string(),
            })
            .collect();
        if rules.is_empty() {
            return Message::warning(ADD_TITLE, "Tick the columns to mask first.").show(window, cx);
        }
        window.close_dialog(cx);
        (self.done)(rules, window, cx);
    }
}

impl Render for AddRules {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let rows: Vec<Vec<Cell>> = self
            .columns
            .iter()
            .enumerate()
            .map(|(ix, column)| {
                let this = this.clone();
                vec![
                    Cell::check(
                        ("mask-column", ix),
                        column.checked,
                        false,
                        move |on: &bool, _: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                this.columns[ix].checked = *on;
                                cx.notify();
                            });
                        },
                    ),
                    Cell::text(column.name.clone()),
                    Cell::text(column.data_type.clone()),
                    Cell::input(&column.with, false, cx),
                ]
            })
            .collect();
        let check_all = |on: bool| {
            cx.listener(move |this: &mut Self, _, _, cx| {
                for column in &mut this.columns {
                    column.checked = on;
                }
                cx.notify();
            })
        };
        let grid = EditGrid::new("mask-columns", &self.grid)
            .column("", 40.)
            .column("Column", 220.)
            .column("Data Type", 200.)
            .column("Mask With", 220.)
            .rows(rows)
            .tool(
                tool_button("columns-all", AppIcon::SelectAll, "All")
                    .ghost()
                    .small()
                    .on_click(check_all(true)),
            )
            .tool(
                tool_button("columns-none", AppIcon::X, "None")
                    .ghost()
                    .small()
                    .on_click(check_all(false)),
            );
        let pick = |label: &'static str, select: &Choice| {
            h_flex()
                .gap_2()
                .child(div().text_sm().flex_none().child(label))
                .child(div().flex_1().min_w_0().child(Select::new(select)))
        };
        let chosen = self.columns.iter().filter(|c| c.checked).count();
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        v_flex()
            .w_full()
            .h(px(ADD_HEIGHT))
            .gap_2()
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(pick("Database:", &self.database)),
                    )
                    .when(self.has_schemas(), |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(pick("Schema:", &self.schema)),
                        )
                    }),
            )
            .child(pick("Table or View:", &self.table))
            .child(section("Columns", cx))
            .child(grid.flex_1())
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(div().flex_1().text_sm().text_color(muted).child(
                        match (self.reading, chosen) {
                            (true, _) => "Reading…".to_owned(),
                            (false, 1) => "1 column to mask".to_owned(),
                            (false, n) => format!("{n} columns to mask"),
                        },
                    ))
                    .child(
                        Button::new("add")
                            .primary()
                            .label("Add")
                            .min_w(px(80.))
                            .disabled(chosen == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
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

#[cfg(test)]
mod tests {
    use wds_jdbc::{Column, ResultTable, StatementResult};

    use super::{MaskRule, Masking, apply};
    use crate::servers::Registration;

    #[test]
    fn masked_columns_show_their_text_or_null() {
        let reg = Registration {
            database: "waterdata".into(),
            masking: Masking {
                enabled: true,
                mark_headers: true,
                rules: vec![MaskRule {
                    enabled: true,
                    database: "waterdata".into(),
                    schema: "hydro".into(),
                    table: "stations".into(),
                    column: "name".into(),
                    with: String::new(),
                }],
            },
            ..Registration::default()
        };
        let column = |name: &str| Column {
            name: name.into(),
            ..Column::default()
        };
        let mut results = vec![StatementResult::Rows(ResultTable {
            columns: vec![column("code"), column("name")],
            rows: vec![vec![Some("DU001".into()), Some("Mohács".into())]],
            truncated: false,
        })];
        apply(&reg, "select code, name from hydro.stations", &mut results);
        let StatementResult::Rows(table) = &results[0] else {
            panic!("rows");
        };
        assert_eq!(table.rows[0], [Some("DU001".into()), None]);
        assert_eq!(table.columns[1].name, "name (masked)");
    }
}
