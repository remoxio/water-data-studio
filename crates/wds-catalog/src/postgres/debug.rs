//! The PostgreSQL debugger: pldebugger's pldbgapi, as pgAdmin's. The run's
//! connection marks the routine with `pldbg_oid_debug` and calls it; at its
//! first statement it waits, telling its backend in a PLDBGBREAK notice, and
//! the controlling connection attaches there. Each step or continue waits
//! for the next pause. No restart is needed: a superuser's run loads the
//! plugin itself, other logins need it in `session_preload_libraries`.

use std::collections::BTreeSet;

use super::Postgres;
use super::ddl::ident;
use crate::debugger::{Debugger, Follow, Parameter, Program, Requirement, Resume, State};
use crate::scripts::Reads;
use crate::tree::text;
use crate::{Folder, Row};

const STOPPED: &str = "canceling statement due to user request";

/// What the target's notice starts with.
const ANNOUNCED: &str = "PLDBGBREAK:";

/// The attached session, kept in a setting of the controlling connection.
const HANDLE: &str = "pg_catalog.current_setting('wds.debug')::int";

/// One row: (oid, source, language, kind, how many inputs have defaults,
/// result, arguments, name). Takes the schema and the name with its
/// arguments, as the tree lists it.
const ROUTINE: &str = "\
select p.oid, p.prosrc, l.lanname, p.prokind, p.pronargdefaults,
  coalesce(pg_catalog.pg_get_function_result(p.oid), ''),
  pg_catalog.pg_get_function_arguments(p.oid), p.proname
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
join pg_catalog.pg_language l on l.oid = p.prolang
where n.nspname = ? and p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' = ?";

/// (mode, name, type) of each argument, in order.
const ARGUMENTS: &str = "\
select coalesce(a.mode::text, 'i'), coalesce(a.name, ''), pg_catalog.format_type(a.type, null)
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
cross join lateral rows from (
  pg_catalog.unnest(coalesce(p.proallargtypes, p.proargtypes::pg_catalog.oid[])),
  pg_catalog.unnest(p.proargmodes), pg_catalog.unnest(p.proargnames))
  with ordinality as a(type, mode, name, ord)
where n.nspname = ? and p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' = ?
order by a.ord";

/// The triggers that run the routine: (table, `tgtype`, the columns an
/// INSERT can give). Takes the schema and the name with its arguments.
const TRIGGERS: &str = "\
select pg_catalog.quote_ident(tn.nspname) || '.' || pg_catalog.quote_ident(c.relname), t.tgtype::int,
  (select string_agg(pg_catalog.quote_ident(a.attname), ', ' order by a.attnum)
   from pg_catalog.pg_attribute a where a.attrelid = c.oid and a.attnum > 0
   and not a.attisdropped and a.attidentity <> 'a' and a.attgenerated = '')
from pg_catalog.pg_trigger t
join pg_catalog.pg_class c on c.oid = t.tgrelid
join pg_catalog.pg_namespace tn on tn.oid = c.relnamespace
join pg_catalog.pg_proc p on p.oid = t.tgfoid
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
where not t.tgisinternal
and n.nspname = ? and p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' = ?
order by t.tgname";

/// The event triggers that run the routine: (event). Takes the schema and
/// the name with its arguments.
const EVENT_TRIGGERS: &str = "\
select e.evtevent
from pg_catalog.pg_event_trigger e
join pg_catalog.pg_proc p on p.oid = e.evtfoid
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
where n.nspname = ? and p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')' = ?
order by e.evtname";

/// One row: whether pldebugger is installed on the server, created in the
/// database, the login a superuser, the plugin preloaded somewhere (settings
/// a login may not see are left out of `pg_settings`); the
/// version number and text, the database, the login, its
/// `session_preload_libraries`, the schema of pldbgapi, which cloud's
/// settings the server has, and whether the login sees what it preloads.
const READINESS: &str = "\
select exists (select from pg_catalog.pg_available_extensions where name = 'pldbgapi'),
  exists (select from pg_catalog.pg_extension where extname = 'pldbgapi'),
  coalesce((select rolsuper from pg_catalog.pg_roles where rolname = current_user), false),
  concat_ws(',', (select string_agg(setting, ',') from pg_catalog.pg_settings
      where name in ('shared_preload_libraries', 'session_preload_libraries', 'local_preload_libraries')),
    (select string_agg(pg_catalog.array_to_string(s.setconfig, ','), ',')
     from pg_catalog.pg_db_role_setting s
     where s.setrole in (0, (select oid from pg_catalog.pg_roles where rolname = current_user))
     and s.setdatabase in (0, (select oid from pg_catalog.pg_database where datname = current_database())))),
  current_setting('server_version_num'), pg_catalog.version(), current_database(), current_user,
  coalesce((select setting from pg_catalog.pg_settings where name = 'session_preload_libraries'), ''),
  coalesce((select pg_catalog.quote_ident(n.nspname) from pg_catalog.pg_extension e
    join pg_catalog.pg_namespace n on n.oid = e.extnamespace where e.extname = 'pldbgapi'), ''),
  coalesce((select string_agg(distinct split_part(name, '.', 1), ',') from pg_catalog.pg_settings
    where name like 'rds.%' or name like 'azure.%' or name like 'cloudsql.%'), ''),
  exists (select from pg_catalog.pg_settings where name = 'shared_preload_libraries')";

impl Debugger for Postgres {
    fn debugs(&self, folder: Folder) -> bool {
        matches!(folder, Folder::Procedures | Folder::Functions)
    }

    fn follow(&self) -> Follow {
        Follow::Attached
    }

    fn reads(&self, schema: &str, name: &str) -> Reads {
        let pair = vec![schema.to_owned(), name.to_owned()];
        vec![
            (ROUTINE, pair.clone()),
            (ARGUMENTS, pair.clone()),
            (READINESS, Vec::new()),
            (TRIGGERS, pair.clone()),
            (EVENT_TRIGGERS, pair),
        ]
    }

    fn requirements(&self, rows: &[Vec<Row>]) -> Vec<Requirement> {
        let Some(row) = rows.get(2).and_then(|rows| rows.first()) else {
            return Vec::new();
        };
        let yes = |ix| text(row, ix) == "t";
        let (available, created, superuser) = (yes(0), yes(1), yes(2));
        let preloaded = text(row, 3).contains("plugin_debugger");
        let major = text(row, 4).parse::<u32>().map_or(0, |n| n / 10_000);
        let (database, login) = (text(row, 6), text(row, 7));

        let package = if available {
            Requirement::met("The pldebugger package on the server", "It is installed.")
        } else {
            install(major, &text(row, 5), &text(row, 10))
        };
        let extension = format!("Enabled in database {database}");
        let extension = match (created, superuser) {
            (true, _) => Requirement::met(&extension, "pldbgapi is created."),
            (false, true) => Requirement {
                fix: available.then(|| "CREATE EXTENSION pldbgapi".into()),
                ..Requirement::missing(
                    &extension,
                    if available {
                        "Enable it here."
                    } else {
                        "Once the package is installed, it can be enabled here."
                    },
                )
            },
            (false, false) => Requirement {
                copy: Some("CREATE EXTENSION pldbgapi;".into()),
                ..Requirement::missing(&extension, "An administrator enables it in this database:")
            },
        };
        const LOADED: &str = "Loaded for the debug session";
        let loaded = if superuser {
            Requirement::met(
                LOADED,
                "WDS loads it into its session; no restart is needed.",
            )
        } else if preloaded {
            Requirement::met(LOADED, "The server loads it.")
        } else {
            let preload = Requirement {
                copy: Some(preload(&login, &text(row, 8))),
                ..Requirement::missing(
                    LOADED,
                    "An administrator loads it for your login; no restart is needed:",
                )
            };
            // What the server preloads is hidden from this login: maybe it.
            let hidden = text(row, 11) != "t";
            Requirement {
                met: hidden,
                ..preload
            }
        };
        vec![package, extension, loaded]
    }

    fn program(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        id: &str,
    ) -> Result<Program, String> {
        let row = rows
            .first()
            .and_then(|rows| rows.first())
            .ok_or_else(|| format!("{schema}.{name} is not there."))?;
        let (oid, body, language) = (text(row, 0), text(row, 1), text(row, 2));
        if language != "plpgsql" {
            return Err(format!(
                "Only PL/pgSQL can be debugged; {schema}.{name} is in {language}."
            ));
        }
        let procedure = text(row, 3) == "p";
        let defaults: usize = text(row, 4).parse().unwrap_or(0);
        let arguments = rows.get(1).map(Vec::as_slice).unwrap_or_default();
        let input = |mode: &str| matches!(mode, "i" | "b" | "v");
        let inputs = arguments.iter().filter(|row| input(&text(row, 0))).count();
        let mut seen = 0;
        let mut parameters = Vec::new();
        for (ix, argument) in arguments.iter().enumerate() {
            let (mode, data_type) = (text(argument, 0), text(argument, 2));
            // A function returns its OUT arguments; a procedure takes them as NULL.
            if !(input(&mode) || mode == "o" && procedure) {
                continue;
            }
            if input(&mode) {
                seen += 1;
            }
            parameters.push(Parameter {
                name: match text(argument, 1) {
                    unnamed if unnamed.is_empty() => format!("${}", ix + 1),
                    named => named,
                },
                data_type: if mode == "v" {
                    format!("VARIADIC {data_type}")
                } else {
                    data_type
                },
                output: matches!(mode.as_str(), "o" | "b"),
                has_default: input(&mode) && seen + defaults > inputs,
                table: false,
            });
        }
        let ready = rows.get(2).and_then(|rows| rows.first());
        let api = match ready.map(|row| text(row, 9)) {
            Some(schema) if !schema.is_empty() => format!("{schema}."),
            _ => String::new(),
        };
        let mut setup = Vec::new();
        if ready.is_some_and(|row| text(row, 2) == "t") {
            setup.push("load 'plugin_debugger'".to_owned());
        }
        setup.push(format!("select {api}pldbg_oid_debug({oid})"));
        let routine = format!("{}.{}", ident(schema), ident(&text(row, 7)));
        let tag = (0..)
            .map(|n| {
                if n == 0 {
                    "$$".to_owned()
                } else {
                    format!("$wds{n}$")
                }
            })
            .find(|tag| !body.contains(tag.as_str()))
            .expect("some tag is free");
        // The body's first line goes on the header's, so lines count as the server's.
        let header = if procedure {
            format!(
                "CREATE OR REPLACE PROCEDURE {routine}({}) LANGUAGE plpgsql AS {tag}",
                text(row, 6)
            )
        } else {
            format!(
                "CREATE OR REPLACE FUNCTION {routine}({}) RETURNS {} LANGUAGE plpgsql AS {tag}",
                text(row, 6),
                text(row, 5)
            )
        };
        let result = text(row, 5);
        let fires = match result.as_str() {
            "trigger" => Some(fires(
                &routine,
                rows.get(3).map(Vec::as_slice).unwrap_or_default(),
            )),
            "event_trigger" => Some(fires_event(
                &routine,
                rows.get(4).map(Vec::as_slice).unwrap_or_default(),
            )),
            _ => None,
        };
        Ok(Program {
            source: format!("{header}{body}{tag}"),
            parameters,
            stops: stops(&body),
            setup,
            cleanup: Vec::new(),
            copy: routine,
            id: id.to_owned(),
            object: oid,
            api,
            fires,
        })
    }

    fn call(&self, program: &Program, values: &[Option<String>], rollback: bool) -> Vec<String> {
        let around = |call: String| {
            if rollback {
                vec!["begin".into(), call, "rollback".into()]
            } else {
                vec![call]
            }
        };
        if program.fires.is_some() {
            let statement = values.first().cloned().flatten().unwrap_or_default();
            return around(statement.trim().trim_end_matches(';').to_owned());
        }
        let given: Vec<Option<&str>> = values
            .iter()
            .map(|value| value.as_deref().map(str::trim).filter(|v| !v.is_empty()))
            .collect();
        // Trailing ones with defaults are left out, so they get them.
        let needed = program
            .parameters
            .iter()
            .zip(&given)
            .rposition(|(parameter, value)| value.is_some() || !parameter.has_default)
            .map_or(0, |ix| ix + 1);
        let arguments: Vec<String> = program
            .parameters
            .iter()
            .zip(&given)
            .take(needed)
            .map(|(parameter, value)| {
                let value = value.unwrap_or("NULL");
                if parameter.data_type.starts_with("VARIADIC ") {
                    format!("VARIADIC {value}")
                } else {
                    value.to_owned()
                }
            })
            .collect();
        let call = if program.source.starts_with("CREATE OR REPLACE PROCEDURE") {
            format!("call {}({})", program.copy, arguments.join(", "))
        } else {
            format!("select * from {}({})", program.copy, arguments.join(", "))
        };
        around(call)
    }

    fn state(&self, program: &Program) -> String {
        let api = &program.api;
        format!(
            "select f.linenumber, v.name, v.value from {api}pldbg_get_stack({HANDLE}) f \
             left join {api}pldbg_get_variables({HANDLE}) v on true where f.level = 0"
        )
    }

    fn parse_state(&self, rows: &[Row]) -> Option<State> {
        let line = text(rows.first()?, 0).parse().ok()?;
        let variables = rows
            .iter()
            .filter(|row| row.get(1).is_some_and(Option::is_some))
            // pldebugger tells NULL as the text "NULL".
            .map(|row| {
                let value = row.get(2).cloned().flatten().filter(|v| v != "NULL");
                (text(row, 1), value)
            })
            // A trigger's TG_ variables are worked out only when used, and
            // read NULL before: they would mislead.
            .filter(|(name, value)| !(name.starts_with("tg_") && value.is_none()))
            .collect();
        Some(State {
            arrived: 0,
            line,
            paused: true,
            variables,
        })
    }

    fn resume(&self, program: &Program, how: Resume, _: u64, _: &[usize]) -> String {
        let api = &program.api;
        match how {
            Resume::Step => format!("select * from {api}pldbg_step_over({HANDLE})"),
            Resume::Continue => format!("select * from {api}pldbg_continue({HANDLE})"),
            Resume::Stop => format!("select {api}pldbg_abort_target({HANDLE})"),
        }
    }

    fn breakpoints(&self, _: &Program, _: &[usize]) -> String {
        String::new()
    }

    fn stopped(&self) -> &'static str {
        STOPPED
    }

    fn announced(&self, message: &str) -> Option<String> {
        let key = message.trim().strip_prefix(ANNOUNCED)?;
        key.chars()
            .all(|c| c.is_ascii_digit())
            .then(|| key.to_owned())
    }

    fn attach(&self, program: &Program, key: &str) -> Vec<String> {
        let api = &program.api;
        vec![
            format!(
                "select pg_catalog.set_config('wds.debug', {api}pldbg_attach_to_port({key})::text, false)"
            ),
            format!("select * from {api}pldbg_wait_for_breakpoint({HANDLE})"),
        ]
    }

    fn breakpoint(&self, program: &Program, line: usize, on: bool) -> String {
        let how = if on { "set" } else { "drop" };
        format!(
            "select {}pldbg_{how}_breakpoint({HANDLE}, {}, {line})",
            program.api, program.object
        )
    }

    fn identify(&self) -> Option<&'static str> {
        Some("select pg_catalog.pg_backend_pid()")
    }

    fn unreached(&self, program: &Program, login: &str) -> String {
        if program.fires.is_some() {
            return "The run did not stop: the statement did not fire the trigger.".into();
        }
        if program.setup.iter().any(|sql| sql.starts_with("load ")) {
            return "The run did not stop: the routine did not run, as a STRICT one does \
                    not when an argument is NULL."
                .into();
        }
        format!(
            "The run did not stop: the server does not load plugin_debugger for this login. \
             An administrator loads it, with no restart: {}",
            preload(login, "")
        )
    }

    fn cancel(&self, who: &str) -> String {
        let pid: String = who.chars().filter(char::is_ascii_digit).collect();
        format!("select pg_catalog.pg_cancel_backend({pid})")
    }
}

/// A statement that fires the first of the trigger rows (table, `tgtype`,
/// columns), to fill in.
fn fires(routine: &str, triggers: &[Row]) -> String {
    let Some(trigger) = triggers.first() else {
        return format!(
            "-- No trigger runs {routine} yet: create one, then a statement that fires it here."
        );
    };
    let (table, columns) = (text(trigger, 0), text(trigger, 2));
    let kind: u32 = text(trigger, 1).parse().unwrap_or(0);
    let first = columns.split(", ").next().unwrap_or_default();
    // pg_trigger.tgtype: 4 INSERT, 8 DELETE, 16 UPDATE, 32 TRUNCATE.
    if kind & 4 != 0 {
        let values: Vec<String> = columns
            .split(", ")
            .map(|column| format!("<{}>", column.trim_matches('"')))
            .collect();
        format!(
            "insert into {table} ({columns})\nvalues ({})",
            values.join(", ")
        )
    } else if kind & 16 != 0 {
        format!("update {table} set {first} = {first}\nwhere <condition>")
    } else if kind & 8 != 0 {
        format!("delete from {table}\nwhere <condition>")
    } else {
        format!("truncate {table}")
    }
}

/// A statement that fires the first of the event trigger rows (event).
fn fires_event(routine: &str, triggers: &[Row]) -> String {
    match triggers.first().map(|row| text(row, 0)).as_deref() {
        None => format!(
            "-- No event trigger runs {routine} yet: create one, then a statement that fires it here."
        ),
        Some("sql_drop") => "drop table <table>".into(),
        Some("table_rewrite") => "alter table <table> alter column <column> type <type>".into(),
        Some(_) => "create table wds_fires_it (id int)".into(),
    }
}

/// What has the server load the plugin for `login`, with what it loads.
fn preload(login: &str, libraries: &str) -> String {
    let libraries = match libraries.trim() {
        "" => "plugin_debugger".to_owned(),
        others => format!("{others}, plugin_debugger"),
    };
    format!(
        "ALTER ROLE {} SET session_preload_libraries = '{}';",
        ident(login),
        libraries.replace('\'', "''")
    )
}

impl Requirement {
    fn met(title: &str, help: &str) -> Self {
        Self {
            title: title.into(),
            met: true,
            help: help.into(),
            copy: None,
            fix: None,
        }
    }

    fn missing(title: &str, help: &str) -> Self {
        Self {
            met: false,
            ..Self::met(title, help)
        }
    }
}

/// How to install pldebugger, by the server's system as `version()` tells
/// it, or why it cannot be.
fn install(major: u32, version: &str, clouds: &str) -> Requirement {
    const TITLE: &str = "The pldebugger package on the server";
    let cloud = [
        ("rds", "Amazon RDS and Aurora"),
        ("azure", "Azure Database for PostgreSQL"),
        ("cloudsql", "Google Cloud SQL"),
    ]
    .into_iter()
    .find(|(prefix, _)| clouds.split(',').any(|c| c == *prefix));
    if let Some((_, cloud)) = cloud {
        return Requirement::missing(
            TITLE,
            &format!("{cloud} does not offer pldebugger, so PL/pgSQL cannot be debugged there."),
        );
    }
    let has = |words: &[&str]| words.iter().any(|word| version.contains(word));
    let command = if has(&["Debian", "Ubuntu"]) {
        Some(format!("sudo apt install postgresql-{major}-pldebugger"))
    } else if has(&[
        "Red Hat",
        "Rocky",
        "AlmaLinux",
        "CentOS",
        "Fedora",
        "Oracle Linux",
    ]) {
        Some(format!("sudo dnf install pldebugger_{major}"))
    } else {
        None
    };
    match command {
        Some(command) => Requirement {
            copy: Some(command),
            ..Requirement::missing(
                TITLE,
                "Install it on the database server, from the PostgreSQL packages it has; in a container, add it to the image:",
            )
        },
        None if has(&["Visual C++", "mingw"]) => Requirement::missing(
            TITLE,
            "EDB's installer of PostgreSQL for Windows includes it: install PostgreSQL with that.",
        ),
        None => Requirement::missing(
            TITLE,
            &format!(
                "Install pldebugger for PostgreSQL {major} on the server, from its system's PostgreSQL packages or from github.com/EnterpriseDB/pldebugger."
            ),
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Literal,
    Symbol,
}

#[derive(Debug)]
struct Token<'a> {
    text: &'a str,
    kind: Kind,
    line: usize,
}

impl Token<'_> {
    fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    fn symbol(&self, symbol: &str) -> bool {
        self.kind == Kind::Symbol && self.text == symbol
    }
}

fn tokens(source: &str) -> Vec<Token<'_>> {
    let bytes = source.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    let mut tokens = Vec::new();
    let (mut i, mut line) = (0, 1);
    // Moves past `to`, counting its lines.
    let skip = |i: &mut usize, line: &mut usize, to: usize| {
        *line += bytes[*i..to].iter().filter(|&&b| b == b'\n').count();
        *i = to;
    };
    while i < bytes.len() {
        let (start, start_line, b) = (i, line, bytes[i]);
        let next = bytes.get(i + 1).copied();
        let kind = match b {
            b'\n' => {
                line += 1;
                i += 1;
                continue;
            }
            b if b.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'-' if next == Some(b'-') => {
                let end = source[i..].find('\n').map_or(bytes.len(), |n| i + n);
                skip(&mut i, &mut line, end);
                continue;
            }
            b'/' if next == Some(b'*') => {
                // They nest.
                let (mut depth, mut j) = (0, i);
                while j < bytes.len() {
                    if bytes[j..].starts_with(b"/*") {
                        depth += 1;
                        j += 2;
                    } else if bytes[j..].starts_with(b"*/") {
                        depth -= 1;
                        j += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        j += 1;
                    }
                }
                skip(&mut i, &mut line, j);
                continue;
            }
            b'\'' => {
                let escapes = i > 0 && matches!(bytes[i - 1], b'e' | b'E');
                let mut j = i + 1;
                while j < bytes.len() {
                    match bytes[j] {
                        b'\\' if escapes => j += 2,
                        b'\'' if bytes.get(j + 1) == Some(&b'\'') => j += 2,
                        b'\'' => {
                            j += 1;
                            break;
                        }
                        _ => j += 1,
                    }
                }
                skip(&mut i, &mut line, j.min(bytes.len()));
                Kind::Literal
            }
            b'"' => {
                let mut j = i + 1;
                while j < bytes.len() {
                    if bytes[j] == b'"' {
                        if bytes.get(j + 1) == Some(&b'"') {
                            j += 2;
                            continue;
                        }
                        j += 1;
                        break;
                    }
                    j += 1;
                }
                skip(&mut i, &mut line, j.min(bytes.len()));
                Kind::Word
            }
            b'$' if dollar_tag(&source[i..]).is_some() => {
                let tag = dollar_tag(&source[i..]).expect("checked");
                let body = i + tag.len();
                let end = source[body..]
                    .find(tag)
                    .map_or(bytes.len(), |n| body + n + tag.len());
                skip(&mut i, &mut line, end);
                Kind::Literal
            }
            b if word(b) || b == b'$' => {
                i += 1;
                while i < bytes.len() && word(bytes[i]) {
                    i += 1;
                }
                // E'…' is one string.
                if i - start == 1 && matches!(b, b'e' | b'E') && bytes.get(i) == Some(&b'\'') {
                    continue;
                }
                Kind::Word
            }
            _ => {
                let pair = &source[i..source.len().min(i + 2)];
                i += if [":=", "<<", ">>", ".."].contains(&pair) {
                    2
                } else {
                    1
                };
                Kind::Symbol
            }
        };
        tokens.push(Token {
            text: &source[start..i],
            kind,
            line: start_line,
        });
    }
    tokens
}

/// The `$tag$` that `text` starts with, if it starts a dollar quote.
fn dollar_tag(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('$')?;
    let end = rest.find('$')?;
    let tag = &rest[..end];
    let valid = tag
        .chars()
        .enumerate()
        .all(|(ix, c)| c == '_' || c.is_alphabetic() || ix > 0 && c.is_ascii_digit());
    valid.then(|| &text[..end + 2])
}

/// The lines PL/pgSQL statements start on, where pldebugger stops: a loop at
/// its keyword, else the statement's first word.
fn stops(body: &str) -> Vec<usize> {
    let tokens = tokens(body);
    let mut walker = Walker {
        tokens: &tokens,
        at: 0,
        stops: BTreeSet::new(),
    };
    walker.label();
    walker.block();
    if walker.stops.is_empty() {
        // Some line of it, then.
        let begin = tokens
            .iter()
            .find(|t| t.is("BEGIN"))
            .map_or(1, |t| t.line + 1);
        return tokens
            .iter()
            .map(|t| t.line)
            .filter(|&l| l >= begin)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
    }
    walker.stops.into_iter().collect()
}

struct Walker<'t, 'a> {
    tokens: &'t [Token<'a>],
    at: usize,
    stops: BTreeSet<usize>,
}

impl<'t, 'a> Walker<'t, 'a> {
    fn peek(&self) -> Option<&'t Token<'a>> {
        self.tokens.get(self.at)
    }

    fn peek_is(&self, word: &str) -> bool {
        self.peek().is_some_and(|t| t.is(word))
    }

    /// What ends a list of statements.
    fn at_end(&self) -> bool {
        self.peek().is_none_or(|t| {
            ["END", "ELSIF", "ELSEIF", "ELSE", "WHEN", "EXCEPTION"]
                .iter()
                .any(|word| t.is(word))
        })
    }

    fn statements(&mut self) {
        while !self.at_end() {
            let before = self.at;
            self.statement();
            if self.at == before {
                self.at += 1;
            }
        }
    }

    fn label(&mut self) {
        if self.peek().is_some_and(|t| t.symbol("<<")) {
            while let Some(t) = self.peek() {
                self.at += 1;
                if t.symbol(">>") {
                    break;
                }
            }
        }
    }

    /// Up to `word` outside parentheses, past it when `through`.
    fn skip_to(&mut self, word: &str, through: bool) {
        let mut depth = 0i32;
        while let Some(t) = self.peek() {
            if depth == 0 && (t.is(word) || t.symbol(word)) {
                if through {
                    self.at += 1;
                }
                return;
            }
            if t.symbol("(") {
                depth += 1;
            } else if t.symbol(")") {
                depth -= 1;
            }
            self.at += 1;
        }
    }

    /// From DECLARE or BEGIN to past its END. pldebugger does not stop at
    /// a block, only in it.
    fn block(&mut self) {
        if self.peek_is("DECLARE") {
            self.skip_to("BEGIN", false);
        }
        if !self.peek_is("BEGIN") {
            return;
        }
        self.at += 1;
        self.statements();
        if self.peek_is("EXCEPTION") {
            self.at += 1;
            while self.peek_is("WHEN") {
                self.skip_to("THEN", true);
                self.statements();
            }
        }
        self.end();
    }

    /// END, END IF, END LOOP label…, through its semicolon.
    fn end(&mut self) {
        if self.peek_is("END") {
            self.skip_to(";", true);
        }
    }

    fn statement(&mut self) {
        self.label();
        let Some(first) = self.peek() else {
            return;
        };
        let line = first.line;
        if first.is("DECLARE") || first.is("BEGIN") {
            return self.block();
        }
        self.stops.insert(line);
        if first.is("IF") {
            self.skip_to("THEN", true);
            self.statements();
            loop {
                if self.peek_is("ELSIF") || self.peek_is("ELSEIF") {
                    self.skip_to("THEN", true);
                    self.statements();
                } else if self.peek_is("ELSE") {
                    self.at += 1;
                    self.statements();
                } else {
                    break;
                }
            }
            self.end();
        } else if first.is("CASE") {
            self.at += 1;
            self.skip_to("WHEN", false);
            while self.peek_is("WHEN") {
                self.skip_to("THEN", true);
                self.statements();
            }
            if self.peek_is("ELSE") {
                self.at += 1;
                self.statements();
            }
            self.end();
        } else if ["LOOP", "WHILE", "FOR", "FOREACH"]
            .iter()
            .any(|w| first.is(w))
        {
            self.skip_to("LOOP", true);
            self.statements();
            self.end();
        } else {
            self.skip_to(";", true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "
declare
  i int := 0;
  r record;
begin
  -- not a statement; begin
  select count(*) into i from hydro.stations where code like 'X;%';
  if i > 0 then
    i := i + 1;
  elsif i < 0 then
    raise notice 'negative: %', i;
  else
    i := case when i = 0 then 1 else 2 end;
  end if;
  <<outer>>
  for r in select * from hydro.stations loop
    continue when r.code is null;
    perform 1;
  end loop outer;
  while i < 3 loop
    i := i + 1;
  end loop;
  begin
    execute $q$select 1; select 2$q$;
  exception when division_by_zero or others then
    /* nested /* comment */ ; */
    null;
  end;
  case i
    when 1 then
      return 1;
    else
      return 2;
  end case;
end ";

    #[test]
    fn finds_where_statements_start() {
        assert_eq!(
            stops(BODY),
            [7, 8, 9, 11, 13, 16, 17, 18, 20, 21, 24, 27, 29, 31, 33]
        );
    }

    #[test]
    fn reads_the_announced_backend() {
        assert_eq!(Postgres.announced("PLDBGBREAK:13"), Some("13".into()));
        assert_eq!(Postgres.announced("PLDBGBREAK:13; drop"), None);
        assert_eq!(Postgres.announced("hello"), None);
    }

    #[test]
    fn tells_how_to_install() {
        let debian = install(
            16,
            "PostgreSQL 16.4 (Debian 16.4-1.pgdg120+2) on x86_64",
            "",
        );
        assert_eq!(
            debian.copy.as_deref(),
            Some("sudo apt install postgresql-16-pldebugger")
        );
        let rhel = install(
            17,
            "compiled by gcc (GCC) 11.4.1 20231218 (Red Hat 11.4.1-3)",
            "",
        );
        assert_eq!(rhel.copy.as_deref(), Some("sudo dnf install pldebugger_17"));
        let rds = install(16, "PostgreSQL 16.3 on aarch64", "rds");
        assert!(rds.copy.is_none() && rds.help.contains("Amazon RDS"));
    }
}
