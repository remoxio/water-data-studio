//! The MySQL and MariaDB debugger. Its debug copy of a procedure calls, before
//! each statement, a hook procedure that records the line and the variables
//! in scope as JSON in a MEMORY table and waits while paused; `ROW_COUNT()`
//! is saved first and read from there. MEMORY tables are
//! not transactional, so the controlling connection sees the state at once
//! and the hook sees its orders, in a transaction too. The copy, the hook and
//! the tables are of the procedure's database, and are dropped after.
//!
//! A function may not call the hook, so its copy is a procedure: RETURN sets
//! an OUT parameter and leaves the body's block.

use super::MySql;
use super::ddl::quote_ident;
use crate::debugger::{Debugger, Parameter, Program, Resume, Routine, State, json_object};
use crate::scripts::Reads;
use crate::tree::text;
use crate::{Folder, Row};

const STOPPED: &str = "Stopped in the debugger.";

/// One row: the body, its sql_mode, security, and a function's result type.
/// Takes the database, the routine, and PROCEDURE or FUNCTION.
const DEFINITION: &str = "\
select routine_definition, sql_mode, security_type, dtd_identifier from information_schema.routines
where routine_schema = ? and routine_name = ? and routine_type = ?";

/// (mode, name, type), in order; a function's have no mode. Takes the
/// database, the routine, and PROCEDURE or FUNCTION.
const PARAMETERS: &str = "\
select parameter_mode, parameter_name, dtd_identifier from information_schema.parameters
where specific_schema = ? and specific_name = ? and routine_type = ?
and ordinal_position > 0
order by ordinal_position";

/// The OUT parameter of a function's copy, and the label of its body.
const RESULT: &str = "wds__result";
const BODY: &str = "wds__body";

impl Debugger for MySql {
    fn debugs(&self, folder: Folder) -> bool {
        matches!(folder, Folder::Procedures | Folder::Functions)
    }

    fn reads(&self, routine: &Routine) -> Reads {
        let kind = if routine.function {
            "FUNCTION"
        } else {
            "PROCEDURE"
        };
        let read = vec![
            routine.schema.clone(),
            routine.name.clone(),
            kind.to_owned(),
        ];
        vec![(DEFINITION, read.clone()), (PARAMETERS, read)]
    }

    fn program(&self, routine: &Routine, rows: &[Vec<Row>], id: &str) -> Result<Program, String> {
        let (schema, name) = (routine.schema.as_str(), routine.name.as_str());
        let row = rows
            .first()
            .and_then(|rows| rows.first())
            .ok_or_else(|| format!("{schema}.{name} is not there."))?;
        let body = text(row, 0);
        if body.trim().is_empty() {
            return Err(format!(
                "The definition of {schema}.{name} cannot be read: it needs SHOW ROUTINE, or to be its definer."
            ));
        }
        let (sql_mode, security) = (text(row, 1), text(row, 2));
        let returns = routine.function.then(|| text(row, 3));
        // A function's parameters have no mode: IN.
        let mode = |row: &Row| {
            Some(text(row, 0))
                .filter(|m| !m.is_empty())
                .unwrap_or("IN".into())
        };
        let parameters: Vec<Parameter> = rows
            .get(1)
            .map(|rows| {
                rows.iter()
                    .map(|row| Parameter {
                        name: text(row, 1),
                        data_type: text(row, 2),
                        output: mode(row) != "IN",
                        has_default: false,
                        table: false,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let list: Vec<String> = parameters
            .iter()
            .zip(rows.get(1).into_iter().flatten())
            .map(|(p, row)| format!("{} {} {}", mode(row), quote_ident(&p.name), p.data_type))
            .collect();
        let shown_list: Vec<String> = parameters
            .iter()
            .map(|p| format!("{} {}", quote_ident(&p.name), p.data_type))
            .collect();
        let mut copy_list = list.clone();
        if let Some(returns) = &returns {
            copy_list.push(format!("OUT {} {returns}", quote_ident(RESULT)));
        }
        let header = |name: &str| format!("CREATE PROCEDURE {}({})\n", name, copy_list.join(", "));
        let source = match &returns {
            Some(returns) => format!(
                "CREATE FUNCTION {}({}) RETURNS {returns}\n{body}",
                quote_ident(name),
                shown_list.join(", ")
            ),
            None => format!(
                "CREATE PROCEDURE {}({})\n{body}",
                quote_ident(name),
                list.join(", ")
            ),
        };
        let db = quote_ident(schema);
        let copy = format!("{db}.{}", quote_ident(&format!("wds_debug_{id}")));
        let hook = format!("{db}.{}", quote_ident(&format!("wds_hook_{id}")));
        let state = format!("{db}.{}", quote_ident(&format!("wds_state_{id}")));
        let control = format!("{db}.{}", quote_ident(&format!("wds_control_{id}")));
        // The body starts on line 2, after the header.
        let instrumented = instrument(&body, 1, &hook, &parameters, returns.is_some())?;
        Ok(Program {
            source,
            parameters,
            stops: instrumented.stops,
            setup: vec![
                format!(
                    "create table {state} (id int primary key, line int, paused int, \
                     arrived int, vars varchar(10000)) engine = memory default charset = utf8mb4"
                ),
                format!("insert into {state} values (1, 0, 0, 0, null)"),
                format!(
                    "create table {control} (id int primary key, mode varchar(10), resume int, \
                     breakpoints varchar(4000)) engine = memory"
                ),
                format!("insert into {control} values (1, 'step', 0, ',')"),
                format!(
                    "create procedure {hook}(p_line int, p_vars text)
begin
  declare v_arrived int;
  declare v_mode varchar(10);
  declare v_resume int;
  declare v_breakpoints varchar(4000);
  update {state} set line = p_line, vars = left(p_vars, 10000), arrived = arrived + 1 where id = 1;
  select arrived into v_arrived from {state} where id = 1;
  select mode, breakpoints into v_mode, v_breakpoints from {control} where id = 1;
  if v_mode = 'stop' then
    signal sqlstate '45000' set message_text = '{STOPPED}';
  end if;
  if v_mode = 'step' or locate(concat(',', p_line, ','), v_breakpoints) > 0 then
    update {state} set paused = 1 where id = 1;
    waiting: loop
      select mode, resume into v_mode, v_resume from {control} where id = 1;
      if v_mode = 'stop' or v_resume >= v_arrived then
        leave waiting;
      end if;
      do sleep(0.05);
    end loop;
    update {state} set paused = 0 where id = 1;
    if v_mode = 'stop' then
      signal sqlstate '45000' set message_text = '{STOPPED}';
    end if;
  end if;
end"
                ),
                format!("set session sql_mode = '{}'", sql_mode.replace('\'', "''")),
                format!(
                    "{}SQL SECURITY {security}\n{}",
                    header(&copy),
                    instrumented.body
                ),
            ],
            cleanup: vec![
                format!("drop procedure if exists {copy}"),
                format!("drop procedure if exists {hook}"),
                format!("drop table if exists {state}, {control}"),
            ],
            copy,
            id: id.to_owned(),
            object: String::new(),
            api: String::new(),
            returns,
            fires: None,
        })
    }

    fn call(&self, program: &Program, values: &[Option<String>], rollback: bool) -> Vec<String> {
        let mut statements = Vec::new();
        if rollback {
            statements.push("start transaction".to_owned());
        }
        let mut arguments = Vec::new();
        let mut shown = Vec::new();
        for (ix, (parameter, value)) in program.parameters.iter().zip(values).enumerate() {
            let value = value
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or("NULL");
            if parameter.output {
                let variable = format!("@wds_{}", ix + 1);
                statements.push(format!("set {variable} = {value}"));
                arguments.push(variable.clone());
                shown.push(format!("{variable} as {}", quote_ident(&parameter.name)));
            } else {
                arguments.push(value.to_owned());
            }
        }
        if program.returns.is_some() {
            statements.push("set @wds_result = NULL".into());
            arguments.push("@wds_result".into());
            shown = vec!["@wds_result as `Return Value`".into()];
        }
        statements.push(format!("call {}({})", program.copy, arguments.join(", ")));
        if !shown.is_empty() {
            statements.push(format!("select {}", shown.join(", ")));
        }
        if rollback {
            statements.push("rollback".to_owned());
        }
        statements
    }

    fn state(&self, program: &Program) -> String {
        format!(
            "select arrived, line, paused, vars from {} where id = 1",
            program.copy.replace(
                &format!("wds_debug_{}", program.id),
                &format!("wds_state_{}", program.id)
            )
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
            "update {} set mode = '{mode}', resume = {arrived}, breakpoints = '{}' where id = 1",
            control(program),
            breakpoint_list(breakpoints)
        )
    }

    fn breakpoints(&self, program: &Program, breakpoints: &[usize]) -> String {
        format!(
            "update {} set breakpoints = '{}' where id = 1",
            control(program),
            breakpoint_list(breakpoints)
        )
    }

    fn stopped(&self) -> &'static str {
        STOPPED
    }
}

fn control(program: &Program) -> String {
    program.copy.replace(
        &format!("wds_debug_{}", program.id),
        &format!("wds_control_{}", program.id),
    )
}

fn breakpoint_list(lines: &[usize]) -> String {
    let lines: String = lines.iter().map(|line| format!("{line},")).collect();
    format!(",{lines}")
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Quoted,
    String,
    Number,
    Variable,
    Comment,
    Space,
    Symbol,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    at: usize,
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

fn tokens(sql: &str) -> Vec<Token<'_>> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let (mut at, mut line) = (0, 1);
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
    while at < bytes.len() {
        let b = bytes[at];
        let start = at;
        let kind = if b.is_ascii_whitespace() {
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            Kind::Space
        } else if b == b'#'
            || (sql[at..].starts_with("--")
                && bytes.get(at + 2).is_none_or(|c| c.is_ascii_whitespace()))
        {
            at = sql[at..].find('\n').map_or(bytes.len(), |end| at + end);
            Kind::Comment
        } else if sql[at..].starts_with("/*") {
            at = sql[at + 2..]
                .find("*/")
                .map_or(bytes.len(), |end| at + end + 4);
            Kind::Comment
        } else if b == b'\'' || b == b'"' {
            at += 1;
            while at < bytes.len() {
                if bytes[at] == b'\\' {
                    at += 2;
                    continue;
                }
                if bytes[at] == b {
                    if bytes.get(at + 1) == Some(&b) {
                        at += 2;
                        continue;
                    }
                    at += 1;
                    break;
                }
                at += 1;
            }
            Kind::String
        } else if b == b'`' {
            at += 1;
            while at < bytes.len() {
                if bytes[at] == b'`' {
                    if bytes.get(at + 1) == Some(&b'`') {
                        at += 2;
                        continue;
                    }
                    at += 1;
                    break;
                }
                at += 1;
            }
            Kind::Quoted
        } else if b == b'@' {
            at += 1;
            while at < bytes.len() && (word(bytes[at]) || bytes[at] == b'@' || bytes[at] == b'.') {
                at += 1;
            }
            Kind::Variable
        } else if b.is_ascii_digit() {
            while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'.') {
                at += 1;
            }
            Kind::Number
        } else if word(b) {
            while at < bytes.len() && word(bytes[at]) {
                at += 1;
            }
            Kind::Word
        } else {
            at += sql[at..].chars().next().map_or(1, char::len_utf8);
            Kind::Symbol
        };
        let at_end = at.min(bytes.len());
        tokens.push(Token {
            kind,
            text: &sql[start..at_end],
            at: start,
            line,
        });
        line += sql[start..at_end].matches('\n').count();
        at = at_end;
    }
    tokens
}

/// A local variable: its name and type.
#[derive(Debug, Clone)]
struct Variable {
    name: String,
    data_type: String,
}

#[derive(Debug, Clone)]
enum Node {
    /// From token `start` to its `;`.
    Statement { start: usize },
    /// DECLAREs: variables (none for cursors, conditions and handlers), or
    /// a handler's statement.
    Declare {
        variables: Vec<Variable>,
        handler: Option<Box<Node>>,
    },
    /// BEGIN … END, its DECLAREs first.
    Block { body: Vec<Node> },
    /// IF, CASE, WHILE, REPEAT or LOOP: their lists, and for WHILE and
    /// REPEAT where the last statement of the body ends.
    Compound {
        start: usize,
        lists: Vec<Vec<Node>>,
        /// Before END WHILE or UNTIL; with a condition on the counts.
        counts_at: Option<usize>,
    },
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    sig: Vec<usize>,
    at: usize,
}

impl<'a> Parser<'a> {
    fn token(&self, ix: usize) -> Option<&Token<'a>> {
        self.sig.get(ix).map(|&t| &self.tokens[t])
    }

    fn peek(&self) -> Option<&Token<'a>> {
        self.token(self.at)
    }

    fn expect(&mut self, word: &str) -> Result<(), String> {
        if self.peek().is_some_and(|t| t.is(word)) {
            self.at += 1;
            Ok(())
        } else {
            let line = self.peek().map_or(0, |t| t.line);
            Err(format!("Line {line}: {word} was expected."))
        }
    }

    /// Statements up to END, ELSEIF, ELSE, WHEN or UNTIL.
    fn list(&mut self) -> Result<Vec<Node>, String> {
        let mut nodes = Vec::new();
        while let Some(token) = self.peek() {
            if ["END", "ELSEIF", "ELSE", "WHEN", "UNTIL"]
                .iter()
                .any(|w| token.is(w))
            {
                break;
            }
            nodes.push(self.node()?);
        }
        Ok(nodes)
    }

    fn node(&mut self) -> Result<Node, String> {
        let start = self.at;
        // label: BEGIN, LOOP, WHILE or REPEAT.
        if self.token(self.at + 1).is_some_and(|t| t.symbol(":"))
            && self
                .peek()
                .is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Quoted))
        {
            self.at += 2;
        }
        let token = *self.peek().ok_or("The body ends early.")?;
        let word = token.text.to_ascii_uppercase();
        match word.as_str() {
            "BEGIN" if token.kind == Kind::Word => {
                self.at += 1;
                if self.peek().is_some_and(|t| t.is("NOT")) {
                    self.at += 2;
                }
                let body = self.list()?;
                self.expect("END")?;
                self.end_of_compound();
                Ok(Node::Block { body })
            }
            "IF" => {
                self.at += 1;
                let mut lists = Vec::new();
                self.condition("THEN")?;
                lists.push(self.list()?);
                while self.peek().is_some_and(|t| t.is("ELSEIF")) {
                    self.at += 1;
                    self.condition("THEN")?;
                    lists.push(self.list()?);
                }
                if self.peek().is_some_and(|t| t.is("ELSE")) {
                    self.at += 1;
                    lists.push(self.list()?);
                }
                self.expect("END")?;
                self.expect("IF")?;
                self.end_of_compound();
                Ok(Node::Compound {
                    start,
                    lists,
                    counts_at: None,
                })
            }
            "CASE" => {
                self.at += 1;
                // CASE value WHEN …, or CASE WHEN condition ….
                self.condition("WHEN").ok();
                let mut lists = Vec::new();
                loop {
                    self.condition("THEN")?;
                    lists.push(self.list()?);
                    if self.peek().is_some_and(|t| t.is("WHEN")) {
                        self.at += 1;
                        continue;
                    }
                    break;
                }
                if self.peek().is_some_and(|t| t.is("ELSE")) {
                    self.at += 1;
                    lists.push(self.list()?);
                }
                self.expect("END")?;
                self.expect("CASE")?;
                self.end_of_compound();
                Ok(Node::Compound {
                    start,
                    lists,
                    counts_at: None,
                })
            }
            "WHILE" => {
                self.at += 1;
                let condition = self.at;
                self.condition("DO")?;
                let counts = self.reads_counts(condition, self.at);
                let body = self.list()?;
                let counts_at = counts.then_some(self.at);
                self.expect("END")?;
                self.expect("WHILE")?;
                self.end_of_compound();
                Ok(Node::Compound {
                    start,
                    lists: vec![body],
                    counts_at,
                })
            }
            "REPEAT" => {
                self.at += 1;
                let body = self.list()?;
                let until = self.at;
                self.expect("UNTIL")?;
                let condition = self.at;
                self.condition("END")?;
                let counts_at = self.reads_counts(condition, self.at).then_some(until);
                self.at -= 1;
                self.expect("END")?;
                self.expect("REPEAT")?;
                self.end_of_compound();
                Ok(Node::Compound {
                    start,
                    lists: vec![body],
                    counts_at,
                })
            }
            "LOOP" => {
                self.at += 1;
                let body = self.list()?;
                self.expect("END")?;
                self.expect("LOOP")?;
                self.end_of_compound();
                Ok(Node::Compound {
                    start,
                    lists: vec![body],
                    counts_at: None,
                })
            }
            "DECLARE" => self.declare(),
            _ => {
                self.at = start;
                self.statement();
                Ok(Node::Statement { start })
            }
        }
    }

    /// Past an END's label and `;`.
    fn end_of_compound(&mut self) {
        if self
            .peek()
            .is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Quoted) && !t.symbol(";"))
            && !self.peek().is_some_and(|t| {
                ["END", "ELSEIF", "ELSE", "WHEN", "UNTIL"]
                    .iter()
                    .any(|w| t.is(w))
            })
        {
            self.at += 1;
        }
        if self.peek().is_some_and(|t| t.symbol(";")) {
            self.at += 1;
        }
    }

    /// To and past `word` (THEN, DO, WHEN, END), CASE … END within it skipped.
    fn condition(&mut self, word: &str) -> Result<(), String> {
        let start = self.at;
        let (mut depth, mut cases) = (0usize, 0usize);
        while let Some(token) = self.peek() {
            if depth == 0 && cases == 0 && token.is(word) {
                self.at += 1;
                return Ok(());
            }
            if token.symbol("(") {
                depth += 1;
            } else if token.symbol(")") {
                depth = depth.saturating_sub(1);
            } else if token.is("CASE") {
                cases += 1;
            } else if token.is("END") && cases > 0 {
                cases -= 1;
            } else if token.symbol(";") && depth == 0 {
                break;
            }
            self.at += 1;
        }
        self.at = start;
        Err(format!("{word} was expected."))
    }

    fn reads_counts(&self, from: usize, to: usize) -> bool {
        (from..to).any(|ix| self.token(ix).is_some_and(|t| t.is("ROW_COUNT")))
    }

    /// Past the `;` of the statement at `start`, or the body's end.
    fn statement_end(&self, start: usize) -> usize {
        let mut depth = 0usize;
        let mut ix = start;
        while let Some(token) = self.token(ix) {
            ix += 1;
            if token.symbol("(") {
                depth += 1;
            } else if token.symbol(")") {
                depth = depth.saturating_sub(1);
            } else if token.symbol(";") && depth == 0 {
                break;
            }
        }
        ix
    }

    /// To and past its `;`.
    fn statement(&mut self) {
        let mut depth = 0usize;
        while let Some(&token) = self.peek() {
            self.at += 1;
            if token.symbol("(") {
                depth += 1;
            } else if token.symbol(")") {
                depth = depth.saturating_sub(1);
            } else if token.symbol(";") && depth == 0 {
                return;
            }
        }
    }

    /// DECLARE name[, name] type [DEFAULT …]; cursors, conditions and
    /// handlers, whose statement is skipped, declare no variable.
    fn declare(&mut self) -> Result<Node, String> {
        self.at += 1;
        let first = *self.peek().ok_or("DECLARE ends early.")?;
        if ["CONTINUE", "EXIT", "UNDO"].iter().any(|w| first.is(w)) {
            // … HANDLER FOR conditions statement.
            while let Some(t) = self.peek() {
                if t.is("FOR") {
                    break;
                }
                self.at += 1;
            }
            self.at += 1;
            // The conditions: NOT FOUND, SQLSTATE [VALUE] 'code', or one word
            // or number; then the handler's statement.
            loop {
                match self.peek() {
                    Some(t) if t.is("NOT") => self.at += 2,
                    Some(t) if t.is("SQLSTATE") => {
                        self.at += 1;
                        if self.peek().is_some_and(|t| t.is("VALUE")) {
                            self.at += 1;
                        }
                        self.at += 1;
                    }
                    _ => self.at += 1,
                }
                if self.peek().is_some_and(|t| t.symbol(",")) {
                    self.at += 1;
                } else {
                    break;
                }
            }
            let handler = self.node()?;
            return Ok(Node::Declare {
                variables: Vec::new(),
                handler: Some(Box::new(handler)),
            });
        }
        let mut names = Vec::new();
        while let Some(t) = self.peek() {
            names.push(unquote(t.text));
            self.at += 1;
            if self.peek().is_some_and(|t| t.symbol(",")) {
                self.at += 1;
            } else {
                break;
            }
        }
        let kind = self.peek().copied();
        let type_start = self.at;
        self.statement();
        if kind.is_some_and(|t| t.is("CURSOR") || t.is("CONDITION")) {
            return Ok(Node::Declare {
                variables: Vec::new(),
                handler: None,
            });
        }
        let mut type_words = Vec::new();
        for ix in type_start..self.at {
            let t = self.token(ix).expect("in the statement");
            if t.is("DEFAULT") || t.symbol(";") {
                break;
            }
            type_words.push(t.text);
        }
        let data_type = type_words.join(" ");
        Ok(Node::Declare {
            handler: None,
            variables: names
                .into_iter()
                .map(|name| Variable {
                    name,
                    data_type: data_type.clone(),
                })
                .collect(),
        })
    }
}

fn unquote(name: &str) -> String {
    name.strip_prefix('`')
        .and_then(|n| n.strip_suffix('`'))
        .map_or_else(|| name.to_owned(), |n| n.replace("``", "`"))
}

struct Instrumented {
    body: String,
    stops: Vec<usize>,
}

/// The body with its hooks; its lines count from `first_line` + 1. A
/// function's RETURN sets [`RESULT`] and leaves.
fn instrument(
    body: &str,
    first_line: usize,
    hook: &str,
    parameters: &[Parameter],
    function: bool,
) -> Result<Instrumented, String> {
    let tokens = tokens(body);
    let sig: Vec<usize> = (0..tokens.len())
        .filter(|&ix| !matches!(tokens[ix].kind, Kind::Space | Kind::Comment))
        .collect();
    let mut parser = Parser { tokens, sig, at: 0 };
    let aggregate = (0..parser.sig.len()).any(|ix| {
        ["FETCH", "GROUP", "NEXT", "ROW"]
            .iter()
            .enumerate()
            .all(|(n, w)| parser.token(ix + n).is_some_and(|t| t.is(w)))
    });
    if aggregate {
        return Err(
            "An aggregate function runs once for each row of a group: it cannot be debugged on its own."
                .into(),
        );
    }
    let node = parser.node()?;
    let parser = parser;
    // The label RETURN leaves: the body block's own, else one given it.
    let label = match (&node, parser.token(1)) {
        (Node::Block { .. }, Some(colon)) if colon.symbol(":") => {
            parser.token(0).map(|t| t.text.to_owned())
        }
        _ => None,
    };
    let byte = |ix: usize| {
        parser
            .sig
            .get(ix)
            .map_or(body.len(), |&t| parser.tokens[t].at)
    };
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut stops = Vec::new();
    let in_scope: Vec<Variable> = parameters
        .iter()
        .map(|p| Variable {
            name: p.name.clone(),
            data_type: p.data_type.clone(),
        })
        .collect();
    let mut walker = Walker {
        parser: &parser,
        hook,
        first_line,
        edits: &mut edits,
        stops: &mut stops,
        byte: &byte,
    };
    let leave = label.clone().unwrap_or_else(|| BODY.to_owned());
    if function {
        let result = quote_ident(RESULT);
        // A handler may not leave the body: its end does, or the next RETURN.
        for (start, handler) in returns_of(&parser, std::slice::from_ref(&node), false) {
            let word = parser.token(start).expect("a RETURN");
            walker.edits.push((
                word.at,
                word.at + word.text.len(),
                format!("BEGIN SET {result} ="),
            ));
            let end = parser.statement_end(start);
            let at = parser
                .token(end - 1)
                .filter(|t| t.symbol(";"))
                .map_or((walker.byte)(end).min(body.trim_end().len()), |t| t.at + 1);
            let semicolon = if parser.token(end - 1).is_some_and(|t| t.symbol(";")) {
                ""
            } else {
                ";"
            };
            let leaving = if handler {
                String::new()
            } else {
                format!(" LEAVE {leave};")
            };
            walker
                .edits
                .push((at, at, format!("{semicolon}{leaving} END;")));
        }
    }
    match &node {
        Node::Block { .. } => {
            if function && label.is_none() {
                walker.edits.push((0, 0, format!("{BODY}: ")));
            }
            walker.nodes(std::slice::from_ref(&node), &in_scope)
        }
        // A body of one statement gets a block for its hook.
        _ => {
            let open = if function {
                format!("{BODY}: BEGIN\n")
            } else {
                "BEGIN\n".into()
            };
            walker.edits.push((0, 0, open));
            walker.nodes(std::slice::from_ref(&node), &in_scope);
            let end = if body.trim_end().ends_with(';') || function {
                "\nEND"
            } else {
                ";\nEND"
            };
            walker.edits.push((body.len(), body.len(), end.into()));
        }
    }
    // What reads the counts the hooks change reads the saved ones.
    for ix in 0..parser.sig.len() {
        let t = parser.token(ix).expect("in range");
        if !t.is("ROW_COUNT") {
            continue;
        }
        let saved = "@__wds_rc";
        let call = parser.token(ix + 1).is_some_and(|t| t.symbol("("))
            && parser.token(ix + 2).is_some_and(|t| t.symbol(")"));
        if call {
            let close = parser.token(ix + 2).expect("checked");
            edits.push((t.at, close.at + 1, saved.into()));
        }
    }
    edits.sort_by_key(|(start, end, _)| (*start, *end));
    let mut out = String::with_capacity(body.len() * 2);
    let mut at = 0;
    for (start, end, text) in edits {
        if start < at {
            continue;
        }
        out.push_str(&body[at..start]);
        out.push_str(&text);
        at = end;
    }
    out.push_str(&body[at..]);
    stops.sort_unstable();
    stops.dedup();
    Ok(Instrumented { body: out, stops })
}

/// The RETURN statements of `nodes`, by their first token, and whether a
/// handler runs it.
fn returns_of(parser: &Parser, nodes: &[Node], handler: bool) -> Vec<(usize, bool)> {
    let mut found = Vec::new();
    for node in nodes {
        match node {
            Node::Statement { start } => {
                if parser.token(*start).is_some_and(|t| t.is("RETURN")) {
                    found.push((*start, handler));
                }
            }
            Node::Block { body } => found.extend(returns_of(parser, body, handler)),
            Node::Compound { lists, .. } => {
                for list in lists {
                    found.extend(returns_of(parser, list, handler));
                }
            }
            Node::Declare {
                handler: Some(statement),
                ..
            } => found.extend(returns_of(parser, std::slice::from_ref(statement), true)),
            Node::Declare { .. } => {}
        }
    }
    found
}

struct Walker<'p, 'a> {
    parser: &'p Parser<'a>,
    hook: &'p str,
    first_line: usize,
    edits: &'p mut Vec<(usize, usize, String)>,
    stops: &'p mut Vec<usize>,
    byte: &'p dyn Fn(usize) -> usize,
}

impl Walker<'_, '_> {
    fn nodes(&mut self, nodes: &[Node], in_scope: &[Variable]) {
        for node in nodes {
            match node {
                Node::Declare { .. } => {}
                Node::Block { body, .. } => {
                    let mut scope = in_scope.to_vec();
                    for node in body {
                        if let Node::Declare { variables, .. } = node {
                            scope.extend(variables.iter().cloned());
                        }
                    }
                    self.nodes(body, &scope);
                }
                Node::Statement { start, .. } => self.hook_before(*start, in_scope),
                Node::Compound {
                    start,
                    lists,
                    counts_at,
                } => {
                    self.hook_before(*start, in_scope);
                    if let Some(at) = counts_at {
                        let at = (self.byte)(*at);
                        self.edits
                            .push((at, at, "SET @__wds_rc = ROW_COUNT();\n".into()));
                    }
                    for list in lists {
                        self.nodes(list, in_scope);
                    }
                }
            }
        }
    }

    fn hook_before(&mut self, start: usize, in_scope: &[Variable]) {
        let Some(token) = self.parser.token(start) else {
            return;
        };
        let line = self.first_line + token.line;
        self.stops.push(line);
        let values: Vec<String> = in_scope
            .iter()
            .map(|v| {
                format!(
                    "'{}', {}",
                    v.name.replace('\'', "''"),
                    display(&quote_ident(&v.name), &v.data_type)
                )
            })
            .collect();
        let vars = if values.is_empty() {
            "NULL".to_owned()
        } else {
            format!("JSON_OBJECT({})", values.join(", "))
        };
        let at = (self.byte)(start);
        self.edits.push((
            at,
            at,
            format!(
                "SET @__wds_rc = ROW_COUNT(); CALL {}({line}, {vars});\n",
                self.hook
            ),
        ));
    }
}

/// The variable as text for the JSON of its values.
fn display(name: &str, data_type: &str) -> String {
    let lower = data_type.to_lowercase();
    let base = lower.split(['(', ' ']).next().unwrap_or_default();
    match base {
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => {
            format!("HEX({name})")
        }
        "bit" => format!("CAST({name} AS UNSIGNED)"),
        "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring"
        | "multipolygon" | "geometrycollection" => format!("ST_AsText({name})"),
        _ => format!("LEFT(CAST({name} AS CHAR), 1000)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "BEGIN
  DECLARE i INT DEFAULT 0;
  DECLARE done, found INT DEFAULT 0;
  DECLARE c CURSOR FOR SELECT code FROM stations;
  DECLARE CONTINUE HANDLER FOR NOT FOUND SET done = 1;
  UPDATE alerts SET acknowledged = 1 WHERE code = p_code;
  SET p_count = ROW_COUNT();
  IF p_count > 0 THEN
    SELECT 'some';
  ELSEIF p_count = 0 THEN
    SELECT 'none';
  ELSE
    SELECT 'what';
  END IF;
  scan: WHILE i < 3 DO
    SET i = i + 1;
  END WHILE scan;
  REPEAT
    SET i = i - 1;
  UNTIL i = 0 END REPEAT;
  CASE WHEN i = 0 THEN SELECT CASE WHEN found THEN 1 ELSE 2 END; ELSE BEGIN END; END CASE;
END";

    #[test]
    fn copies_with_hooks() {
        let parameters = vec![
            Parameter {
                name: "p_code".into(),
                data_type: "char(5)".into(),
                output: false,
                has_default: false,
                table: false,
            },
            Parameter {
                name: "p_count".into(),
                data_type: "int".into(),
                output: true,
                has_default: false,
                table: false,
            },
        ];
        let copy = instrument(BODY, 1, "`db`.`wds_hook_x`", &parameters, false).unwrap();
        println!("{}", copy.body);
        // DECLAREs get none: they must come first.
        assert_eq!(copy.stops, [7, 8, 9, 10, 12, 14, 16, 17, 19, 20, 22]);
        assert!(copy.body.contains("SET p_count = @__wds_rc;"));
        assert!(copy.body.contains("JSON_OBJECT('p_code', LEFT(CAST(`p_code` AS CHAR), 1000), 'p_count', LEFT(CAST(`p_count` AS CHAR), 1000), 'i', LEFT(CAST(`i` AS CHAR), 1000), 'done'"));
        assert!(!copy.body.contains("'c'"), "cursors are not variables");
        // The hooks come after the declarations.
        let first_hook = copy.body.find("CALL `db`.`wds_hook_x`").unwrap();
        assert!(first_hook > copy.body.find("DECLARE CONTINUE HANDLER").unwrap());
    }

    #[test]
    fn a_single_statement_gets_a_block() {
        let copy = instrument("SELECT 1", 1, "h", &[], false).unwrap();
        assert!(copy.body.starts_with("BEGIN\nSET @__wds_rc"));
        assert!(copy.body.ends_with("SELECT 1;\nEND"), "{}", copy.body);
        assert_eq!(copy.stops, [2]);
    }

    #[test]
    fn copies_a_function_as_a_procedure() {
        let body = "BEGIN
  DECLARE v DECIMAL(9,3);
  IF p_cm IS NULL THEN
    RETURN NULL;
  END IF;
  SET v = p_cm / 100;
  RETURN v;
END";
        let copy = instrument(body, 1, "h", &[], true).unwrap();
        assert_eq!(copy.stops, [4, 5, 7, 8]);
        let text = &copy.body;
        assert!(text.starts_with("wds__body: BEGIN"), "{text}");
        assert!(
            text.contains("BEGIN SET `wds__result` = NULL; LEAVE wds__body; END;"),
            "{text}"
        );
        assert!(
            text.contains("BEGIN SET `wds__result` = v; LEAVE wds__body; END;\nEND"),
            "{text}"
        );

        let copy = instrument("RETURN p_cm / 100", 1, "h", &[], true).unwrap();
        assert_eq!(copy.stops, [2]);
        assert!(
            copy.body.starts_with("wds__body: BEGIN\nSET @__wds_rc"),
            "{}",
            copy.body
        );
        assert!(
            copy.body
                .ends_with("BEGIN SET `wds__result` = p_cm / 100; LEAVE wds__body; END;\nEND"),
            "{}",
            copy.body
        );

        let handled = "BEGIN\n  DECLARE EXIT HANDLER FOR SQLEXCEPTION RETURN -1;\n  RETURN 1;\nEND";
        let copy = instrument(handled, 1, "h", &[], true).unwrap();
        assert!(
            copy.body
                .contains("FOR SQLEXCEPTION BEGIN SET `wds__result` = -1; END;"),
            "{}",
            copy.body
        );

        let labelled = "main: BEGIN\n  RETURN 1;\nEND main";
        let copy = instrument(labelled, 1, "h", &[], true).unwrap();
        assert!(copy.body.starts_with("main: BEGIN"), "{}", copy.body);
        assert!(copy.body.contains("LEAVE main; END;"), "{}", copy.body);
    }
}
