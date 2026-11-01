//! `wds conn`: the connections WDS has registered, each found by its ID.

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::time::Instant;

use clap::{Args, Subcommand};
use serde_json::{Map, Value, json};
use wds_jdbc::{JvmOptions, drivers, jvm};
use wds_servers::registry::{self, ServerRegistry};
use wds_servers::{
    DriverSetting, ENVIRONMENTS, Location, Registration, SERVER_TYPES, ServerType, by_name,
    find_type,
};

use crate::{jdbc_error, parse_property, prompt};

/// What a secret driver property shows instead of its value.
const HIDDEN: &str = "********";
const TYPE_LABEL: &str = "Type (? lists them)";

#[derive(Args)]
pub struct Conn {
    /// Settings folder the connections are in [default: ~/.waterdatastudio]
    #[arg(long, env = "WDS_CONFIG_DIR", global = true)]
    config_dir: Option<PathBuf>,

    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List the connections with their IDs
    #[command(visible_alias = "ls")]
    List {
        /// Only those in this server group or the groups in it
        #[arg(long)]
        group: Option<String>,
        /// As JSON, with all their details
        #[arg(long)]
        json: bool,
    },
    /// Show all of a connection's details
    Show {
        /// The connection's ID, or its first characters
        id: String,
    },
    /// Register a connection; on a terminal, asks for what is not given
    Add(Details),
    /// Change a connection: what is given, or, given nothing, each detail in turn
    Edit {
        /// The connection's ID, or its first characters
        id: String,
        #[command(flatten)]
        details: Details,
    },
    /// Delete a connection
    #[command(visible_alias = "rm", alias = "delete")]
    Del {
        /// The connection's ID, or its first characters
        id: String,
        /// Without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Connect to a connection's server and say what it is
    Test {
        /// The connection's ID, or its first characters
        id: String,
        /// Read the password from standard input's first line [default: the remembered one, WDS_PASSWORD, or asked]
        #[arg(long)]
        password_stdin: bool,
        /// Directory holding the driver jars [default: ./drivers next to the executable]
        #[arg(long, env = "WDS_DRIVERS_DIR")]
        drivers_dir: Option<PathBuf>,
        /// Java installation to host the JVM [default: WDS_JAVA_HOME, ./jre, JAVA_HOME, java on PATH]
        #[arg(long)]
        java_home: Option<PathBuf>,
    },
    /// List the server types
    Types,
}

#[derive(Args)]
struct Details {
    /// Name, unique among the connections
    #[arg(long)]
    name: Option<String>,
    /// Server type, e.g. PostgreSQL or "ms sql" (see `wds conn types`)
    #[arg(long = "type", value_name = "TYPE")]
    server_type: Option<String>,
    /// Host name or address
    #[arg(long)]
    host: Option<String>,
    /// Port; empty for the type's default
    #[arg(long)]
    port: Option<String>,
    /// Database; for SQLite and Derby Embedded, the database file
    #[arg(long)]
    database: Option<String>,
    /// Login name
    #[arg(short, long, visible_alias = "login")]
    user: Option<String>,
    /// Server group, "/" between nested groups; empty for none
    #[arg(long)]
    group: Option<String>,
    /// Production, Development, Test or Staging
    #[arg(long)]
    environment: Option<String>,
    /// JDBC URL to connect with instead of the one made from host, port and database; empty for that one
    #[arg(long)]
    url: Option<String>,
    /// Generic JDBC: the driver's class
    #[arg(long)]
    driver_class: Option<String>,
    /// Generic JDBC: a driver jar, repeatable; a path, or a name in the drivers folder
    #[arg(long = "jar", value_name = "JAR")]
    jars: Vec<String>,
    /// Driver property, repeatable: -P ssl=true; an empty value removes it
    #[arg(short = 'P', long = "property", value_name = "KEY=VALUE", value_parser = parse_property)]
    properties: Vec<(String, String)>,
    /// Keep the password in the connection file, encrypted [asked for, or WDS_PASSWORD]
    #[arg(long, conflicts_with = "forget_password")]
    remember_password: bool,
    /// Keep the password read from standard input's first line
    #[arg(long, conflicts_with = "forget_password")]
    password_stdin: bool,
    /// Keep no password in the connection file
    #[arg(long)]
    forget_password: bool,
}

impl Details {
    fn is_empty(&self) -> bool {
        let texts = [
            &self.name,
            &self.server_type,
            &self.host,
            &self.port,
            &self.database,
            &self.user,
            &self.group,
            &self.environment,
            &self.url,
            &self.driver_class,
        ];
        texts.iter().all(|text| text.is_none())
            && self.properties.is_empty()
            && self.jars.is_empty()
            && !self.remember_password
            && !self.password_stdin
            && !self.forget_password
    }

    fn remember(&self) -> bool {
        self.remember_password || self.password_stdin
    }

    /// Sets what is given on `reg`, the type first.
    fn apply(&self, reg: &mut Registration, registry: &ServerRegistry) -> Result<(), String> {
        if let Some(text) = &self.server_type {
            let ty = find_type(text)?;
            if ty.name != reg.server_type {
                reg.set_type(ty);
            }
        }
        let set = |field: &mut String, value: &Option<String>| {
            if let Some(value) = value {
                *field = value.trim().to_owned();
            }
        };
        set(&mut reg.name, &self.name);
        set(&mut reg.host, &self.host);
        set(&mut reg.database, &self.database);
        set(&mut reg.login, &self.user);
        set(&mut reg.url, &self.url);
        set(&mut reg.driver_class, &self.driver_class);
        if !self.jars.is_empty() {
            reg.driver_jars = self.jars.iter().map(|jar| jar.trim().to_owned()).collect();
        }
        if let Some(port) = &self.port {
            reg.port = port_of(port)?;
        }
        if let Some(group) = &self.group {
            reg.group = registry::group_path(registry, group)?;
        }
        if let Some(environment) = &self.environment {
            reg.environment = environment_of(environment)?;
        }
        for (name, value) in &self.properties {
            let name = name.trim();
            if value.is_empty() {
                reg.properties.retain(|p| p.name != name);
            } else if let Some(property) = reg.properties.iter_mut().find(|p| p.name == name) {
                property.value = value.clone();
            } else {
                reg.properties.push(DriverSetting {
                    name: name.to_owned(),
                    value: value.clone(),
                });
            }
        }
        Ok(())
    }
}

pub fn run(conn: Conn) -> Result<(), String> {
    let config = conn.config_dir.unwrap_or_else(registry::config_dir);
    let load = || {
        let registry = ServerRegistry::load_from(&config).map_err(|e| {
            format!(
                "Could not read the connections in {}: {e}",
                config.display()
            )
        })?;
        for problem in registry.problems() {
            eprintln!("warning: skipped {problem}");
        }
        Ok::<_, String>(registry)
    };
    match conn.action {
        Action::List { group, json } => list(&load()?, group.as_deref(), json),
        Action::Show { id } => {
            show(load()?.find_id(&id)?);
            Ok(())
        }
        Action::Add(details) => add(&mut load()?, details),
        Action::Edit { id, details } => edit(&mut load()?, &id, details),
        Action::Del { id, yes } => del(&mut load()?, &id, yes),
        Action::Test {
            id,
            password_stdin,
            drivers_dir,
            java_home,
        } => test(&load()?, &id, password_stdin, drivers_dir, java_home),
        Action::Types => {
            types();
            Ok(())
        }
    }
}

fn list(registry: &ServerRegistry, group: Option<&str>, json: bool) -> Result<(), String> {
    let group = group.map(|g| g.trim_matches('/').to_lowercase());
    let mut servers: Vec<&Registration> = registry
        .servers()
        .iter()
        .filter(|reg| {
            group.as_ref().is_none_or(|group| {
                let own = reg.group.to_lowercase();
                own == *group || own.starts_with(&format!("{group}/"))
            })
        })
        .collect();
    servers.sort_by_key(|reg| (reg.group.to_lowercase(), reg.name.to_lowercase()));
    if json {
        let all: Vec<Value> = servers.iter().map(|reg| json_of(reg)).collect();
        println!("{}", serde_json::to_string_pretty(&all).unwrap_or_default());
        return Ok(());
    }
    if servers.is_empty() {
        eprintln!("No connections.");
        return Ok(());
    }
    let rows: Vec<[String; 7]> = servers
        .iter()
        .map(|reg| {
            let server = match (
                by_name(&reg.server_type).map(|t| t.location),
                reg.port_or_default(),
            ) {
                (Some(Location::File), _) => String::new(),
                (Some(Location::Url), _) => reg.url.clone(),
                (_, Some(port)) => format!("{}:{port}", reg.host),
                (_, None) => reg.host.clone(),
            };
            [
                reg.id.as_str().to_owned(),
                reg.name.clone(),
                reg.server_type.clone(),
                server,
                reg.database.clone(),
                reg.login.clone(),
                reg.group.clone(),
            ]
        })
        .collect();
    let header = ["ID", "NAME", "TYPE", "SERVER", "DATABASE", "LOGIN", "GROUP"].map(String::from);
    print_columns(&header, &rows);
    Ok(())
}

fn print_columns<const N: usize>(header: &[String; N], rows: &[[String; N]]) {
    let mut widths = header.clone().map(|h| h.chars().count());
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    for row in std::iter::once(header).chain(rows) {
        let cells: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        println!("{}", cells.join("  ").trim_end());
    }
}

fn json_of(reg: &Registration) -> Value {
    let properties: Map<String, Value> = reg
        .properties
        .iter()
        .map(|p| (p.name.clone(), Value::String(shown_value(p))))
        .collect();
    json!({
        "id": reg.id,
        "name": reg.name,
        "type": reg.server_type,
        "environment": reg.environment,
        "group": reg.group,
        "host": reg.host,
        "port": reg.port_or_default(),
        "database": reg.database,
        "login": reg.login,
        "remember_password": reg.remember_password,
        "url": reg.url,
        "jdbc_url": reg.jdbc_url(),
        "properties": properties,
    })
}

fn shown_value(property: &DriverSetting) -> String {
    match property.is_secret() && !property.value.is_empty() {
        true => HIDDEN.into(),
        false => property.value.clone(),
    }
}

fn show(reg: &Registration) {
    let location = by_name(&reg.server_type).map(|t| t.location);
    let mut rows = vec![
        ("ID", reg.id.as_str().to_owned()),
        ("Name", reg.name.clone()),
        ("Type", reg.server_type.clone()),
        ("Environment", reg.environment.clone()),
        ("Group", reg.group.clone()),
    ];
    match location {
        Some(Location::File) => rows.push(("Database file", reg.database.clone())),
        Some(Location::Url) => rows.extend([
            ("URL", reg.url.clone()),
            ("Driver class", reg.driver_class.clone()),
            ("Driver jars", reg.driver_jars.join(", ")),
        ]),
        _ => rows.extend([
            ("Host", reg.host.clone()),
            (
                "Port",
                reg.port_or_default()
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
            ),
            ("Database", reg.database.clone()),
        ]),
    }
    if has_login(reg) {
        rows.push(("Login", reg.login.clone()));
        let remembered = match ServerRegistry::password(reg) {
            Some(_) => "remembered",
            None => "not remembered",
        };
        rows.push(("Password", remembered.into()));
    }
    let url = reg.jdbc_url().unwrap_or_default();
    rows.push(match reg.url.is_empty() {
        true => ("URL", url),
        false => ("URL", format!("{url} (its own)")),
    });
    for (ix, property) in reg.properties.iter().enumerate() {
        let label = if ix == 0 { "Properties" } else { "" };
        rows.push((
            label,
            format!("{}={}", property.name, shown_value(property)),
        ));
    }
    if !reg.masking.is_empty() {
        let state = if reg.masking.enabled { "on" } else { "off" };
        rows.push((
            "Data masking",
            format!("{state}, {} rule(s)", reg.masking.rules.len()),
        ));
    }
    if !reg.imported_from.is_empty() {
        rows.push(("Imported from", reg.imported_from.clone()));
    }
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    for (label, value) in rows {
        println!("{label:<width$}  {value}");
    }
}

fn add(registry: &mut ServerRegistry, details: Details) -> Result<(), String> {
    let interactive = prompt::interactive();
    let asking = interactive && details.is_empty();
    if asking {
        eprintln!("Enter keeps the value in brackets; - clears it.");
    }
    let name = match &details.name {
        Some(name) => name.trim().to_owned(),
        None if interactive => prompt::checked("Name", "", |name| new_name(registry, name, None))?,
        None => return Err(needed("--name")),
    };
    let ty = match &details.server_type {
        Some(text) => find_type(text)?,
        None if interactive => prompt::checked(TYPE_LABEL, "", type_answer)?,
        None => return Err(needed("--type")),
    };
    let mut reg = Registration {
        name,
        ..Registration::of_type(ty.name)
    };
    details.apply(&mut reg, registry)?;
    if asking {
        ask_details(&mut reg, registry)?;
    } else if reg.url.is_empty() {
        let (missing, label, flag) = match ty.location {
            Location::Network { .. } => (reg.host.is_empty(), "Host", "--host"),
            Location::File => (reg.database.is_empty(), "Database file", "--database"),
            Location::Url => (true, "JDBC URL", "--url"),
        };
        let answer = match missing {
            false => None,
            true if interactive => Some(prompt::checked(label, "", required)?),
            true => return Err(needed(&format!("{flag} or --url"))),
        };
        match (answer, ty.location) {
            (Some(host), Location::Network { .. }) => reg.host = host,
            (Some(file), Location::File) => reg.database = file,
            (Some(url), Location::Url) => reg.url = url,
            _ => {}
        }
    }
    let remember = details.remember()
        || (asking && has_login(&reg) && prompt::yes("Remember the password?", false)?);
    if remember {
        reg.remember_password = true;
        reg.password = password(details.password_stdin, "Password")?.ok_or_else(no_password)?;
    }
    new_name(registry, &reg.name, None)?;
    registry.save(None, reg.clone())?;
    let id = registry
        .find(&reg.name)
        .map(|saved| saved.id.as_str().to_owned())
        .unwrap_or_default();
    eprintln!("Added \"{}\".", reg.name);
    println!("{id}");
    Ok(())
}

fn edit(registry: &mut ServerRegistry, id: &str, details: Details) -> Result<(), String> {
    let old = registry.find_id(id)?.clone();
    let mut reg = old.clone();
    if details.is_empty() {
        if !prompt::interactive() {
            return Err(
                "Give what to change, e.g. --host or --database (see `wds conn edit --help`)."
                    .into(),
            );
        }
        eprintln!(
            "Editing \"{}\" ({}). Enter keeps the value in brackets; - clears it.",
            old.name,
            old.id.as_str()
        );
        reg.name = prompt::checked("Name", &old.name, |name| {
            new_name(registry, name, Some(&old.name))
        })?;
        let ty = prompt::checked(TYPE_LABEL, &old.server_type, type_answer)?;
        if ty.name != reg.server_type {
            reg.set_type(ty);
        }
        ask_details(&mut reg, registry)?;
        if has_login(&reg) {
            if prompt::yes("Remember the password?", old.remember_password)? {
                let kept = ServerRegistry::password(&old);
                let label = match kept {
                    Some(_) => "Password (Enter keeps the remembered one)",
                    None => "Password",
                };
                let typed = password(false, label)?.unwrap_or_default();
                reg.remember_password = true;
                reg.password = match kept {
                    Some(kept) if typed.is_empty() => kept,
                    _ => typed,
                };
            } else {
                forget(&mut reg);
            }
        }
    } else {
        details.apply(&mut reg, registry)?;
        if details.forget_password {
            forget(&mut reg);
        }
        if details.remember() {
            reg.remember_password = true;
            reg.password = password(details.password_stdin, "Password")?.ok_or_else(no_password)?;
        }
    }
    if reg == old {
        eprintln!("Nothing changed.");
        return Ok(());
    }
    let name = new_name(registry, &reg.name, Some(&old.name))?;
    registry.save(Some(&old.name), reg)?;
    eprintln!("Saved \"{name}\".");
    Ok(())
}

fn del(registry: &mut ServerRegistry, id: &str, yes: bool) -> Result<(), String> {
    let reg = registry.find_id(id)?.clone();
    if !yes {
        if !prompt::interactive() {
            return Err("Add --yes to delete it without being asked.".into());
        }
        if !prompt::yes(
            &format!("Delete \"{}\" ({})?", reg.name, reg.id.as_str()),
            false,
        )? {
            eprintln!("Not deleted.");
            return Ok(());
        }
    }
    registry.remove(&reg.name)?;
    eprintln!("Deleted \"{}\".", reg.name);
    Ok(())
}

fn test(
    registry: &ServerRegistry,
    id: &str,
    password_stdin: bool,
    drivers_dir: Option<PathBuf>,
    java_home: Option<PathBuf>,
) -> Result<(), String> {
    let mut reg = registry.find_id(id)?.clone();
    reg.password = match ServerRegistry::password(&reg) {
        Some(remembered) if !password_stdin => remembered,
        _ if !password_stdin && (!has_login(&reg) || reg.login.is_empty()) => String::new(),
        _ => password(password_stdin, &format!("Password for {}", reg.login))?.unwrap_or_default(),
    };
    let options = reg.open_options(drivers_dir.unwrap_or_else(drivers::default_drivers_dir))?;
    let java_home = jvm::find_java_home(java_home.as_deref()).map_err(jdbc_error)?;
    jvm::start(&JvmOptions {
        java_home: Some(java_home),
        ..Default::default()
    })
    .map_err(jdbc_error)?;
    let started = Instant::now();
    let conn = wds_jdbc::connect(&options).map_err(jdbc_error)?;
    let info = conn.server_info().map_err(jdbc_error)?;
    println!(
        "Connected to \"{}\" in {:.2} s.",
        reg.name,
        started.elapsed().as_secs_f64()
    );
    println!("Server:  {} {}", info.product_name, info.product_version);
    println!("Driver:  {} {}", info.driver_name, info.driver_version);
    Ok(())
}

fn types() {
    let rows: Vec<[String; 2]> = SERVER_TYPES
        .iter()
        .map(|ty| {
            let port = match ty.location {
                Location::Network { default_port } => default_port.to_string(),
                Location::File => "file".into(),
                Location::Url => "URL".into(),
            };
            [ty.name.to_owned(), port]
        })
        .collect();
    print_columns(&["TYPE".into(), "PORT".into()], &rows);
}

/// Asks for where the server is, the login and the group.
fn ask_details(reg: &mut Registration, registry: &ServerRegistry) -> Result<(), String> {
    match by_name(&reg.server_type).map(|t| t.location) {
        Some(Location::File) => {
            reg.database = prompt::checked("Database file", &reg.database, required)?;
        }
        Some(Location::Url) => {
            reg.url = prompt::checked("JDBC URL", &reg.url, required)?;
            reg.driver_class = prompt::text("Driver class", &reg.driver_class)?;
        }
        _ => {
            let host = if reg.host.is_empty() {
                "localhost"
            } else {
                &reg.host
            };
            reg.host = prompt::text("Host", host)?;
            let shown = reg
                .port_or_default()
                .map(|p| p.to_string())
                .unwrap_or_default();
            let port =
                prompt::checked("Port", &shown, |port| Ok((port.to_owned(), port_of(port)?)))?;
            if port.0 != shown {
                reg.port = port.1;
            }
            reg.database = prompt::text("Database", &reg.database)?;
        }
    }
    if has_login(reg) {
        reg.login = prompt::text("Login", &reg.login)?;
    }
    reg.group = prompt::checked("Group", &reg.group, |group| {
        registry::group_path(registry, group)
    })?;
    Ok(())
}

/// The password from standard input, WDS_PASSWORD or the terminal.
fn password(from_stdin: bool, label: &str) -> Result<Option<String>, String> {
    if from_stdin {
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("Could not read the password: {e}"))?;
        return Ok(Some(line.trim_end_matches(['\r', '\n']).to_owned()));
    }
    if let Ok(password) = std::env::var("WDS_PASSWORD") {
        return Ok(Some(password));
    }
    if prompt::interactive() {
        return prompt::hidden(label).map(Some);
    }
    Ok(None)
}

fn no_password() -> String {
    "Give the password to remember: --password-stdin, or WDS_PASSWORD.".into()
}

fn forget(reg: &mut Registration) {
    reg.remember_password = false;
    reg.password.clear();
}

fn has_login(reg: &Registration) -> bool {
    by_name(&reg.server_type).is_none_or(|ty| ty.auths.iter().any(|auth| auth.login))
}

fn new_name(
    registry: &ServerRegistry,
    name: &str,
    editing: Option<&str>,
) -> Result<String, String> {
    let name = required(name)?;
    match registry.find(&name) {
        Some(other) if Some(other.name.as_str()) != editing => Err(format!(
            "\"{name}\" is the name of another connection ({}).",
            other.id.as_str()
        )),
        _ => Ok(name),
    }
}

fn type_answer(text: &str) -> Result<&'static ServerType, String> {
    match text.trim() {
        "?" => find_type(""),
        text => find_type(text),
    }
}

fn required(text: &str) -> Result<String, String> {
    match text.trim() {
        "" => Err("It cannot be empty.".into()),
        text => Ok(text.to_owned()),
    }
}

fn port_of(text: &str) -> Result<Option<u16>, String> {
    match text.trim() {
        "" => Ok(None),
        port => port
            .parse()
            .map(Some)
            .map_err(|_| format!("\"{port}\" is not a port number.")),
    }
}

fn environment_of(text: &str) -> Result<String, String> {
    ENVIRONMENTS
        .iter()
        .find(|e| e.eq_ignore_ascii_case(text.trim()))
        .map(|e| (*e).to_owned())
        .ok_or_else(|| format!("The environment is one of: {}.", ENVIRONMENTS.join(", ")))
}

fn needed(flag: &str) -> String {
    format!("Give {flag}, or run it on a terminal to be asked.")
}
