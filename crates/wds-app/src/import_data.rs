//! Tools › Import Data: the rows of a CSV file or a sheet put in a table,
//! a new one or one there is, all in one transaction. Every value is
//! checked against its column before anything is written.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use wds_catalog::data_import::{self, Kind, Numbers, Target};
use wds_catalog::table::{ColumnDef, TableDef};
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Folder, Node, Quote};
use wds_jdbc::{Column, Connection};

use crate::connections::error_text;
use crate::data_compare::Services;
use crate::data_masking::Near;
use crate::grid::{Cell, EditGrid, GridState};
use crate::import_file::{self, DELIMITERS, Read, ReadAs};
use crate::message::Message;
use crate::output_text::OutputText;
use crate::register_dialog::section;
use crate::script_generator::{self, Settings};
use crate::servers::{Registration, ServerId, id_of, name_of};
use crate::session::{self, Session};
use crate::table_form::{Choice, choice, picked};
use crate::work_area::{Document, DocumentEvent};

const TITLE: &str = "Import Data";
const NEW_TABLE: &str = "(New table)";
const SKIP: &str = "(Skip)";
/// Rows an INSERT puts in.
const ROWS_AT_ONCE: usize = 200;
const PREVIEW_ROWS: usize = 100;
/// Errors told of before giving up.
const ERRORS_TOLD: usize = 10;

/// Opens Import Data on `server`, at the database and schema `near`, into
/// `table` when one is chosen.
pub fn open(
    services: Services,
    server: Option<ServerId>,
    near: Option<Near>,
    table: Option<String>,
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
    let (server, near, table) = match server.filter(offered) {
        Some(server) => (server, near, table),
        None => (first, None, None),
    };
    let workspace = services.workspace.clone();
    let view = cx.new(|cx| ImportView::new(services, &servers, server, near, table, window, cx));
    window.defer(cx, move |window, cx| {
        let _ = workspace.update(cx, |workspace, cx| {
            workspace.open_document(view, window, cx)
        });
    });
}

/// A file column and where it goes.
struct Mapping {
    import: bool,
    /// What its values show it to be.
    kind: Kind,
    /// A new table's column: its name and type.
    name: Entity<InputState>,
    data_type: Entity<InputState>,
    /// The type [`Self::kind`] gave, before any change.
    proposed: String,
    /// The column of the table there is it goes in.
    into: Choice,
}

pub struct ImportView {
    services: Services,
    path: Option<PathBuf>,
    /// The path, typed or chosen.
    file: Entity<InputState>,
    encoding: Choice,
    delimiter: Choice,
    sheet: Choice,
    header: bool,
    decimal_comma: bool,
    empty_null: bool,
    data: Option<Arc<Read>>,
    /// The ways the data was read; read again when they change.
    read_as: Option<ReadAs>,
    reading: bool,
    servers: Choice,
    server: ServerId,
    near: Option<Near>,
    /// The table chosen in the tree, picked once listed.
    wanted: Option<String>,
    database: Choice,
    schema: Choice,
    table: Choice,
    new_name: Entity<InputState>,
    /// The columns of the table there is, as the driver tells them.
    columns: Vec<Column>,
    delete_first: bool,
    mappings: Vec<Mapping>,
    mappings_grid: Entity<GridState>,
    preview_grid: Entity<GridState>,
    log: Vec<(String, bool)>,
    status: OutputText,
    running: bool,
    /// How far the import has got.
    progress: Option<String>,
    stop: Arc<AtomicBool>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ImportView {
    fn new(
        services: Services,
        servers: &[SharedString],
        server: ServerId,
        near: Option<Near>,
        wanted: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let encodings: Vec<SharedString> = crate::export::ENCODINGS
            .iter()
            .map(|e| SharedString::from(*e))
            .collect();
        let delimiters: Vec<SharedString> = DELIMITERS.iter().map(|d| (*d).into()).collect();
        let encoding = choice(&encodings, "UTF-8", window, cx);
        let delimiter = choice(&delimiters, "Auto", window, cx);
        let sheet = choice(&[], "", window, cx);
        let servers = choice(
            servers,
            &name_of(&services.registry, &server, cx),
            window,
            cx,
        );
        let database = choice(&[], "", window, cx);
        let schema = choice(&[], "", window, cx);
        let table = choice(&[NEW_TABLE.into()], NEW_TABLE, window, cx);
        let new_name = cx.new(|cx| InputState::new(window, cx));
        let file =
            cx.new(|cx| InputState::new(window, cx).placeholder("The CSV file or sheet to import"));
        type Event = SelectEvent<Vec<SharedString>>;
        let subscriptions = vec![
            cx.subscribe_in(
                &file,
                window,
                |this, input, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        let typed = input.read(cx).value().trim().to_owned();
                        if !typed.is_empty() {
                            this.set_file(PathBuf::from(typed), window, cx);
                        }
                    }
                },
            ),
            cx.subscribe_in(&encoding, window, |this, _, _: &Event, window, cx| {
                this.read_file(window, cx)
            }),
            cx.subscribe_in(&delimiter, window, |this, _, _: &Event, window, cx| {
                this.read_file(window, cx)
            }),
            cx.subscribe_in(&sheet, window, |this, _, _: &Event, window, cx| {
                this.read_file(window, cx)
            }),
            cx.subscribe_in(&servers, window, |this, _, _: &Event, window, cx| {
                let server = id_of(&this.services.registry, &picked(&this.servers, cx), cx);
                if server != this.server {
                    this.server = server;
                    this.near = None;
                    this.wanted = None;
                    this.log_in(window, cx);
                }
            }),
            cx.subscribe_in(&database, window, |this, _, _: &Event, window, cx| {
                this.load_schemas(window, cx)
            }),
            cx.subscribe_in(&schema, window, |this, _, _: &Event, window, cx| {
                this.load_tables(window, cx)
            }),
            cx.subscribe_in(&table, window, |this, _, _: &Event, window, cx| {
                this.load_columns(window, cx)
            }),
        ];
        cx.defer_in(window, |this, window, cx| this.log_in(window, cx));
        Self {
            services,
            path: None,
            file,
            encoding,
            delimiter,
            sheet,
            header: true,
            decimal_comma: false,
            empty_null: true,
            data: None,
            read_as: None,
            reading: false,
            servers,
            server,
            near,
            wanted,
            database,
            schema,
            table,
            new_name,
            columns: Vec::new(),
            delete_first: false,
            mappings: Vec::new(),
            mappings_grid: cx.new(GridState::new),
            preview_grid: cx.new(GridState::new),
            log: Vec::new(),
            status: OutputText::new(window, cx),
            running: false,
            progress: None,
            stop: Arc::default(),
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

    /// The schema the table is in, as the catalog names it.
    fn schema_name(&self, cx: &App) -> String {
        match self.has_schemas(cx) {
            true => picked(&self.schema, cx),
            false => picked(&self.database, cx),
        }
    }

    fn new_table(&self, cx: &App) -> bool {
        picked(&self.table, cx) == NEW_TABLE
    }

    fn numbers(&self) -> Numbers {
        let sheet = self.path.as_deref().is_some_and(import_file::is_sheet);
        Numbers {
            decimal_comma: self.decimal_comma && !sheet,
        }
    }

    fn say(&mut self, line: impl Into<String>, error: bool, window: &mut Window, cx: &mut App) {
        self.log.push((line.into(), error));
        self.status.set(&self.log, window, cx);
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.set_file(path, window, cx));
            }
        })
        .detach();
    }

    fn set_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let shown = path.display().to_string();
        self.file
            .update(cx, |input, cx| input.set_value(shown, window, cx));
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name: String = stem
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        let name = match self.dialect(cx) {
            Some(dialect) => unquoted(dialect, &name),
            None => name,
        };
        self.new_name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.sheet.update(cx, |select, cx| {
            select.set_items(Vec::new(), window, cx);
        });
        self.path = Some(path);
        self.read_as = None;
        self.read_file(window, cx);
    }

    /// Reads the file the way chosen, unless it was read so already.
    fn read_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let sheet = Some(picked(&self.sheet, cx)).filter(|s| !s.is_empty());
        let how = ReadAs {
            encoding: picked(&self.encoding, cx),
            delimiter: picked(&self.delimiter, cx),
            sheet: sheet.clone(),
            header: self.header,
        };
        if self.read_as.as_ref() == Some(&how) || self.reading {
            return;
        }
        self.reading = true;
        self.read_as = Some(how.clone());
        cx.notify();
        let list_sheets = import_file::is_sheet(&path) && sheet.is_none();
        let read_path = path.clone();
        let read = cx.background_spawn(async move {
            let sheets = match list_sheets {
                true => Some(import_file::sheets(&path)?),
                false => None,
            };
            let how = ReadAs {
                sheet: sheets
                    .as_ref()
                    .and_then(|s| s.first().cloned())
                    .or(how.sheet),
                ..how
            };
            import_file::read(&path, &how).map(|read| (read, sheets))
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.reading = false;
                if this.path.as_ref() != Some(&read_path) {
                    return this.read_file(window, cx);
                }
                match read {
                    Ok((read, sheets)) => this.file_read(read, sheets, window, cx),
                    Err(err) => {
                        this.data = None;
                        this.mappings.clear();
                        Message::error(TITLE, format!("The file could not be read: {err}"))
                            .show(window, cx);
                    }
                }
                // Read again if the encoding, delimiter or sheet changed meanwhile.
                this.read_file(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn file_read(
        &mut self,
        read: Read,
        sheets: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(sheets) = sheets {
            let first = sheets.first().cloned().unwrap_or_default();
            let items: Vec<SharedString> = sheets.into_iter().map(Into::into).collect();
            // Picking the first is no change the file is read again for.
            if let Some(how) = &mut self.read_as {
                how.sheet = Some(first.clone());
            }
            self.sheet.update(cx, |select, cx| {
                select.set_items(items, window, cx);
                select.set_selected_value(&SharedString::from(first), window, cx);
            });
        }
        let delimiter = match read.delimiter {
            Some('\t') => ", tab-delimited".to_owned(),
            Some(d) => format!(", delimited by {d}"),
            None => String::new(),
        };
        let told = format!(
            "Read {} rows of {} columns{delimiter}.",
            read.rows.len(),
            read.names.len()
        );
        self.say(told, false, window, cx);
        if read.not_encoding {
            let encoding = picked(&self.encoding, cx);
            self.say(
                format!("Some of the file is not {encoding}: choose the file's encoding."),
                true,
                window,
                cx,
            );
        }
        self.data = Some(Arc::new(read));
        self.preview_grid.update(cx, |grid, cx| grid.clear(cx));
        self.map_columns(window, cx);
    }

    /// Where each file column goes: a new table's column of the type its
    /// values show, or the table's column of its name.
    fn map_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(data), Some(dialect)) = (self.data.clone(), self.dialect(cx)) else {
            self.mappings.clear();
            return cx.notify();
        };
        let numbers = self.numbers();
        let mut targets: Vec<SharedString> = vec![SKIP.into()];
        targets.extend(
            self.columns
                .iter()
                .map(|c| SharedString::from(c.name.clone())),
        );
        let key = |name: &str| -> String {
            name.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect()
        };
        let by_name = data
            .names
            .iter()
            .any(|name| self.columns.iter().any(|c| key(&c.name) == key(name)));
        let by_place = !by_name && self.columns.len() == data.names.len();
        self.mappings = data
            .names
            .iter()
            .enumerate()
            .map(|(ix, name)| {
                let kind =
                    data_import::infer(data.rows.iter().map(|row| Some(row[ix].as_str())), numbers);
                let proposed =
                    data_import::type_text(&data_import::column_def(name, kind, dialect));
                let into = match (by_name, by_place) {
                    (true, _) => self
                        .columns
                        .iter()
                        .find(|c| key(&c.name) == key(name))
                        .map(|c| c.name.clone()),
                    (_, true) => Some(self.columns[ix].name.clone()),
                    _ => None,
                };
                let into = into.unwrap_or_else(|| SKIP.to_owned());
                let (name, ty) = (unquoted(dialect, name), proposed.clone());
                Mapping {
                    import: true,
                    kind,
                    name: cx.new(|cx| InputState::new(window, cx).default_value(name)),
                    data_type: cx.new(|cx| InputState::new(window, cx).default_value(ty)),
                    proposed,
                    into: choice(&targets, &into, window, cx),
                }
            })
            .collect();
        self.mappings_grid.update(cx, |grid, cx| grid.clear(cx));
        cx.notify();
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
        if database.is_empty() {
            return cx.notify();
        }
        if !self.has_schemas(cx) {
            return self.load_tables(window, cx);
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
                    this.load_tables(window, cx);
                }
                Err(err) => Message::error(TITLE, err).show(window, cx),
            });
        })
        .detach();
    }

    fn load_tables(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        let database = picked(&self.database, cx);
        if database.is_empty() {
            return;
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
                Ok(tables) => {
                    let mut items: Vec<SharedString> = vec![NEW_TABLE.into()];
                    items.extend(tables.into_iter().map(|t| SharedString::from(t.name)));
                    let wanted = this
                        .wanted
                        .take()
                        .and_then(|name| items.iter().find(|item| item.as_ref() == name).cloned())
                        .unwrap_or_else(|| NEW_TABLE.into());
                    this.table.update(cx, |select, cx| {
                        select.set_items(items, window, cx);
                        select.set_selected_value(&wanted, window, cx);
                    });
                    this.load_columns(window, cx);
                }
                Err(err) => Message::error(TITLE, err).show(window, cx),
            });
        })
        .detach();
    }

    /// The columns of the table chosen, as a query of it gives them.
    fn load_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        if self.new_table(cx) {
            self.columns.clear();
            return self.map_columns(window, cx);
        }
        let (table, schema) = (picked(&self.table, cx), self.schema_name(cx));
        let sql = format!(
            "SELECT * FROM {} WHERE 1 = 0",
            dialect.qualified(&schema, &table, Quote::Needed)
        );
        let (server, database) = (self.server.clone(), picked(&self.database, cx));
        let Ok(done) = self.services.servers.update(cx, |servers, _| {
            servers.query_table(&server, &database, sql, Some(0))
        }) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = done.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(table) => {
                    this.columns = table.columns;
                    this.map_columns(window, cx);
                }
                Err(err) => Message::error(TITLE, err).show(window, cx),
            });
        })
        .detach();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(dialect) = self.dialect(cx) else {
            return;
        };
        let Some(data) = self.data.clone() else {
            return Message::warning(TITLE, "Choose the file to import first.").show(window, cx);
        };
        let database = picked(&self.database, cx);
        if database.is_empty() {
            return Message::warning(TITLE, "Choose the database first.").show(window, cx);
        }
        let new = self.new_table(cx);
        let (quote, schema) = (Quote::Needed, self.schema_name(cx));
        // A new table's names in the case the server needs no quotes for.
        let table = match new {
            true => unquoted(dialect, self.new_name.read(cx).value().trim()),
            false => picked(&self.table, cx),
        };
        if table.is_empty() {
            return Message::warning(TITLE, "Name the new table first.").show(window, cx);
        }
        // (file column, SQL name, what it takes); a new table's columns.
        let mut columns = Vec::new();
        let mut defs = Vec::new();
        for (ix, mapping) in self.mappings.iter().enumerate() {
            if !mapping.import {
                continue;
            }
            if new {
                let name = unquoted(dialect, mapping.name.read(cx).value().trim());
                let ty = mapping.data_type.read(cx).value().trim().to_owned();
                if name.is_empty() || ty.is_empty() {
                    let text = format!("Give column {} a name and a type.", ix + 1);
                    return Message::warning(TITLE, text).show(window, cx);
                }
                let target = match ty == mapping.proposed {
                    true => mapping.kind.target(),
                    false => data_import::target_of_type(&ty),
                };
                columns.push((ix, dialect.name(&name, quote), target));
                defs.push(ColumnDef {
                    name,
                    data_type: ty,
                    nullable: true,
                    ..ColumnDef::default()
                });
            } else {
                let into = picked(&mapping.into, cx);
                if let Some(column) = self.columns.iter().find(|c| c.name == into) {
                    let target = Target::of_sql_type(column.sql_type);
                    columns.push((ix, dialect.name(&column.name, quote), target));
                }
            }
        }
        if columns.is_empty() {
            return Message::warning(TITLE, "Choose the columns to import first.").show(window, cx);
        }
        let Some(reg) = self
            .services
            .servers
            .update(cx, |servers, _| {
                servers.registration_for(&self.server, &database)
            })
            .ok()
            .flatten()
        else {
            return self.log_in(window, cx);
        };
        let qualified = dialect.qualified(&schema, &table, quote);
        let job = Job {
            reg,
            dialect,
            create: match new {
                true => dialect.forms().create_table(
                    &TableDef {
                        schema: schema.clone(),
                        name: table.clone(),
                        columns: defs,
                        ..TableDef::default()
                    },
                    quote,
                ),
                false => Vec::new(),
            },
            delete: (!new && self.delete_first).then(|| format!("DELETE FROM {qualified}")),
            names: columns.iter().map(|(_, name, _)| name.clone()).collect(),
            table: qualified,
            name: table.clone(),
            first_row: 1 + usize::from(self.header),
        };
        let convert = Convert {
            data,
            columns: columns
                .iter()
                .map(|(ix, _, target)| (*ix, *target))
                .collect(),
            numbers: self.numbers(),
            empty_null: self.empty_null,
            dialect,
            first_row: job.first_row,
        };
        match job.delete.is_some() {
            false => self.run(job, convert, window, cx),
            true => {
                let this = cx.entity().downgrade();
                let text = format!(
                    "The rows of {table} are deleted first, in the same transaction as the import."
                );
                Message::question(TITLE, text)
                    .buttons(&["Delete and Import", "Cancel"], 1)
                    .ask(window, cx, move |answer, window, cx| {
                        if answer == Some(0) {
                            let _ = this.update(cx, |this, cx| this.run(job, convert, window, cx));
                        }
                    });
            }
        }
    }

    fn run(&mut self, job: Job, convert: Convert, window: &mut Window, cx: &mut Context<Self>) {
        self.running = true;
        self.stop = Arc::default();
        self.log.clear();
        let total = convert.data.rows.len();
        self.say(format!("Checking {total} rows…"), false, window, cx);
        cx.notify();
        let started = Instant::now();
        let stop = self.stop.clone();
        let made = (!job.create.is_empty()).then(|| job.name.clone());
        let (server, database) = (self.server.clone(), job.reg.database.clone());
        let servers = self.services.servers.clone();
        cx.spawn_in(window, async move |this, cx| {
            let say = |cx: &mut AsyncWindowContext, line: String, error: bool| {
                let _ = this.update_in(cx, |this, window, cx| this.say(line, error, window, cx));
            };
            let converted = cx.background_spawn(async move { convert.rows() }).await;
            let rows = match converted {
                Ok(rows) => rows,
                Err(errors) => {
                    for error in errors {
                        say(cx, error, true);
                    }
                    say(cx, "Nothing was imported.".into(), true);
                    let _ = this.update(cx, |this, cx| {
                        this.running = false;
                        cx.notify();
                    });
                    return;
                }
            };
            say(cx, format!("Importing into {}…", job.table), false);
            let (progress, mut heard) = mpsc::unbounded::<usize>();
            let done = Session::new().run(move |conn| import(conn, &job, &rows, &progress, &stop));
            let mut last = Instant::now();
            while let Some(count) = heard.next().await {
                if last.elapsed().as_millis() >= 500 {
                    last = Instant::now();
                    let _ = this.update(cx, |this, cx| {
                        this.progress = Some(format!("{count} of {total} rows…"));
                        cx.notify();
                    });
                }
            }
            let result = done
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            let seconds = started.elapsed().as_secs_f32();
            let undone = match made.is_some() {
                true => "Nothing was imported: the transaction was rolled back and the new table dropped.",
                false => "Nothing was imported: the transaction was rolled back.",
            };
            match result {
                Ok(count) => {
                    say(cx, format!("Imported {count} rows in {seconds:.1}s."), false);
                    if let Some(name) = made {
                        // The new table is there to import into again.
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.wanted = Some(name);
                            this.load_tables(window, cx);
                        });
                        let _ = cx.update(|_, cx| {
                            let _ = servers.update(cx, |servers, cx| {
                                servers.reload_matching(
                                    &server,
                                    move |node| matches!(node, Node::Folder { db, folder: Folder::Tables, .. } if *db == database),
                                    cx,
                                )
                            });
                        });
                    }
                }
                Err(err) => {
                    say(cx, err, true);
                    say(cx, undone.into(), true);
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.running = false;
                this.progress = None;
                cx.notify();
            });
        })
        .detach();
    }
}

/// What one import does on its connection.
struct Job {
    reg: Registration,
    dialect: Dialect,
    /// The new table's CREATE; dropped again when the import fails.
    create: Vec<String>,
    delete: Option<String>,
    /// As SQL names them.
    table: String,
    names: Vec<String>,
    /// The table's own name.
    name: String,
    /// The file's row the data starts on.
    first_row: usize,
}

/// The file's rows made SQL, column by column.
struct Convert {
    data: Arc<Read>,
    columns: Vec<(usize, Target)>,
    numbers: Numbers,
    empty_null: bool,
    dialect: Dialect,
    first_row: usize,
}

impl Convert {
    /// Each row's values as SQL, or what cannot go in.
    fn rows(&self) -> Result<Vec<Vec<String>>, Vec<String>> {
        let mut errors = Vec::new();
        let mut rows = Vec::with_capacity(self.data.rows.len());
        for (n, row) in self.data.rows.iter().enumerate() {
            let mut values = Vec::with_capacity(self.columns.len());
            for &(ix, target) in &self.columns {
                let value = row[ix].as_str();
                let empty = value.trim().is_empty() && (self.empty_null || target != Target::Text);
                let value = (!empty).then_some(value);
                match data_import::literal(value, target, self.numbers, self.dialect) {
                    Ok(sql) => values.push(sql),
                    Err(err) if errors.len() < ERRORS_TOLD => errors.push(format!(
                        "Row {}, {}: {err}.",
                        n + self.first_row,
                        self.data.names[ix]
                    )),
                    Err(_) => {}
                }
            }
            rows.push(values);
        }
        match errors.is_empty() {
            true => Ok(rows),
            false => Err(errors),
        }
    }
}

/// Runs on the import's own connection: the new table made, then every
/// row in one transaction; the rows inserted, or why none were.
fn import(
    conn: &mut Option<Connection>,
    job: &Job,
    rows: &[Vec<String>],
    progress: &mpsc::UnboundedSender<usize>,
    stop: &AtomicBool,
) -> Result<usize, String> {
    let failed = |err: wds_jdbc::Error| error_text(&err.to_string());
    session::connect(conn, &job.reg).map_err(failed)?;
    let conn = conn.as_ref().expect("connected above");
    for sql in &job.create {
        conn.execute_checked(sql, None).map_err(failed)?;
    }
    let tx = conn.transaction().map_err(failed)?;
    let inserted = insert_all(conn, job, rows, progress, stop);
    let failure = match inserted {
        Ok(done) => {
            return tx
                .commit()
                .map(|()| done)
                .map_err(|err| session::commit_failed(&err));
        }
        Err(failure) => failure,
    };
    let rollback = tx.rollback();
    if rollback.is_err() || job.create.is_empty() {
        return Err(session::not_kept(&failure, rollback, ""));
    }
    let dropped = conn.execute_checked(&format!("DROP TABLE {}", job.table), None);
    Err(match dropped {
        Ok(_) => failure,
        Err(err) => format!(
            "{failure}\n\nThe table {} made for the import could not be dropped: {}",
            job.table,
            failed(err)
        ),
    })
}

/// In the transaction `import` opened, a savepoint each chunk.
fn insert_all(
    conn: &Connection,
    job: &Job,
    rows: &[Vec<String>],
    progress: &mpsc::UnboundedSender<usize>,
    stop: &AtomicBool,
) -> Result<usize, String> {
    let failed = |err: wds_jdbc::Error| error_text(&err.to_string());
    if let Some(delete) = &job.delete {
        conn.execute_checked(delete, None).map_err(failed)?;
    }
    let insert = |rows: &[Vec<String>]| {
        let sql = data_import::insert(job.dialect, &job.table, &job.names, rows);
        conn.execute_checked(&sql, None).map(drop)
    };
    let mut done = 0;
    for chunk in rows.chunks(ROWS_AT_ONCE) {
        if stop.load(Ordering::Acquire) {
            return Err("Stopped.".into());
        }
        let part = conn.transaction().map_err(failed)?;
        if let Err(err) = insert(chunk) {
            // The row turned down, as the server tells of it.
            part.rollback().map_err(failed)?;
            for (n, row) in chunk.iter().enumerate() {
                let one = conn.transaction().map_err(failed)?;
                if let Err(err) = insert(std::slice::from_ref(row)) {
                    one.rollback().map_err(failed)?;
                    let at = done + n + job.first_row;
                    return Err(format!("Row {at} was turned down: {}", failed(err)));
                }
                one.commit().map_err(failed)?;
            }
            return Err(failed(err));
        }
        part.commit().map_err(failed)?;
        done += chunk.len();
        let _ = progress.unbounded_send(done);
    }
    Ok(done)
}

/// `name` in the case the server needs no quotes for, if there is one; a
/// reserved word in the case the server keeps names in.
fn unquoted(dialect: Dialect, name: &str) -> String {
    let found = [name.to_owned(), name.to_lowercase(), name.to_uppercase()]
        .into_iter()
        .find(|n| dialect.name(n, Quote::Needed) == *n);
    let word = name.starts_with(|c: char| c.is_alphabetic())
        && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    match (found, dialect) {
        (Some(found), _) => found,
        (None, Dialect::Oracle | Dialect::Db2) if word => name.to_uppercase(),
        (None, Dialect::Postgres) if word => name.to_lowercase(),
        (None, _) => name.to_owned(),
    }
}

impl EventEmitter<DocumentEvent> for ImportView {}

impl Focusable for ImportView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Document for ImportView {
    fn title(&self, cx: &App) -> SharedString {
        format!("Import Data: {}", self.services.name(&self.server, cx)).into()
    }

    fn server(&self) -> Option<&ServerId> {
        Some(&self.server)
    }

    fn has_changes(&self, _: &App) -> bool {
        self.running
    }

    fn discard_text(&self) -> &'static str {
        "Closing the tab stops the import."
    }
}

impl Drop for ImportView {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, radius) = (theme.border, theme.muted_foreground, theme.radius);
        let busy = self.running;
        let new = self.new_table(cx);
        let sheet = self.path.as_deref().is_some_and(import_file::is_sheet);
        let pick = |label: &'static str, select: &Choice, width: f32| {
            h_flex()
                .gap_2()
                .child(div().text_sm().flex_none().child(label))
                .child(div().w(px(width)).child(Select::new(select)))
        };
        let check = |id: &'static str, label: &'static str, on: bool, set: fn(&mut Self, bool)| {
            Checkbox::new(id)
                .label(label)
                .checked(on)
                .on_click(cx.listener(move |this, checked: &bool, window, cx| {
                    set(this, *checked);
                    this.read_file(window, cx);
                    cx.notify();
                }))
        };
        let this = cx.entity().downgrade();
        let first = |ix: usize| -> String {
            self.data
                .as_ref()
                .and_then(|data| {
                    data.rows
                        .iter()
                        .map(|row| row[ix].trim())
                        .find(|v| !v.is_empty())
                })
                .unwrap_or_default()
                .to_owned()
        };
        let names: Vec<String> = self
            .data
            .as_ref()
            .map(|d| d.names.clone())
            .unwrap_or_default();
        let mapping_rows: Vec<Vec<Cell>> = self
            .mappings
            .iter()
            .enumerate()
            .map(|(ix, mapping)| {
                let this = this.clone();
                let mut row = vec![
                    Cell::check(
                        ("import-column", ix),
                        mapping.import,
                        busy,
                        move |on: &bool, _: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                this.mappings[ix].import = *on;
                                cx.notify();
                            });
                        },
                    ),
                    Cell::text(names.get(ix).cloned().unwrap_or_default()),
                ];
                if new {
                    row.push(Cell::input(&mapping.name, busy, cx));
                    row.push(Cell::input(&mapping.data_type, busy, cx));
                } else {
                    row.push(Cell::select(&mapping.into, busy, cx));
                    let into = picked(&mapping.into, cx);
                    let ty = self
                        .columns
                        .iter()
                        .find(|c| c.name == into)
                        .map(|c| c.type_name.clone())
                        .unwrap_or_default();
                    row.push(Cell::text(ty));
                }
                row.push(Cell::text(first(ix)));
                row
            })
            .collect();
        let mappings = EditGrid::new("import-columns", &self.mappings_grid)
            .column("", 40.)
            .column("File Column", 180.)
            .column(if new { "Name" } else { "Column" }, 200.)
            .column("Type", 180.)
            .column("First Value", 240.)
            .rows(mapping_rows)
            .editable(false);
        let preview_rows: Vec<Vec<Cell>> = self
            .data
            .as_ref()
            .map(|data| {
                data.rows
                    .iter()
                    .take(PREVIEW_ROWS)
                    .map(|row| row.iter().map(|v| Cell::text(v.clone())).collect())
                    .collect()
            })
            .unwrap_or_default();
        let preview = names
            .iter()
            .fold(
                EditGrid::new("import-preview", &self.preview_grid),
                |grid, name| grid.column(name.clone(), 140.),
            )
            .rows(preview_rows)
            .editable(false);
        let form = v_flex()
            .id("import-form")
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .overflow_y_scrollbar()
            .child(section("File", cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().flex_none().child("File:"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.file).small()),
                    )
                    .child(
                        Button::new("import-browse")
                            .outline()
                            .small()
                            .label("Choose File…")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_4()
                    .when(sheet, |row| row.child(pick("Sheet:", &self.sheet, 200.)))
                    .when(!sheet, |row| {
                        row.child(pick("Encoding:", &self.encoding, 220.))
                            .child(pick("Delimiter:", &self.delimiter, 120.))
                    }),
            )
            .child(
                h_flex()
                    .gap_6()
                    .child(check(
                        "import-header",
                        "First row names the columns",
                        self.header,
                        |t, on| t.header = on,
                    ))
                    .when(!sheet, |row| {
                        row.child(check(
                            "import-comma",
                            "Numbers have a decimal comma",
                            self.decimal_comma,
                            |t, on| {
                                t.decimal_comma = on;
                                t.read_as = None;
                            },
                        ))
                    })
                    .child(check(
                        "import-null",
                        "Empty values are NULL",
                        self.empty_null,
                        |t, on| t.empty_null = on,
                    )),
            )
            .child(section("Into", cx))
            .child(
                h_flex()
                    .gap_4()
                    .child(pick("Server:", &self.servers, 200.))
                    .child(pick("Database:", &self.database, 200.))
                    .when(self.has_schemas(cx), |row| {
                        row.child(pick("Schema:", &self.schema, 180.))
                    }),
            )
            .child(
                h_flex()
                    .gap_4()
                    .child(pick("Table:", &self.table, 260.))
                    .when(new, |row| {
                        row.child(
                            h_flex()
                                .gap_2()
                                .child(div().text_sm().child("Name:"))
                                .child(div().w(px(240.)).child(Input::new(&self.new_name).small())),
                        )
                    })
                    .when(!new, |row| {
                        row.child(check(
                            "import-delete",
                            "Delete the table's rows first",
                            self.delete_first,
                            |t, on| t.delete_first = on,
                        ))
                    }),
            )
            .child(section("Columns", cx))
            .child(mappings.h(px(220.)))
            .child(section("Preview", cx))
            .child(preview.h(px(220.)))
            .child(section("Status", cx))
            .child(
                div()
                    .h(px(140.))
                    .flex_none()
                    .border_1()
                    .border_color(border)
                    .rounded(radius)
                    .overflow_hidden()
                    .child(Editor::new(&self.status.editor).readonly(true).size_full()),
            );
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
                        Button::new("import-run")
                            .primary()
                            .label("Import")
                            .loading(busy)
                            .disabled(busy || self.data.is_none() || self.reading)
                            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                    )
                    .child(
                        Button::new("import-stop")
                            .outline()
                            .label("Stop")
                            .disabled(!busy)
                            .on_click(cx.listener(|this, _, _, _| {
                                this.stop.store(true, Ordering::Release)
                            })),
                    )
                    .child(
                        Button::new("import-close")
                            .outline()
                            .label("Close")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DocumentEvent::Close))),
                    )
                    .child(div().flex_1())
                    .child(div().text_sm().text_color(muted).child(
                        self.progress.clone().unwrap_or_else(|| {
                            "Every value is checked before the rows are written in one \
                                 transaction."
                                .into()
                        }),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Arc, Convert, Dialect, Numbers, Read, Target};

    #[test]
    fn checks_every_value_first() {
        let data = Arc::new(Read {
            names: vec!["station".into(), "level".into()],
            rows: vec![
                vec!["Budapest".into(), "3,25".into()],
                vec!["Szeged".into(), "".into()],
                vec!["Paks".into(), "abc".into()],
            ],
            delimiter: Some(';'),
            not_encoding: false,
        });
        let convert = |numbers| Convert {
            data: data.clone(),
            columns: vec![(0, Target::Text), (1, Target::Number)],
            numbers,
            empty_null: true,
            dialect: Dialect::Postgres,
            first_row: 2,
        };
        let comma = Numbers {
            decimal_comma: true,
        };
        assert_eq!(
            convert(comma).rows().unwrap_err(),
            ["Row 4, level: 'abc' is not a number."]
        );
        let mut fixed = (*data).clone();
        fixed.rows[2][1] = "1".into();
        let rows = Convert {
            data: Arc::new(fixed),
            ..convert(comma)
        }
        .rows()
        .unwrap();
        assert_eq!(rows[0], ["'Budapest'", "3.25"]);
        assert_eq!(rows[1], ["'Szeged'", "NULL"]);
    }
}
