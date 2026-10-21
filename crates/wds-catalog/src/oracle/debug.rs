//! The Oracle debugger. Its debug copy of a procedure or function calls,
//! before each statement, the hook of a package that records the line and
//! the variables in scope as JSON in a table and, while paused, waits for a
//! resume in another. The hook is an autonomous transaction, so the
//! controlling connection sees the state at once, whatever the run's
//! transaction. SQL% attributes are saved before the hook, whose SQL would
//! change them, and read from there.
//!
//! The copy goes in the routine's schema; the tables and the package in the
//! debugging user's, so that schema needs no quota for them.

use std::collections::BTreeSet;

use super::Oracle;
use super::ddl::quote_ident;
use crate::debugger::{
    Debugger, Parameter, Program, Requirement, Resume, Routine, State, json_object,
};
use crate::scripts::Reads;
use crate::tree::text;
use crate::{Folder, Quote, Row};

const STOPPED: &str = "Stopped in the debugger.";

/// (text) of each line. Takes the owner and the routine.
const SOURCE: &str = "\
select text from all_source where owner = ? and name = ? and type in ('PROCEDURE', 'FUNCTION')
order by line";

/// (text) of each line. Takes the owner, the package, and PACKAGE or PACKAGE
/// BODY.
const PACKAGE_SOURCE: &str = "\
select text from all_source where owner = ? and name = ? and type = ? order by line";

/// (name, type, in/out, position, "Y" with a default, the type's owner, name
/// and name in its package when it has one): the result first, at position
/// 0, for a function. Takes the owner and the routine.
const ARGUMENTS: &str = "\
select argument_name, data_type, in_out, position, defaulted, type_owner, type_name, type_subname
from all_arguments
where owner = ? and object_name = ? and package_name is null and data_level = 0
order by position";

/// [`ARGUMENTS`] of a package's member. Takes the owner, the package, the
/// member and its overload.
const MEMBER_ARGUMENTS: &str = "\
select argument_name, data_type, in_out, position, defaulted, type_owner, type_name, type_subname
from all_arguments
where owner = ? and package_name = ? and object_name = ? and nvl(overload, ' ') = nvl(?, ' ')
and data_level = 0
order by position";

/// One row: what the login may do, more than 0 when it may — create tables,
/// create procedures, store in its default tablespace, then 2 when it may
/// create and drop procedures of others — then the login, its default
/// tablespace, and 1 when it owns the routine. Takes the routine's owner.
const READINESS: &str = "\
select
  (select count(*) from session_privs where privilege in ('CREATE TABLE', 'CREATE ANY TABLE')),
  (select count(*) from session_privs where privilege in ('CREATE PROCEDURE', 'CREATE ANY PROCEDURE')),
  (select count(*) from session_privs where privilege = 'UNLIMITED TABLESPACE')
    + (select count(*) from user_ts_quotas q join user_users u on u.default_tablespace = q.tablespace_name
       where q.max_bytes <> 0),
  (select count(*) from session_privs where privilege in ('CREATE ANY PROCEDURE', 'DROP ANY PROCEDURE')),
  user,
  (select default_tablespace from user_users),
  case when user = ? then 1 else 0 end
from dual";

impl Debugger for Oracle {
    fn debugs(&self, folder: Folder) -> bool {
        matches!(folder, Folder::Procedures | Folder::Functions)
    }

    fn debugs_members(&self) -> bool {
        true
    }

    fn reads(&self, routine: &Routine) -> Reads {
        let (schema, name) = (&routine.schema, &routine.name);
        let readiness = (READINESS, vec![schema.to_owned()]);
        match &routine.package {
            None => {
                let pair = vec![schema.to_owned(), name.to_owned()];
                vec![(SOURCE, pair.clone()), (ARGUMENTS, pair), readiness]
            }
            Some((package, overload)) => {
                let source = |kind: &str| vec![schema.clone(), package.clone(), kind.to_owned()];
                vec![
                    (PACKAGE_SOURCE, source("PACKAGE BODY")),
                    (
                        MEMBER_ARGUMENTS,
                        vec![
                            schema.clone(),
                            package.clone(),
                            name.clone(),
                            overload.clone(),
                        ],
                    ),
                    readiness,
                    (PACKAGE_SOURCE, source("PACKAGE")),
                ]
            }
        }
    }

    fn requirements(&self, rows: &[Vec<Row>]) -> Vec<Requirement> {
        let Some(row) = rows.get(2).and_then(|rows| rows.first()) else {
            return Vec::new();
        };
        let yes = |ix| text(row, ix).parse::<u32>().is_ok_and(|n| n > 0);
        let (login, tablespace) = (text(row, 4), text(row, 5));
        let name = super::ddl::name(&login, Quote::Needed);
        let mut grants = Vec::new();
        if !yes(0) {
            grants.push("CREATE TABLE");
        }
        if !yes(1) {
            grants.push("CREATE PROCEDURE");
        }
        let mut copy = Vec::new();
        if !grants.is_empty() {
            copy.push(format!("GRANT {} TO {name};", grants.join(", ")));
        }
        if !yes(2) {
            let tablespace = super::ddl::name(&tablespace, Quote::Needed);
            copy.push(format!("ALTER USER {name} QUOTA 10M ON {tablespace};"));
        }
        const HELPERS: &str = "The debugger's tables and package in your schema";
        let helpers = if copy.is_empty() {
            Requirement::met(HELPERS, "They are made for the run and dropped after.")
        } else {
            Requirement {
                copy: Some(copy.join("\n")),
                ..Requirement::missing(HELPERS, "An administrator lets your login make them:")
            }
        };
        const COPY: &str = "The debug copy in the routine's schema";
        let copy = if text(row, 6) == "1" {
            Requirement::met(COPY, "The routine is yours.")
        } else if text(row, 3) == "2" {
            Requirement::met(COPY, "Your login may create and drop procedures of others.")
        } else {
            Requirement {
                copy: Some(format!(
                    "GRANT CREATE ANY PROCEDURE, DROP ANY PROCEDURE TO {name};"
                )),
                ..Requirement::missing(
                    COPY,
                    "Connect as the routine's owner, or an administrator lets your login make it:",
                )
            }
        };
        vec![helpers, copy]
    }

    fn program(&self, routine: &Routine, rows: &[Vec<Row>], id: &str) -> Result<Program, String> {
        let schema = routine.schema.as_str();
        let name = match &routine.package {
            Some((package, _)) => package.clone(),
            None => routine.name.clone(),
        };
        let lines = |ix: usize| -> String {
            rows.get(ix)
                .into_iter()
                .flatten()
                .map(|row| text(row, 0))
                .collect()
        };
        let source = lines(0);
        let spec = routine.package.as_ref().map(|_| lines(3));
        if source.trim().is_empty() {
            return Err(match spec {
                Some(_) => format!("The package {schema}.{name} has no body."),
                None => format!("The source of {schema}.{name} cannot be read."),
            });
        }
        if source.to_lowercase().contains(" wrapped") && source.lines().count() < 3 {
            return Err(format!("{schema}.{name} is wrapped: its source is hidden."));
        }
        let user = rows
            .get(2)
            .and_then(|rows| rows.first())
            .map(|row| text(row, 4))
            .unwrap_or_else(|| schema.to_owned());
        let id = id.to_uppercase();
        let owner = quote_ident(schema);
        let helper = format!(
            "{}.{}",
            quote_ident(&user),
            quote_ident(&format!("WDS_H_{id}"))
        );
        let state = format!(
            "{}.{}",
            quote_ident(&user),
            quote_ident(&format!("WDS_S_{id}"))
        );
        let control = format!(
            "{}.{}",
            quote_ident(&user),
            quote_ident(&format!("WDS_C_{id}"))
        );
        let copy_name = format!("WDS_DEBUG_{id}");
        let copy = format!("{owner}.{}", quote_ident(&copy_name));
        let instrumented = instrument(&source, spec.as_deref(), &helper, &copy, &copy_name)?;

        let mut parameters = Vec::new();
        let mut result = None;
        for row in rows.get(1).into_iter().flatten() {
            let (argument, mut data_type, mode) = (text(row, 0), text(row, 1), text(row, 2));
            let (type_owner, mut type_name, subname) = (text(row, 5), text(row, 6), text(row, 7));
            // A type of the package is the copy's.
            if type_owner == schema && type_name == name && routine.package.is_some() {
                type_name = copy_name.clone();
            }
            if !type_name.is_empty() {
                data_type =
                    if matches!(data_type.as_str(), "TABLE" | "VARRAY") && argument.is_empty() {
                        // Called as a table, pipelined or not.
                        "TABLE".into()
                    } else if subname.is_empty() {
                        format!("{type_owner}.{type_name}")
                    } else {
                        format!("{type_owner}.{type_name}.{subname}")
                    };
            }
            if text(row, 3) == "0" && argument.is_empty() {
                result = Some(data_type);
                continue;
            }
            if argument.is_empty() {
                continue;
            }
            parameters.push(Parameter {
                name: argument,
                data_type,
                output: mode.contains("OUT"),
                has_default: text(row, 4) == "Y",
                table: false,
            });
        }
        let check = |name: &str, owner: &str| {
            format!(
                "declare
  m varchar2(4000);
begin
  select listagg('line ' || line || ': ' || text, '; ') within group (order by sequence) into m
  from all_errors where owner = '{owner}' and name = '{name}';
  if m is not null then
    raise_application_error(-20998, 'The debug copy does not compile: ' || substr(m, 1, 3000));
  end if;
end;"
            )
        };
        let mut setup = vec![
            format!("create table {state} (line number, paused number, arrived number, vars clob)"),
            format!("insert into {state} values (0, 0, 0, null)"),
            format!(
                "create table {control} (mode_ varchar2(10), resume_ number, breakpoints varchar2(4000))"
            ),
            format!("insert into {control} values ('step', 0, ',')"),
            format!(
                "create or replace package {helper} is
  procedure hook(p_line pls_integer, p_vars clob);
  function j(p_value varchar2) return varchar2;
  procedure set_outs(p_outs varchar2);
  function outs return varchar2;
end;"
            ),
            format!(
                "create or replace package body {helper} is
  g_outs varchar2(32767);

  procedure hook(p_line pls_integer, p_vars clob) is
    pragma autonomous_transaction;
    v_arrived number;
    v_mode varchar2(10);
    v_resume number;
    v_breakpoints varchar2(4000);
  begin
    update {state} set line = p_line, vars = p_vars, arrived = arrived + 1
      returning arrived into v_arrived;
    commit;
    select mode_, breakpoints into v_mode, v_breakpoints from {control};
    if v_mode = 'stop' then
      raise_application_error(-20999, '{STOPPED}');
    end if;
    if v_mode = 'step' or instr(v_breakpoints, ',' || p_line || ',') > 0 then
      update {state} set paused = 1;
      commit;
      loop
        select mode_, resume_ into v_mode, v_resume from {control};
        exit when v_mode = 'stop' or v_resume >= v_arrived;
        dbms_session.sleep(0.05);
      end loop;
      update {state} set paused = 0;
      commit;
      if v_mode = 'stop' then
        raise_application_error(-20999, '{STOPPED}');
      end if;
    end if;
  end;

  function j(p_value varchar2) return varchar2 is
  begin
    if p_value is null then
      return 'null';
    end if;
    return '\"' || replace(replace(replace(replace(replace(substr(p_value, 1, 1000), '\\', '\\\\'), '\"', '\\\"'),
      chr(10), '\\n'), chr(13), '\\r'), chr(9), '\\t') || '\"';
  end;

  procedure set_outs(p_outs varchar2) is
  begin
    g_outs := p_outs;
  end;

  function outs return varchar2 is
  begin
    return g_outs;
  end;
end;"
            ),
            check(&format!("WDS_H_{id}"), &user),
        ];
        if user != schema {
            setup.push(format!("grant execute on {helper} to {owner}"));
        }
        if let Some(spec) = &instrumented.spec {
            setup.push(format!("create or replace {spec}"));
        }
        setup.push(format!("create or replace {}", instrumented.body));
        setup.push(check(&copy_name, schema));
        // Oracle keeps a blank where the schema was written.
        let shown = match source.split_once('\n') {
            Some((first, rest)) => format!(
                "{}\n{rest}",
                first.split_whitespace().collect::<Vec<_>>().join(" ")
            ),
            None => source.clone(),
        };
        let called = match &routine.package {
            Some(_) => format!("{copy}.{}", quote_ident(&routine.name)),
            None => copy.clone(),
        };
        Ok(Program {
            source: format!("CREATE OR REPLACE {shown}"),
            parameters,
            stops: instrumented.stops,
            setup,
            cleanup: vec![
                format!("drop {} {copy}", instrumented.kind),
                format!("drop package {helper}"),
                format!("drop table {state} purge"),
                format!("drop table {control} purge"),
            ],
            copy: called,
            id,
            object: helper,
            api: String::new(),
            returns: result,
            fires: None,
        })
    }

    fn call(&self, program: &Program, values: &[Option<String>], rollback: bool) -> Vec<String> {
        let helper = &program.object;
        let mut declare = Vec::new();
        let mut arguments = Vec::new();
        let mut outs = Vec::new();
        for (ix, (parameter, value)) in program.parameters.iter().zip(values).enumerate() {
            let value = value.as_deref().map(str::trim).filter(|v| !v.is_empty());
            let name = quote_ident(&parameter.name);
            if parameter.output {
                let variable = format!("v{}", ix + 1);
                let initial = value.map(|v| format!(" := {v}")).unwrap_or_default();
                declare.push(format!(
                    "{variable} {}{initial};",
                    variable_type(&parameter.data_type)
                ));
                arguments.push(format!("{name} => {variable}"));
                if let Some(value) = variable_value(&variable, &parameter.data_type) {
                    outs.push((parameter.name.clone(), value));
                }
            } else if let Some(value) = value {
                arguments.push(format!("{name} => {value}"));
            } else if !parameter.has_default {
                arguments.push(format!("{name} => NULL"));
            }
        }
        let list = if arguments.is_empty() {
            String::new()
        } else {
            format!("({})", arguments.join(", "))
        };
        let call = match program.returns.as_deref() {
            None => format!("{}{list};", program.copy),
            Some("TABLE") => return vec![format!("select * from table({}{list})", program.copy)],
            Some(returns) => {
                declare.push(format!("r {};", variable_type(returns)));
                if let Some(value) = variable_value("r", returns) {
                    outs.insert(0, ("RETURN".into(), value));
                }
                format!("r := {}{list};", program.copy)
            }
        };
        let json = outs
            .iter()
            .map(|(name, value)| format!("'\"{name}\":' || {helper}.j({value})"))
            .collect::<Vec<_>>()
            .join(" || ',' || ");
        let mut block = String::new();
        if !declare.is_empty() {
            block.push_str(&format!("declare\n  {}\n", declare.join("\n  ")));
        }
        block.push_str(&format!("begin\n  {call}\n"));
        if !outs.is_empty() {
            block.push_str(&format!("  {helper}.set_outs('{{' || {json} || '}}');\n"));
        }
        if rollback {
            block.push_str("  rollback;\n");
        }
        block.push_str("end;");
        let mut statements = vec![block];
        if !outs.is_empty() {
            let columns: Vec<String> = outs
                .iter()
                .map(|(name, _)| format!("json_value(o, '$.\"{name}\"') as {}", quote_ident(name)))
                .collect();
            statements.push(format!(
                "select {} from (select {helper}.outs() as o from dual)",
                columns.join(", ")
            ));
        }
        statements
    }

    fn state(&self, program: &Program) -> String {
        format!(
            "select arrived, line, paused, vars from {}",
            program.object.replace("\"WDS_H_", "\"WDS_S_")
        )
    }

    fn parse_state(&self, rows: &[Row]) -> Option<State> {
        let row = rows.first()?;
        Some(State {
            arrived: text(row, 0).parse().ok()?,
            line: text(row, 1).parse().unwrap_or(0),
            paused: text(row, 2) == "1",
            variables: json_object(&text(row, 3)).unwrap_or_default(),
        })
    }

    fn resume(
        &self,
        program: &Program,
        how: Resume,
        arrived: u64,
        breakpoints: &[usize],
    ) -> String {
        let mode = match how {
            Resume::Step => "step",
            Resume::Continue => "run",
            Resume::Stop => "stop",
        };
        format!(
            "update {} set mode_ = '{mode}', resume_ = {arrived}, breakpoints = '{}'",
            control(program),
            breakpoint_list(breakpoints)
        )
    }

    fn breakpoints(&self, program: &Program, breakpoints: &[usize]) -> String {
        format!(
            "update {} set breakpoints = '{}'",
            control(program),
            breakpoint_list(breakpoints)
        )
    }

    fn stopped(&self) -> &'static str {
        STOPPED
    }
}

fn control(program: &Program) -> String {
    program.object.replace("\"WDS_H_", "\"WDS_C_")
}

fn breakpoint_list(lines: &[usize]) -> String {
    let lines: String = lines.iter().map(|line| format!("{line},")).collect();
    format!(",{lines}")
}

/// A variable that takes a parameter or result of this type.
fn variable_type(data_type: &str) -> String {
    match data_type {
        "VARCHAR2" | "NVARCHAR2" | "CHAR" | "NCHAR" | "VARCHAR" | "RAW" => {
            format!("{data_type}(32767)")
        }
        "PL/SQL BOOLEAN" => "boolean".into(),
        "PL/SQL PLS INTEGER" | "PL/SQL BINARY INTEGER" => "pls_integer".into(),
        "REF CURSOR" => "sys_refcursor".into(),
        // A type of its own, as owner.name.
        named if named.contains('.') => named
            .split('.')
            .map(quote_ident)
            .collect::<Vec<_>>()
            .join("."),
        other => other.to_lowercase(),
    }
}

/// An expression of a variable of this type as text, for JSON; `None` for
/// what has no text, such as a collection or a cursor.
fn variable_value(variable: &str, data_type: &str) -> Option<String> {
    Some(match data_type {
        "PL/SQL BOOLEAN" | "BOOLEAN" => {
            format!("case when {variable} then 'TRUE' when not {variable} then 'FALSE' end")
        }
        "CLOB" | "NCLOB" => format!("dbms_lob.substr({variable}, 4000, 1)"),
        "RAW" => format!("rawtohex({variable})"),
        "BLOB" => format!("rawtohex(dbms_lob.substr({variable}, 2000, 1))"),
        "VARCHAR2"
        | "NVARCHAR2"
        | "CHAR"
        | "NCHAR"
        | "VARCHAR"
        | "LONG"
        | "NUMBER"
        | "FLOAT"
        | "INTEGER"
        | "BINARY_FLOAT"
        | "BINARY_DOUBLE"
        | "DATE"
        | "ROWID"
        | "UROWID"
        | "PL/SQL PLS INTEGER"
        | "PL/SQL BINARY INTEGER"
        | "BINARY_INTEGER"
        | "PLS_INTEGER" => {
            format!("to_char({variable})")
        }
        t if t.starts_with("TIMESTAMP") || t.starts_with("INTERVAL") => {
            format!("to_char({variable})")
        }
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Quoted,
    Literal,
    Symbol,
}

#[derive(Debug)]
struct Token<'a> {
    text: &'a str,
    start: usize,
    line: usize,
    kind: Kind,
}

impl Token<'_> {
    fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    fn symbol(&self, symbol: &str) -> bool {
        self.kind == Kind::Symbol && self.text == symbol
    }

    fn end(&self) -> usize {
        self.start + self.text.len()
    }
}

fn tokens(source: &str) -> Vec<Token<'_>> {
    let bytes = source.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'#') || b >= 0x80;
    let mut tokens = Vec::new();
    let (mut i, mut line) = (0, 1);
    let lines_in = |from: usize, to: usize| bytes[from..to].iter().filter(|&&b| b == b'\n').count();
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
                i = source[i..].find('\n').map_or(bytes.len(), |n| i + n);
                continue;
            }
            b'/' if next == Some(b'*') => {
                let end = source[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |n| i + 2 + n + 2);
                line += lines_in(i, end);
                i = end;
                continue;
            }
            b'\'' => {
                let end = i + super::ddl::string_end(&source[i..], false);
                line += lines_in(i, end);
                i = end;
                Kind::Literal
            }
            b'q' | b'Q' | b'n' | b'N'
                if next == Some(b'\'')
                    || (matches!(b, b'n' | b'N') && matches!(next, Some(b'q' | b'Q'))) =>
            {
                let quoted = matches!(next, Some(b'q' | b'Q')) || matches!(b, b'q' | b'Q');
                let skip = if matches!(b, b'n' | b'N') && matches!(next, Some(b'q' | b'Q')) {
                    2
                } else {
                    1
                };
                if quoted && source[i + skip..].starts_with('\'') {
                    let end = i + skip + super::ddl::string_end(&source[i + skip..], true);
                    line += lines_in(i, end);
                    i = end;
                    Kind::Literal
                } else if source[i + skip..].starts_with('\'') {
                    let end = i + skip + super::ddl::string_end(&source[i + skip..], false);
                    line += lines_in(i, end);
                    i = end;
                    Kind::Literal
                } else {
                    i += 1;
                    while i < bytes.len() && word(bytes[i]) {
                        i += 1;
                    }
                    Kind::Word
                }
            }
            b'"' => {
                let end = source[i + 1..]
                    .find('"')
                    .map_or(bytes.len(), |n| i + 1 + n + 1);
                i = end;
                Kind::Quoted
            }
            b if word(b) => {
                while i < bytes.len() && word(bytes[i]) {
                    i += 1;
                }
                Kind::Word
            }
            _ => {
                let pair = &source[i..source.len().min(i + 2)];
                i += if [":=", "<<", ">>", "..", "=>", "||"].contains(&pair) {
                    2
                } else {
                    1
                };
                Kind::Symbol
            }
        };
        tokens.push(Token {
            text: &source[start..i],
            start,
            line: start_line,
            kind,
        });
    }
    tokens
}

/// A variable in scope and its value as text for JSON.
#[derive(Debug, Clone)]
struct Variable {
    label: String,
    value: String,
}

/// A variable of a declared type, `None` for what is no scalar.
fn variable(name: &Token, type_tokens: &[&Token]) -> Option<Variable> {
    let label = match name.kind {
        Kind::Quoted => name.text.trim_matches('"').to_owned(),
        _ => name.text.to_uppercase(),
    };
    let first = type_tokens.first()?;
    let rowtype = type_tokens.iter().any(|t| t.is("ROWTYPE"));
    if rowtype {
        return None;
    }
    let anchored =
        type_tokens.iter().any(|t| t.is("TYPE")) && type_tokens.iter().any(|t| t.symbol("%"));
    let base = first.text.to_uppercase();
    const NUMBERS: &[&str] = &[
        "NUMBER",
        "INTEGER",
        "INT",
        "SMALLINT",
        "DECIMAL",
        "DEC",
        "NUMERIC",
        "FLOAT",
        "REAL",
        "DOUBLE",
        "BINARY_INTEGER",
        "PLS_INTEGER",
        "NATURAL",
        "NATURALN",
        "POSITIVE",
        "POSITIVEN",
        "SIGNTYPE",
        "SIMPLE_INTEGER",
        "BINARY_FLOAT",
        "BINARY_DOUBLE",
        "DATE",
        "TIMESTAMP",
        "INTERVAL",
        "ROWID",
        "UROWID",
    ];
    const CHARACTERS: &[&str] = &[
        "VARCHAR2",
        "VARCHAR",
        "NVARCHAR2",
        "CHAR",
        "NCHAR",
        "CHARACTER",
        "STRING",
        "LONG",
    ];
    let value = match base.as_str() {
        _ if anchored => format!("to_char({})", name.text),
        "BOOLEAN" => format!(
            "case when {0} then 'TRUE' when not {0} then 'FALSE' end",
            name.text
        ),
        "CLOB" | "NCLOB" => format!("dbms_lob.substr({}, 4000, 1)", name.text),
        "RAW" => format!("rawtohex({})", name.text),
        b if NUMBERS.contains(&b) => format!("to_char({})", name.text),
        b if CHARACTERS.contains(&b) => name.text.to_owned(),
        _ => return None,
    };
    Some(Variable { label, value })
}

struct Instrumented {
    body: String,
    /// A package's specification, as the copy's.
    spec: Option<String>,
    stops: Vec<usize>,
    /// What the copy is dropped as: PROCEDURE, FUNCTION or PACKAGE.
    kind: &'static str,
}

/// The source of a routine, or of a package's body with its specification
/// `spec`, as the debug copy `copy` named `copy_name`, with a hook before
/// each statement.
fn instrument(
    source: &str,
    spec: Option<&str>,
    helper: &str,
    copy: &str,
    copy_name: &str,
) -> Result<Instrumented, String> {
    let tokens = tokens(source);
    let mut walker = Walker::new(&tokens);
    let unit = tokens.first().ok_or("The source is empty.")?;
    let (kind, at) = if unit.is("PACKAGE") && tokens.get(1).is_some_and(|t| t.is("BODY")) {
        ("PACKAGE", 2)
    } else if unit.is("FUNCTION") {
        ("FUNCTION", 1)
    } else if unit.is("PROCEDURE") {
        ("PROCEDURE", 1)
    } else {
        return Err("Only procedures, functions and packages can be debugged.".into());
    };
    let name = tokens.get(at).ok_or("The source has no name.")?;
    walker.edits.push((name.start, name.end(), copy.to_owned()));
    walker.at = at + 1;
    let mut spec_copy = None;
    let outer = if kind == "PACKAGE" {
        while let Some(t) = walker.peek() {
            walker.at += 1;
            if t.is("IS") || t.is("AS") {
                break;
            }
        }
        let spec = spec.ok_or("The package has no specification.")?;
        let (renamed, globals) = specification(spec, copy, copy_name)?;
        spec_copy = Some(renamed);
        globals
    } else {
        match walker.header() {
            Header::Body(parameters) => parameters,
            Header::Forward => return Err("It has no PL/SQL body to debug.".into()),
            Header::External(why) => return Err(why.into()),
        }
    };
    let declare_at = walker
        .tokens
        .get(walker.at - 1)
        .map(|t| t.end())
        .ok_or("The source has no body.")?;
    walker.edits.push((
        declare_at,
        declare_at,
        " wds__rc number; wds__found boolean;".into(),
    ));
    walker.scopes.push(outer);
    walker.scopes.push(Vec::new());
    walker.declarations();
    if walker.peek_is("BEGIN") {
        walker.block(Some(copy_name));
    } else if walker.peek_is("END") {
        walker.at += 1;
        walker.label(copy_name);
    }
    if walker.stops.is_empty() {
        return Err("No statement of it can be stopped at.".into());
    }
    if kind == "PACKAGE" {
        walker.edits.extend(references(&tokens, name, copy_name));
    }
    // SQL%ROWCOUNT and the like, which the hooks would change.
    for (ix, t) in tokens.iter().enumerate() {
        if t.is("SQL")
            && tokens.get(ix + 1).is_some_and(|p| p.symbol("%"))
            && let Some(attribute) = tokens.get(ix + 2)
        {
            let saved = match attribute.text.to_uppercase().as_str() {
                "ROWCOUNT" => "wds__rc",
                "FOUND" => "wds__found",
                "NOTFOUND" => "(not wds__found)",
                "ISOPEN" => "false",
                _ => continue,
            };
            walker.edits.push((t.start, attribute.end(), saved.into()));
        }
    }
    for (at, line, scope) in std::mem::take(&mut walker.hooks) {
        let vars: Vec<String> = scope
            .iter()
            .map(|v| {
                format!(
                    "'\"{}\":' || {helper}.j({})",
                    v.label.replace('"', "\\\""),
                    v.value
                )
            })
            .collect();
        // Many could pass the limit of a VARCHAR2.
        let open = if vars.len() > 24 {
            "to_clob('{')"
        } else {
            "'{'"
        };
        let json = if vars.is_empty() {
            "'{}'".to_owned()
        } else {
            format!("{open} || {} || '}}'", vars.join(" || ',' || "))
        };
        walker.edits.push((
            at,
            at,
            format!(
                "wds__rc := sql%rowcount; wds__found := sql%found; {helper}.hook({line}, {json}); "
            ),
        ));
    }
    Ok(Instrumented {
        body: edited(source, walker.edits),
        spec: spec_copy,
        stops: walker.stops.into_iter().collect(),
        kind,
    })
}

/// `source` with the edits (from, to, text) made.
fn edited(source: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    let mut text = source.to_owned();
    edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    for (from, to, with) in edits {
        text.replace_range(from..to, &with);
    }
    text
}

/// A package's specification as the copy's, and the variables it declares.
fn specification(
    source: &str,
    copy: &str,
    copy_name: &str,
) -> Result<(String, Vec<Variable>), String> {
    let tokens = tokens(source);
    let name = tokens
        .get(1)
        .filter(|_| tokens[0].is("PACKAGE"))
        .ok_or("The package's specification cannot be read.")?;
    let mut walker = Walker::new(&tokens);
    walker.edits.push((name.start, name.end(), copy.to_owned()));
    walker.skip_to("IS", true);
    if walker.peek().is_none() {
        walker.at = 2;
        walker.skip_to("AS", true);
    }
    walker.scopes.push(Vec::new());
    walker.declarations();
    // Its END's label.
    if let [.., end, label, last] = tokens.as_slice()
        && end.is("END")
        && last.symbol(";")
    {
        walker
            .edits
            .push((label.start, label.end(), quote_ident(copy_name)));
    }
    walker.edits.extend(references(&tokens, name, copy_name));
    let globals = walker.scopes.pop().unwrap_or_default();
    Ok((edited(source, walker.edits), globals))
}

/// Where a package names itself before a `.`, the copy instead, so that it
/// reads and calls the copy's own.
fn references(tokens: &[Token], package: &Token, copy_name: &str) -> Vec<(usize, usize, String)> {
    let plain = |t: &Token| match t.kind {
        Kind::Quoted => t.text.trim_matches('"').to_owned(),
        _ => t.text.to_uppercase(),
    };
    let name = plain(package);
    tokens
        .iter()
        .enumerate()
        .filter(|(ix, t)| {
            matches!(t.kind, Kind::Word | Kind::Quoted)
                && t.start != package.start
                && plain(t) == name
                && tokens.get(ix + 1).is_some_and(|next| next.symbol("."))
        })
        .map(|(_, t)| (t.start, t.end(), quote_ident(copy_name)))
        .collect()
}

/// How a subprogram's header ends.
enum Header {
    /// Its parameters as variables; its declarations and body follow.
    Body(Vec<Variable>),
    /// Declared only, its body elsewhere.
    Forward,
    /// Not in PL/SQL, and why.
    External(&'static str),
}

/// A parameter of the header, its tokens as written.
fn parameter(item: &[&Token]) -> Option<Variable> {
    let (name, rest) = item.split_first()?;
    let type_tokens: Vec<&Token> = rest
        .iter()
        .copied()
        .skip_while(|t| t.is("IN") || t.is("OUT") || t.is("NOCOPY"))
        .take_while(|t| !t.symbol(":=") && !t.is("DEFAULT"))
        .collect();
    variable(name, &type_tokens)
}

struct Walker<'t, 'a> {
    tokens: &'t [Token<'a>],
    at: usize,
    stops: BTreeSet<usize>,
    /// Where a hook goes, its line, and the variables in scope there.
    hooks: Vec<(usize, usize, Vec<Variable>)>,
    scopes: Vec<Vec<Variable>>,
    /// (from, to, text) replacing the source between.
    edits: Vec<(usize, usize, String)>,
}

impl<'t, 'a> Walker<'t, 'a> {
    fn new(tokens: &'t [Token<'a>]) -> Self {
        Self {
            tokens,
            at: 0,
            stops: BTreeSet::new(),
            hooks: Vec::new(),
            scopes: Vec::new(),
            edits: Vec::new(),
        }
    }

    /// The parameters of the subprogram whose name was just passed, up to
    /// past its IS or AS.
    fn header(&mut self) -> Header {
        let mut parameters = Vec::new();
        if self.peek().is_some_and(|t| t.symbol("(")) {
            self.at += 1;
            let mut item: Vec<&Token> = Vec::new();
            let mut depth = 0;
            while let Some(t) = self.peek() {
                self.at += 1;
                if t.symbol("(") {
                    depth += 1;
                } else if t.symbol(")") && depth == 0 {
                    parameters.extend(parameter(&item));
                    break;
                } else if t.symbol(")") {
                    depth -= 1;
                } else if t.symbol(",") && depth == 0 {
                    parameters.extend(parameter(&item));
                    item.clear();
                    continue;
                }
                item.push(t);
            }
        }
        // Past RETURN, AUTHID and the like.
        while let Some(t) = self.peek() {
            self.at += 1;
            if t.symbol(";") {
                return Header::Forward;
            }
            if t.is("USING") {
                return Header::External(
                    "A type's methods compute it: it has no body of its own to debug.",
                );
            }
            if t.is("IS") || t.is("AS") {
                if self
                    .peek()
                    .is_some_and(|t| t.is("LANGUAGE") || t.is("EXTERNAL"))
                {
                    return Header::External("Only PL/SQL can be debugged.");
                }
                return Header::Body(parameters);
            }
        }
        Header::Forward
    }

    fn peek(&self) -> Option<&'t Token<'a>> {
        self.tokens.get(self.at)
    }

    fn peek_is(&self, word: &str) -> bool {
        self.peek().is_some_and(|t| t.is(word))
    }

    /// The variables in scope, an inner one hiding an outer of its name.
    fn in_scope(&self) -> Vec<Variable> {
        let mut seen = std::collections::HashSet::new();
        let mut scope: Vec<Variable> = self
            .scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .filter(|v| seen.insert(v.label.clone()))
            .cloned()
            .collect();
        scope.reverse();
        scope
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

    /// The declarations up to BEGIN, or a package's END, into the innermost
    /// scope.
    fn declarations(&mut self) {
        while let Some(t) = self.peek() {
            if t.is("BEGIN") || t.is("END") {
                return;
            }
            if t.is("PROCEDURE") || t.is("FUNCTION") {
                self.subprogram();
                continue;
            }
            let start = self.at;
            self.skip_to(";", true);
            let item: Vec<&Token> = self.tokens[start..self.at.saturating_sub(1)]
                .iter()
                .collect();
            let Some((name, rest)) = item.split_first() else {
                continue;
            };
            let skipped = ["TYPE", "SUBTYPE", "CURSOR", "PRAGMA"]
                .iter()
                .any(|w| name.is(w))
                || rest.first().is_some_and(|t| t.is("EXCEPTION"));
            if skipped {
                continue;
            }
            let type_tokens: Vec<&Token> = rest
                .iter()
                .copied()
                .skip_while(|t| t.is("CONSTANT"))
                .take_while(|t| !t.symbol(":=") && !t.is("DEFAULT") && !t.is("NOT"))
                .collect();
            if let Some(v) = variable(name, &type_tokens) {
                self.scopes.last_mut().expect("a scope").push(v);
            }
        }
    }

    /// A nested procedure or function, from its keyword; hooked as the
    /// routine is.
    fn subprogram(&mut self) {
        self.at += 2;
        match self.header() {
            Header::Body(parameters) => {
                self.scopes.push(parameters);
                self.declarations();
                self.block(None);
                self.scopes.pop();
            }
            Header::Forward => {}
            Header::External(_) => self.skip_to(";", true),
        }
    }

    /// From BEGIN to past its END; the routine's own END takes `name`.
    fn block(&mut self, name: Option<&str>) {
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
        if self.peek_is("END") {
            self.at += 1;
            match name {
                Some(name) => self.label(name),
                None => self.skip_to(";", true),
            }
        }
    }

    /// After the routine's END: its label as `name`, and past the `;`.
    fn label(&mut self, name: &str) {
        if let Some(label) = self.peek().filter(|t| !t.symbol(";")) {
            self.edits
                .push((label.start, label.end(), quote_ident(name)));
        }
        self.skip_to(";", true);
    }

    /// What ends a list of statements.
    fn at_end(&self) -> bool {
        self.peek().is_none_or(|t| {
            ["END", "ELSIF", "ELSE", "WHEN", "EXCEPTION"]
                .iter()
                .any(|w| t.is(w))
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

    fn end(&mut self) {
        if self.peek_is("END") {
            self.skip_to(";", true);
        }
    }

    fn hook(&mut self, at: usize, line: usize) {
        self.stops.insert(line);
        let scope = self.in_scope();
        self.hooks.push((at, line, scope));
    }

    fn statement(&mut self) {
        let hook_at = self.peek().map(|t| t.start);
        while self.peek().is_some_and(|t| t.symbol("<<")) {
            self.skip_to(">>", true);
        }
        let Some(first) = self.peek() else {
            return;
        };
        let (at, line) = (hook_at.unwrap_or(first.start), first.line);
        if first.is("DECLARE") {
            self.at += 1;
            self.scopes.push(Vec::new());
            self.declarations();
            self.block(None);
            self.scopes.pop();
            return;
        }
        if first.is("BEGIN") {
            self.scopes.push(Vec::new());
            self.block(None);
            self.scopes.pop();
            return;
        }
        self.hook(at, line);
        if first.is("IF") {
            self.skip_to("THEN", true);
            self.statements();
            loop {
                if self.peek_is("ELSIF") {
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
        } else if first.is("LOOP") || first.is("WHILE") {
            self.skip_to("LOOP", true);
            self.statements();
            self.end();
        } else if first.is("FOR") {
            // A numeric FOR's index is in scope in its loop; a cursor
            // FOR's record is not shown.
            let index = self.tokens.get(self.at + 1);
            let start = self.at;
            self.skip_to("LOOP", true);
            let numeric = self.tokens[start..self.at].iter().any(|t| t.symbol(".."));
            let mut scope = Vec::new();
            if let (true, Some(index)) = (numeric, index) {
                scope.push(Variable {
                    label: index.text.to_uppercase(),
                    value: format!("to_char({})", index.text),
                });
            }
            self.scopes.push(scope);
            self.statements();
            self.scopes.pop();
            self.end();
        } else {
            self.skip_to(";", true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str =
        "procedure       wds_debug_sample(p_code in varchar2, p_count out number) is
  i number := 0;
  v_name varchar2(60);
  r hydro.stations%rowtype;
  procedure inner is begin null; end inner;
begin
  select max(name) into v_name from hydro.stations where code = p_code;
  p_count := sql%rowcount;
  <<counting>>
  while i < 3 loop
    i := i + 1;
  end loop counting;
  for k in 1 .. 2 loop
    if k = 2 then
      dbms_output.put_line('k=' || k);
    end if;
  end loop;
end wds_debug_sample;
";

    #[test]
    fn hooks_each_statement() {
        let done = instrument(
            SAMPLE,
            None,
            "U.H",
            "\"HYDRO\".\"WDS_DEBUG_X\"",
            "WDS_DEBUG_X",
        )
        .unwrap();
        assert_eq!(done.stops, [5, 7, 8, 10, 11, 13, 14, 15]);
        assert_eq!(done.kind, "PROCEDURE");
        let body = &done.body;
        assert!(body.starts_with("procedure       \"HYDRO\".\"WDS_DEBUG_X\"(p_code in varchar2, p_count out number) is wds__rc number; wds__found boolean;"), "{body}");
        assert!(body.contains("p_count := wds__rc;"), "{body}");
        assert!(body.contains("end \"WDS_DEBUG_X\";"), "{body}");
        // The label stays on its loop: the hook goes before it.
        assert!(body.contains("U.H.hook(10, '{' || '\"P_CODE\":' || U.H.j(p_code) || ',' || '\"P_COUNT\":' || U.H.j(to_char(p_count)) || ',' || '\"I\":' || U.H.j(to_char(i)) || ',' || '\"V_NAME\":' || U.H.j(v_name) || '}'); <<counting>>"), "{body}");
        assert!(
            body.contains("'\"K\":' || U.H.j(to_char(k))"),
            "the FOR index: {body}"
        );
        assert!(!body.contains("\"R\""), "records are left out");
        assert!(
            body.contains("procedure inner is begin wds__rc := sql%rowcount; wds__found := sql%found; U.H.hook(5, '{' || '\"P_CODE\":' || U.H.j(p_code) || ',' || '\"P_COUNT\":' || U.H.j(to_char(p_count)) || ',' || '\"I\":' || U.H.j(to_char(i)) || ',' || '\"V_NAME\":' || U.H.j(v_name) || '}'); null; end inner;"),
            "nested ones are hooked too: {body}"
        );
    }

    const SPEC: &str = "package  wds_pkg is
  g_calls number := 0;
  type t_list is table of number;
  procedure bump(p_by in number, p_total out number);
  function twice(p_n number) return number;
end wds_pkg;
";

    const BODY: &str = "package body   wds_pkg is
  g_last number;
  function twice(p_n number) return number is
  begin
    return p_n * 2;
  end twice;
  procedure bump(p_by in number, p_total out number) is
    v number;
    g_last varchar2(10);
  begin
    v := twice(p_by);
    p_total := wds_pkg.g_calls + v;
  end bump;
begin
  g_calls := 10;
end wds_pkg;
";

    #[test]
    fn renames_a_package_without_a_beginning() {
        let body = BODY.replace("begin\n  g_calls := 10;\nend wds_pkg;", "end wds_pkg;");
        let done = instrument(&body, Some(SPEC), "U.H", "\"S\".\"X\"", "X").unwrap();
        assert!(done.body.ends_with("end \"X\";\n"), "{}", done.body);
        assert_eq!(done.stops, [5, 11, 12]);
    }

    #[test]
    fn hooks_every_member_of_a_package() {
        let done = instrument(
            BODY,
            Some(SPEC),
            "U.H",
            "\"S\".\"WDS_DEBUG_X\"",
            "WDS_DEBUG_X",
        )
        .unwrap();
        assert_eq!(done.kind, "PACKAGE");
        assert_eq!(done.stops, [5, 11, 12, 15]);
        let spec = done.spec.unwrap();
        assert!(
            spec.starts_with("package  \"S\".\"WDS_DEBUG_X\" is"),
            "{spec}"
        );
        assert!(spec.ends_with("end \"WDS_DEBUG_X\";\n"), "{spec}");
        let body = &done.body;
        assert!(
            body.starts_with("package body   \"S\".\"WDS_DEBUG_X\" is wds__rc number;"),
            "{body}"
        );
        assert!(
            body.contains("p_total := \"WDS_DEBUG_X\".g_calls + v;"),
            "{body}"
        );
        assert!(body.contains("end \"WDS_DEBUG_X\";"), "{body}");
        assert!(
            body.contains("end twice;") && body.contains("end bump;"),
            "{body}"
        );
        // The spec's and the body's globals, a local hiding one of them.
        assert!(body.contains("U.H.hook(12, '{' || '\"G_CALLS\":' || U.H.j(to_char(g_calls)) || ',' || '\"P_BY\":' || U.H.j(to_char(p_by)) || ',' || '\"P_TOTAL\":' || U.H.j(to_char(p_total)) || ',' || '\"V\":' || U.H.j(to_char(v)) || ',' || '\"G_LAST\":' || U.H.j(g_last) || '}');"), "{body}");
        assert!(body.contains("U.H.hook(15, '{' || '\"G_CALLS\":' || U.H.j(to_char(g_calls)) || ',' || '\"G_LAST\":' || U.H.j(to_char(g_last)) || '}'); g_calls := 10;"), "{body}");
    }

    #[test]
    fn tells_what_the_login_lacks() {
        let row = |cells: [&str; 7]| vec![cells.iter().map(|c| Some(c.to_string())).collect()];
        let ready = row(["1", "1", "1", "2", "SYSTEM", "SYSTEM", "0"]);
        let all = Oracle.requirements(&[vec![], vec![], ready]);
        assert!(all.iter().all(|r| r.met), "{all:?}");

        let bare = row(["0", "1", "0", "0", "Ann", "USERS", "0"]);
        let all = Oracle.requirements(&[vec![], vec![], bare]);
        assert_eq!(
            all[0].copy.as_deref(),
            Some("GRANT CREATE TABLE TO \"Ann\";\nALTER USER \"Ann\" QUOTA 10M ON USERS;")
        );
        assert_eq!(
            all[1].copy.as_deref(),
            Some("GRANT CREATE ANY PROCEDURE, DROP ANY PROCEDURE TO \"Ann\";")
        );
        assert!(!all[0].met && !all[1].met);

        let own = row(["1", "1", "1", "0", "HYDRO", "HYDRO_DATA", "1"]);
        assert!(
            Oracle
                .requirements(&[vec![], vec![], own])
                .iter()
                .all(|r| r.met)
        );
    }

    #[test]
    fn calls_with_outs_and_results() {
        let program = Program {
            source: String::new(),
            parameters: vec![
                Parameter {
                    name: "P_CODE".into(),
                    data_type: "VARCHAR2".into(),
                    output: false,
                    has_default: false,
                    table: false,
                },
                Parameter {
                    name: "P_COUNT".into(),
                    data_type: "NUMBER".into(),
                    output: true,
                    has_default: false,
                    table: false,
                },
            ],
            stops: vec![],
            setup: vec![],
            cleanup: vec![],
            copy: "\"HYDRO\".\"WDS_DEBUG_X\"".into(),
            id: "X".into(),
            object: "\"SYSTEM\".\"WDS_H_X\"".into(),
            api: String::new(),
            returns: None,
            fires: None,
        };
        let calls = Oracle.call(&program, &[Some("'ZZ999'".into()), None], true);
        assert_eq!(
            calls[0],
            "declare\n  v2 number;\nbegin\n  \"HYDRO\".\"WDS_DEBUG_X\"(\"P_CODE\" => 'ZZ999', \"P_COUNT\" => v2);\n  \"SYSTEM\".\"WDS_H_X\".set_outs('{' || '\"P_COUNT\":' || \"SYSTEM\".\"WDS_H_X\".j(to_char(v2)) || '}');\n  rollback;\nend;"
        );
        assert!(calls[1].contains("json_value(o, '$.\"P_COUNT\"') as \"P_COUNT\""));
        assert_eq!(
            Oracle.state(&program),
            "select arrived, line, paused, vars from \"SYSTEM\".\"WDS_S_X\""
        );
    }
}
