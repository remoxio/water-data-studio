//! What the AI assistant can do in WDS: the tools it is given, what each
//! call shows and asks, and their runs through the app's own functions.

use std::path::PathBuf;

use futures::channel::oneshot;
use gpui_kit::*;
use serde_json::{Value, json};
use wds_catalog::scripts::{Scripted, Verb};
use wds_catalog::{Dialect, Folder};
use wds_jdbc::{ResultTable, StatementResult};

use crate::data_compare::Services;
use crate::data_masking::MaskRule;
use crate::options::Options;
use crate::script_generator::{self, Settings};
use crate::servers::{self, Registration};

/// The most of a script or of rows the model is sent.
const MOST_TEXT: usize = 60_000;
/// A saved or opened script this short goes back to the model too.
const SHOWN_TOO: usize = 8_000;
const DEFAULT_ROWS: u64 = 100;
const MOST_ROWS: u64 = 1000;

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required})
}

fn server_database() -> Value {
    json!({
        "server": {"type": "string", "description": "The registered server's name."},
        "database": {"type": "string", "description": "The database; the server's own when left out."},
    })
}

fn with(mut base: Value, more: Value) -> Value {
    if let (Some(base), Some(more)) = (base.as_object_mut(), more.as_object()) {
        base.extend(more.clone());
    }
    base
}

pub fn tools() -> Vec<wds_ai::Tool> {
    let kinds = "The kind of object, as the Servers panel names its folders: Tables, Views, \
                 Materialized Views, Sequences, Indexes, Triggers, Procedures, Functions, \
                 Synonyms, Packages, Domains, Datatypes, Events and so on.";
    vec![
        wds_ai::Tool {
            name: "list_servers",
            description: "Lists the servers registered in WDS: name, type, host, port, default \
                          database, login and group. Passwords are never shown.",
            schema: object_schema(json!({}), &[]),
        },
        wds_ai::Tool {
            name: "list_databases",
            description: "Lists a server's databases. Logs in first, asking the user for a \
                          password when none is known.",
            schema: object_schema(
                json!({"server": {"type": "string", "description": "The registered server's name."}}),
                &["server"],
            ),
        },
        wds_ai::Tool {
            name: "list_objects",
            description: "Lists the objects of one kind in a database: schema, name, and the \
                          table of an index or trigger. Without a schema, every schema's.",
            schema: object_schema(
                with(
                    server_database(),
                    json!({
                        "schema": {"type": "string", "description": "Only this schema's objects."},
                        "kind": {"type": "string", "description": kinds},
                    }),
                ),
                &["server", "kind"],
            ),
        },
        wds_ai::Tool {
            name: "object_ddl",
            description: "The CREATE script of objects, as WDS scripts them: tables with their \
                          columns, keys and indexes, views, triggers, procedures and so on. Use \
                          it to see a table's columns before writing SQL against it.",
            schema: object_schema(
                with(
                    server_database(),
                    json!({
                        "objects": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "kind": {"type": "string", "description": kinds},
                                    "schema": {"type": "string"},
                                    "name": {"type": "string"},
                                    "table": {"type": "string", "description": "An index's or trigger's table."},
                                },
                                "required": ["kind", "name"],
                            },
                        },
                    }),
                ),
                &["server", "objects"],
            ),
        },
        wds_ai::Tool {
            name: "generate_script",
            description: "Scripts every object of the given kinds in a database or one schema, \
                          in dependency order, as the Schema Script Generator does. With \
                          save_to the script goes straight to that file (the user confirms); \
                          with open it opens in a Query Analyzer; otherwise it is returned. \
                          Prefer save_to or open for large scripts.",
            schema: object_schema(
                with(
                    server_database(),
                    json!({
                        "schema": {"type": "string", "description": "Only this schema's objects."},
                        "kinds": {"type": "array", "items": {"type": "string"}, "description": kinds},
                        "create": {"type": "boolean", "description": "CREATE statements; true when left out."},
                        "drop": {"type": "boolean", "description": "DROP statements first; false when left out."},
                        "save_to": {"type": "string", "description": "A file path; ~ is the home folder."},
                        "open": {"type": "boolean", "description": "Open the script in a Query Analyzer."},
                    }),
                ),
                &["server", "kinds"],
            ),
        },
        wds_ai::Tool {
            name: "run_query",
            description: "Runs a read-only query and returns its rows as tab-separated text, \
                          columns masked as the server's data masking says. The user confirms, \
                          as the rows are sent to the AI provider. Never use it to change data.",
            schema: object_schema(
                with(
                    server_database(),
                    json!({
                        "sql": {"type": "string"},
                        "max_rows": {"type": "integer", "description": "At most this many rows; 100 when left out, 1000 at most."},
                    }),
                ),
                &["server", "sql"],
            ),
        },
        wds_ai::Tool {
            name: "execute_sql",
            description: "Executes statements that change the database (DDL or DML) in one \
                          transaction, rolled back when one fails. The user confirms the SQL \
                          first.",
            schema: object_schema(
                with(
                    server_database(),
                    json!({"sql": {"type": "string", "description": "One statement or a script of several."}}),
                ),
                &["server", "sql"],
            ),
        },
        wds_ai::Tool {
            name: "open_query_analyzer",
            description: "Opens a Query Analyzer on a server's database with the given SQL in \
                          its editor, not run. For scripts the user should look at or run.",
            schema: object_schema(
                with(server_database(), json!({"sql": {"type": "string"}})),
                &["server", "sql"],
            ),
        },
        wds_ai::Tool {
            name: "save_file",
            description: "Saves text to a file; ~ is the home folder. The user confirms first, \
                          and is told when it replaces a file.",
            schema: object_schema(
                json!({
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                }),
                &["path", "content"],
            ),
        },
        wds_ai::Tool {
            name: "add_masking_rules",
            description: "Adds data masking rules to a server: the columns' values show as the \
                          given text (or NULL) in Query Analyzer results. A rule for a column \
                          that has one replaces it. Masking is turned on. The user confirms.",
            schema: object_schema(
                json!({
                    "server": {"type": "string"},
                    "rules": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "database": {"type": "string"},
                                "schema": {"type": "string"},
                                "table": {"type": "string"},
                                "column": {"type": "string"},
                                "with": {"type": "string", "description": "Shown instead of the values, e.g. XXXX; empty shows NULL."},
                            },
                            "required": ["table", "column"],
                        },
                    },
                }),
                &["server", "rules"],
            ),
        },
    ]
}

fn text<'a>(input: &'a Value, key: &str) -> &'a str {
    input[key].as_str().unwrap_or_default()
}

/// A path as given, `~` its home folder.
fn path_of(given: &str) -> PathBuf {
    let home = dirs::home_dir();
    match (given.strip_prefix("~/").or(given.strip_prefix("~\\")), home) {
        (Some(rest), Some(home)) => home.join(rest),
        (None, Some(home)) if given == "~" => home,
        _ => PathBuf::from(given),
    }
}

/// What the panel shows of a call; `ask` is the question it asks first.
pub struct Shown {
    pub label: String,
    pub ask: Option<String>,
    /// SQL, a path or rules, shown under the question.
    pub detail: Option<String>,
}

fn place(input: &Value) -> String {
    match text(input, "database") {
        "" => text(input, "server").to_owned(),
        database => format!("{} › {database}", text(input, "server")),
    }
}

pub fn shown(name: &str, input: &Value) -> Shown {
    let label = |label: String| Shown {
        label,
        ask: None,
        detail: None,
    };
    match name {
        "list_servers" => label("Listed the servers".into()),
        "list_databases" => label(format!("Listed the databases of {}", text(input, "server"))),
        "list_objects" => label(format!(
            "Listed {} in {}",
            text(input, "kind"),
            place(input)
        )),
        "object_ddl" => {
            let names: Vec<&str> = input["objects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|object| object["name"].as_str())
                .collect();
            label(format!("Read the DDL of {}", names.join(", ")))
        }
        "generate_script" => {
            let kinds: Vec<&str> = input["kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let shown = label(format!(
                "Scripted the {} of {}",
                kinds.join(", "),
                place(input)
            ));
            match text(input, "save_to") {
                "" => shown,
                to => {
                    let path = path_of(to);
                    Shown {
                        ask: Some(match path.exists() {
                            true => "Generate the script and replace this file?".into(),
                            false => "Generate the script and save it to this file?".into(),
                        }),
                        detail: Some(path.display().to_string()),
                        ..shown
                    }
                }
            }
        }
        "run_query" => Shown {
            label: format!("Ran a query on {}", place(input)),
            ask: Some(format!(
                "Run this query on {} and send its rows to the AI provider?",
                place(input)
            )),
            detail: Some(text(input, "sql").to_owned()),
        },
        "execute_sql" => Shown {
            label: format!("Executed SQL on {}", place(input)),
            ask: Some(format!("Execute this on {}?", place(input))),
            detail: Some(text(input, "sql").to_owned()),
        },
        "open_query_analyzer" => label(format!("Opened a Query Analyzer on {}", place(input))),
        "save_file" => {
            let path = path_of(text(input, "path"));
            let size = text(input, "content").len();
            Shown {
                label: format!("Saved {}", path.display()),
                ask: Some(match path.exists() {
                    true => format!("Replace this file ({size} bytes)?"),
                    false => format!("Save this file ({size} bytes)?"),
                }),
                detail: Some(path.display().to_string()),
            }
        }
        "add_masking_rules" => {
            let rules: Vec<String> = input["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|rule| {
                    let with = match text(rule, "with") {
                        "" => "NULL".to_owned(),
                        with => format!("'{with}'"),
                    };
                    let name: Vec<&str> = ["database", "schema", "table", "column"]
                        .into_iter()
                        .map(|key| text(rule, key))
                        .filter(|part| !part.is_empty())
                        .collect();
                    format!("{} → {with}", name.join("."))
                })
                .collect();
            Shown {
                label: format!("Added masking rules to {}", text(input, "server")),
                ask: Some(format!(
                    "Add these masking rules to {}?",
                    text(input, "server")
                )),
                detail: Some(rules.join("\n")),
            }
        }
        other => label(other.to_owned()),
    }
}

fn closed<T>(_: T) -> String {
    "The window was closed.".into()
}

fn registration(
    services: &Services,
    server: &str,
    cx: &AsyncWindowContext,
) -> Result<Registration, String> {
    services
        .registry
        .read_with(cx, |registry, _| registry.find(server).cloned())
        .ok_or_else(|| format!("No server is registered as \"{server}\"."))
}

/// The server's dialect, once logged in to it.
async fn log_in(
    services: &Services,
    server: &str,
    cx: &mut AsyncWindowContext,
) -> Result<(Registration, Dialect), String> {
    let reg = registration(services, server, cx)?;
    let dialect = servers::dialect(&reg.server_type)
        .ok_or_else(|| format!("WDS cannot browse {} servers yet.", reg.server_type))?;
    let (sent, logged_in) = oneshot::channel();
    let servers = services.servers.clone();
    let server = reg.id.clone();
    cx.update(|window, cx| {
        servers.update(cx, |servers, cx| {
            servers.log_in(&server, window, cx, move |_, _| {
                let _ = sent.send(());
            })
        })
    })
    .map_err(closed)?
    .map_err(closed)?;
    logged_in
        .await
        .map_err(|_| "The user did not log in.".to_owned())?;
    Ok((reg, dialect))
}

fn database(input: &Value, reg: &Registration) -> String {
    match text(input, "database") {
        "" => reg.database.clone(),
        database => database.to_owned(),
    }
}

fn folder(dialect: Dialect, kind: &str) -> Result<Folder, String> {
    let kind = kind.trim();
    dialect
        .catalog()
        .folders()
        .iter()
        .copied()
        .find(|folder| {
            folder.label().eq_ignore_ascii_case(kind)
                || folder.singular().eq_ignore_ascii_case(kind)
        })
        .ok_or_else(|| {
            let kinds: Vec<&str> = dialect
                .catalog()
                .folders()
                .iter()
                .map(|f| f.label())
                .collect();
            format!(
                "\"{kind}\" is not a kind here; the kinds are {}.",
                kinds.join(", ")
            )
        })
}

/// Cut to what the model is sent.
fn most(mut text: String) -> String {
    if text.len() > MOST_TEXT {
        let mut end = MOST_TEXT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let total = text.len();
        text.truncate(end);
        text.push_str(&format!("\n… cut here: {total} characters in all."));
    }
    text
}

/// Runs the call, telling what came of it.
pub async fn run(
    name: &str,
    input: Value,
    services: Services,
    cx: &mut AsyncWindowContext,
) -> Result<String, String> {
    match name {
        "list_servers" => {
            let servers = services.registry.read_with(cx, |registry, _| {
                registry
                    .servers()
                    .iter()
                    .map(|reg| {
                        json!({
                            "name": reg.name,
                            "type": reg.server_type,
                            "browsable": servers::dialect(&reg.server_type).is_some(),
                            "host": reg.host,
                            "port": reg.port,
                            "database": reg.database,
                            "login": reg.login,
                            "group": reg.group,
                            "environment": reg.environment,
                        })
                    })
                    .collect::<Vec<_>>()
            });
            Ok(Value::Array(servers).to_string())
        }
        "list_databases" => {
            let server = text(&input, "server");
            let (reg, _) = log_in(&services, server, cx).await?;
            let done = services
                .servers
                .update(cx, |servers, _| servers.databases(&reg.id))
                .map_err(closed)?;
            Ok(done.await?.join("\n"))
        }
        "list_objects" => {
            let server = text(&input, "server");
            let (reg, dialect) = log_in(&services, server, cx).await?;
            let folder = folder(dialect, text(&input, "kind"))?;
            let schema = Some(text(&input, "schema"))
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let database = database(&input, &reg);
            let listed = cx
                .update(|_, cx| {
                    let settings =
                        Settings::new(reg.id.clone(), database, schema, Some(dialect), cx);
                    script_generator::list(
                        &services,
                        &settings,
                        dialect,
                        vec![folder],
                        |_, _, _| {},
                        cx,
                    )
                })
                .map_err(closed)?;
            let lines: Vec<String> = listed
                .await?
                .into_iter()
                .map(|object| match object.table.as_str() {
                    "" => format!("{}\t{}", object.schema, object.name),
                    table => format!("{}\t{}\t(on {table})", object.schema, object.name),
                })
                .collect();
            Ok(match lines.is_empty() {
                true => format!("There are no {}.", folder.label()),
                false => most(lines.join("\n")),
            })
        }
        "object_ddl" => {
            let server = text(&input, "server");
            let (reg, dialect) = log_in(&services, server, cx).await?;
            let database = database(&input, &reg);
            let options = cx
                .update(|_, cx| crate::workspace::script_options(cx.global::<Options>(), dialect))
                .map_err(closed)?;
            let separator = cx
                .update(|_, cx| cx.global::<Options>().separator(dialect))
                .map_err(closed)?;
            let mut scripts = Vec::new();
            for object in input["objects"].as_array().into_iter().flatten() {
                let scripted = Scripted {
                    folder: Some(folder(dialect, text(object, "kind"))?),
                    schema: text(object, "schema").to_owned(),
                    name: text(object, "name").to_owned(),
                    table: text(object, "table").to_owned(),
                };
                let reads = dialect.scripts().reads(&scripted, Verb::Create, &options);
                let done = services
                    .servers
                    .update(cx, |servers, _| {
                        servers.query_all(&reg.id, &database, reads)
                    })
                    .map_err(closed)?;
                let rows = done.await?;
                let statements =
                    dialect
                        .scripts()
                        .script(&scripted, Verb::Create, &rows, &options)?;
                scripts.push(wds_catalog::script(&statements, &separator));
            }
            Ok(most(scripts.join("\n\n")))
        }
        "generate_script" => {
            let server = text(&input, "server");
            let (reg, dialect) = log_in(&services, server, cx).await?;
            let folders = input["kinds"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|kind| folder(dialect, kind.as_str().unwrap_or_default()))
                .collect::<Result<Vec<_>, _>>()?;
            let schema = Some(text(&input, "schema"))
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let database = database(&input, &reg);
            let generated = cx
                .update(|_, cx| {
                    let mut settings = Settings::new(
                        reg.id.clone(),
                        database.clone(),
                        schema.clone(),
                        Some(dialect),
                        cx,
                    );
                    settings.folders = folders;
                    settings.create = input["create"].as_bool().unwrap_or(true);
                    settings.drop = input["drop"].as_bool().unwrap_or(false);
                    script_generator::generate(&services, settings, |_, _| {}, cx)
                })
                .map_err(closed)?;
            let script = generated.await?;
            let mut said = Vec::new();
            if let Some(to) = input["save_to"].as_str().filter(|to| !to.is_empty()) {
                let path = path_of(to);
                std::fs::write(&path, &script)
                    .map_err(|err| format!("{} could not be saved: {err}", path.display()))?;
                said.push(format!(
                    "Saved {} bytes to {}.",
                    script.len(),
                    path.display()
                ));
            }
            if input["open"].as_bool().unwrap_or(false) {
                open_query(&services, &reg, database, &script, cx)?;
                said.push("Opened it in a Query Analyzer.".into());
            }
            Ok(match (said.is_empty(), script.len() <= SHOWN_TOO) {
                (true, _) => most(script),
                (false, true) => format!("{}\n\n{script}", said.join(" ")),
                (false, false) => said.join(" "),
            })
        }
        "run_query" => {
            let server = text(&input, "server");
            let (reg, _) = log_in(&services, server, cx).await?;
            let database = database(&input, &reg);
            let sql = text(&input, "sql").to_owned();
            let rows = input["max_rows"]
                .as_u64()
                .unwrap_or(DEFAULT_ROWS)
                .clamp(1, MOST_ROWS);
            let done = services
                .servers
                .update(cx, |servers, _| {
                    servers.query_table(&reg.id, &database, sql.clone(), Some(rows as usize))
                })
                .map_err(closed)?;
            let table = done.await?;
            let mut results = [StatementResult::Rows(table)];
            wds_service::masking::apply(&reg.in_database(&database), &sql, &mut results);
            let [StatementResult::Rows(table)] = results else {
                return Err("The query returned no rows.".into());
            };
            Ok(most(tab_separated(&table)))
        }
        "execute_sql" => {
            let server = text(&input, "server");
            let (reg, dialect) = log_in(&services, server, cx).await?;
            let database = database(&input, &reg);
            let statements = dialect.statements(text(&input, "sql"));
            let count = statements.len();
            let done = services
                .servers
                .update(cx, |servers, _| {
                    servers.execute_all(&reg.id, &database, statements)
                })
                .map_err(closed)?;
            done.await?;
            Ok(format!("Executed {count} statement(s); committed."))
        }
        "open_query_analyzer" => {
            let server = text(&input, "server");
            let (reg, _) = log_in(&services, server, cx).await?;
            let database = database(&input, &reg);
            open_query(&services, &reg, database, text(&input, "sql"), cx)?;
            Ok("Opened.".into())
        }
        "save_file" => {
            let path = path_of(text(&input, "path"));
            let content = text(&input, "content");
            std::fs::write(&path, content)
                .map_err(|err| format!("{} could not be saved: {err}", path.display()))?;
            Ok(format!(
                "Saved {} bytes to {}.",
                content.len(),
                path.display()
            ))
        }
        "add_masking_rules" => {
            let server = text(&input, "server");
            let reg = registration(&services, server, cx)?;
            let rules: Vec<MaskRule> = input["rules"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|rule| MaskRule {
                    enabled: true,
                    database: text(rule, "database").to_owned(),
                    schema: text(rule, "schema").to_owned(),
                    table: text(rule, "table").to_owned(),
                    column: text(rule, "column").to_owned(),
                    with: text(rule, "with").to_owned(),
                })
                .collect();
            let count = rules.len();
            let mut masking = reg.masking.clone();
            for rule in rules {
                masking.rules.retain(|kept| !kept.same_column(&rule));
                masking.rules.push(rule);
            }
            masking.enabled = true;
            services.registry.update(cx, |registry, cx| {
                let saved = registry.save(Some(server), Registration { masking, ..reg });
                cx.notify();
                saved
            })?;
            Ok(format!(
                "Added {count} rule(s); masking is on for {server}."
            ))
        }
        other => Err(format!("There is no tool \"{other}\".")),
    }
}

fn open_query(
    services: &Services,
    reg: &Registration,
    database: String,
    sql: &str,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    let workspace = services.workspace.clone();
    let opened = cx
        .update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_query(&reg.id, database, None, sql, window, cx)
            })
        })
        .map_err(closed)?
        .map_err(closed)?;
    opened.map(|_| ()).ok_or_else(|| {
        let server = &reg.name;
        format!("{server} has no login name; open it from the Servers panel first.")
    })
}

/// The column names, then a line a row; NULL as NULL.
fn tab_separated(table: &ResultTable) -> String {
    let clean = |value: &str| value.replace(['\t', '\n', '\r'], " ");
    let mut lines = vec![
        table
            .columns
            .iter()
            .map(|column| clean(&column.name))
            .collect::<Vec<_>>()
            .join("\t"),
    ];
    for row in &table.rows {
        lines.push(
            row.iter()
                .map(|value| value.as_deref().map_or("NULL".into(), clean))
                .collect::<Vec<_>>()
                .join("\t"),
        );
    }
    if table.truncated {
        lines.push("… more rows were not read.".into());
    }
    lines.join("\n")
}
