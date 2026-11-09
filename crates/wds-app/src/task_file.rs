//! Task files (`.wds`) in the app: a wizard's settings saved, to open it
//! again or to run with `wds task`; opening one opens its wizard.

use std::path::{Path, PathBuf};

use gpui_kit::*;
use wds_servers::registry::ServerRegistry;
use wds_service::schema_compare::{folders, kind_name, kinds};
use wds_service::task::{self, Connection, Task};

use crate::data_compare::{self, Services, SideSettings};
use crate::message::Message;
use crate::schema_compare::{self, Side};
use crate::servers::ServerId;
use crate::sql_task;

/// The connection as a task names it.
pub fn connection(registry: &ServerRegistry, server: &ServerId) -> Connection {
    registry
        .get(server)
        .map(Connection::of)
        .unwrap_or_else(|| Connection {
            connection: server.clone(),
            name: String::new(),
        })
}

/// The connection a task names; none when it is not registered here, and
/// why in `missing`.
pub fn server(registry: &ServerRegistry, at: &Connection, missing: &mut Vec<String>) -> ServerId {
    match at.find(registry) {
        Ok(reg) => reg.id.clone(),
        Err(err) => {
            if !missing.contains(&err) {
                missing.push(err);
            }
            ServerId::default()
        }
    }
}

pub fn schema_task(settings: &schema_compare::Settings, registry: &ServerRegistry) -> Task {
    let side = |side: &Side| task::SchemaSide {
        at: connection(registry, &side.server),
        database: side.database.clone(),
        schemas: side.schemas.clone(),
    };
    let dialect = registry
        .get(&settings.source.server)
        .and_then(|reg| crate::servers::dialect(&reg.server_type));
    let every = dialect.is_some_and(|d| folders(d) == settings.folders);
    Task::SchemaCompare(task::SchemaCompare {
        source: side(&settings.source),
        target: side(&settings.target),
        objects: match every {
            true => Vec::new(),
            false => settings.folders.iter().map(|f| kind_name(*f)).collect(),
        },
        compared: (&settings.options).into(),
        check_all: settings.check_all,
    })
}

fn schema_settings(
    task: &task::SchemaCompare,
    registry: &ServerRegistry,
    missing: &mut Vec<String>,
) -> schema_compare::Settings {
    let mut side = |side: &task::SchemaSide| Side {
        server: server(registry, &side.at, missing),
        database: side.database.clone(),
        schemas: side.schemas.clone(),
    };
    let (source, target) = (side(&task.source), side(&task.target));
    let dialect = registry
        .get(&source.server)
        .and_then(|reg| crate::servers::dialect(&reg.server_type));
    let folders = match dialect {
        Some(dialect) => kinds(dialect, &task.objects).unwrap_or_else(|err| {
            missing.push(err);
            Vec::new()
        }),
        None => Vec::new(),
    };
    schema_compare::Settings {
        source,
        target,
        folders,
        options: (&task.compared).into(),
        check_all: task.check_all,
    }
}

pub fn data_task(settings: &data_compare::Settings, registry: &ServerRegistry) -> Task {
    let side = |side: &SideSettings| task::DataSide {
        at: connection(registry, &side.server),
        database: side.database.clone(),
        schema: side.table.as_ref().map(|(schema, _)| schema.clone()),
        table: side.table.as_ref().map(|(_, table)| table.clone()),
        query: side.query.clone(),
        key: side.key.clone(),
        columns: match side.columns.trim() {
            "*" => String::new(),
            columns => columns.to_owned(),
        },
        sort: side.sort.clone(),
    };
    Task::DataCompare(task::DataCompare {
        source: side(&settings.source),
        target: side(&settings.target),
        only_different: settings.only_different,
        ignore_case: settings.ignore_case,
        max_rows: settings.max_rows,
        script: settings.script.map(Into::into),
        statements: settings.statements.into(),
    })
}

fn data_settings(
    task: &task::DataCompare,
    registry: &ServerRegistry,
    missing: &mut Vec<String>,
) -> data_compare::Settings {
    let mut side = |side: &task::DataSide| SideSettings {
        server: server(registry, &side.at, missing),
        database: side.database.clone(),
        table: side.table.clone().map(|table| {
            let schema = side.schema.clone();
            (schema.unwrap_or_else(|| side.database.clone()), table)
        }),
        query: side.query.clone(),
        key: side.key.clone(),
        columns: side.columns.clone(),
        sort: side.sort.clone(),
    };
    data_compare::Settings {
        source: side(&task.source),
        target: side(&task.target),
        only_different: task.only_different,
        ignore_case: task.ignore_case,
        max_rows: task.max_rows,
        script: task.script.map(Into::into),
        statements: task.statements.into(),
    }
}

/// Opens the wizard of the task at `path`.
pub fn open(path: PathBuf, services: Services, window: &mut Window, cx: &mut App) {
    let task = match task::read(&path) {
        Ok(task) => task,
        Err(err) => return Message::error("Open", err).show(window, cx),
    };
    crate::recent::add(&path, cx);
    let mut missing = Vec::new();
    let title = task.title();
    let file = Some(path.clone());
    match task {
        Task::SchemaCompare(task) => {
            let settings = schema_settings(&task, services.registry.read(cx), &mut missing);
            schema_compare::open(services, settings, None, file, window, cx);
        }
        Task::DataCompare(task) => {
            let settings = data_settings(&task, services.registry.read(cx), &mut missing);
            data_compare::open(services, settings, None, file, window, cx);
        }
        Task::Sql(task) => {
            let settings =
                sql_task::settings(&task, &path, services.registry.read(cx), &mut missing);
            sql_task::open(services, settings, file, window, cx);
        }
    }
    if !missing.is_empty() {
        let text = format!(
            "{}\n\nChoose the server again in the steps.",
            missing.join("\n")
        );
        Message::warning(title, text).show(window, cx);
    }
}

/// Asks where to save, at `file` or as `name`, then writes the task `make`
/// gives for the path chosen; `saved` is told it.
pub fn save<V: 'static>(
    file: Option<&Path>,
    name: &str,
    make: impl FnOnce(&Path) -> Task + 'static,
    saved: fn(&mut V, PathBuf, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let folder = file
        .and_then(Path::parent)
        .map(Path::to_owned)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let name = match file.and_then(Path::file_name) {
        Some(file) => file.to_string_lossy().into_owned(),
        None => format!("{name}.{}", task::EXTENSION),
    };
    let picked = cx.prompt_for_new_path(&folder, Some(&name));
    cx.spawn_in(window, async move |this, cx| {
        let path = match picked.await {
            Ok(Ok(Some(path))) => path,
            Ok(Ok(None)) | Err(_) => return,
            Ok(Err(err)) => {
                let text = format!("The save dialog did not open: {err}");
                let _ = this.update_in(cx, |_, window, cx| {
                    Message::error("Save", text).show(window, cx)
                });
                return;
            }
        };
        let path = match path.extension() {
            Some(_) => path,
            None => path.with_extension(task::EXTENSION),
        };
        let text = task::text(&make(&path));
        let _ = this.update_in(
            cx,
            |this, window, cx| match wds_servers::files::write_atomic(&path, text.as_bytes()) {
                Ok(()) => {
                    crate::recent::add(&path, cx);
                    saved(this, path, window, cx);
                }
                Err(err) => {
                    let text = format!("Could not write {}: {err}", path.display());
                    Message::error("Save", text).show(window, cx)
                }
            },
        );
    })
    .detach();
}
