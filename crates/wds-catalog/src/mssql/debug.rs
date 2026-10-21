//! The SQL Server debugger. Its debug copy of a procedure runs, before each
//! statement, a hook that saves `@@ROWCOUNT` and `@@ERROR` (the statement
//! reads the saved ones instead), records the line and the variables as JSON
//! in a global temporary table, and waits while paused. The controlling
//! connection reads that table without locks and writes another the hook
//! reads the same way, so neither waits on the other, in a transaction too.
//! The copy is a procedure of the same schema, so names resolve as in the
//! original. A function's copy is a procedure too, since a function may not
//! run the hook: its result comes back in an OUTPUT parameter, or as rows.

use super::SqlServer;
use super::ddl::quote_ident;
use crate::debugger::{Debugger, Parameter, Program, Resume, Routine, State, json_object};
use crate::scripts::Reads;
use crate::tree::text;
use crate::{Folder, Row};

const STOPPED: &str = "Stopped in the debugger.";

/// One row: the definition. Takes the schema and the procedure or function.
const DEFINITION: &str = "\
select m.definition from sys.sql_modules m
join sys.objects o on o.object_id = m.object_id
where o.schema_id = schema_id(?) and o.name = ? and o.type in ('P', 'FN', 'IF', 'TF')";

/// The table types, as `schema.name`: variables of theirs have no value to show.
const TABLE_TYPES: &str = "select schema_name(schema_id) + '.' + name, name from sys.table_types";

impl Debugger for SqlServer {
    fn debugs(&self, folder: Folder) -> bool {
        matches!(folder, Folder::Procedures | Folder::Functions)
    }

    fn reads(&self, routine: &Routine) -> Reads {
        let (schema, name) = (&routine.schema, &routine.name);
        vec![
            (DEFINITION, vec![schema.to_owned(), name.to_owned()]),
            (TABLE_TYPES, vec![]),
        ]
    }

    fn program(&self, routine: &Routine, rows: &[Vec<Row>], id: &str) -> Result<Program, String> {
        let (schema, name) = (routine.schema.as_str(), routine.name.as_str());
        let definition = rows
            .first()
            .and_then(|rows| rows.first())
            .map(|row| text(row, 0))
            .filter(|definition| !definition.trim().is_empty())
            .ok_or_else(|| {
                format!("{schema}.{name} is not there, or its definition is encrypted.")
            })?;
        let table_types: Vec<String> = rows
            .get(1)
            .map(|rows| {
                rows.iter()
                    .flat_map(|row| [text(row, 0), text(row, 1)])
                    .map(|name| name.to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let copy = format!(
            "{}.{}",
            quote_ident(schema),
            quote_ident(&format!("wds_debug_{id}"))
        );
        let instrumented = instrument(&definition, &copy, id, &table_types)?;
        let state = state_table(id);
        let control = control_table(id);
        let hook = hook_procedure(id);
        Ok(Program {
            source: definition,
            parameters: instrumented.parameters,
            returns: instrumented.returns,
            stops: instrumented.stops,
            setup: vec![
                format!(
                    "create table {state} (id int primary key, line int, paused int, \
                     arrived int, vars nvarchar(max));\n\
                     insert into {state} values (1, 0, 0, 0, null);\n\
                     create table {control} (id int primary key, mode varchar(10), \
                     resume int, breakpoints varchar(max));\n\
                     insert into {control} values (1, 'step', 0, ',')"
                ),
                format!(
                    "create procedure {hook} @line int, @vars nvarchar(max) as
begin
  set nocount on;
  declare @arrived int, @mode varchar(10), @breakpoints varchar(max);
  update {state} set line = @line, vars = @vars, @arrived = arrived = arrived + 1 where id = 1;
  select @mode = mode, @breakpoints = breakpoints from {control} with (nolock) where id = 1;
  if @mode = 'stop' begin throw 50000, '{STOPPED}', 1; end
  if @mode = 'step' or charindex(',' + cast(@line as varchar(10)) + ',', @breakpoints) > 0
  begin
    update {state} set paused = 1 where id = 1;
    while 1 = 1
    begin
      select @mode = mode from {control} with (nolock) where id = 1;
      if @mode = 'stop' or (select resume from {control} with (nolock) where id = 1) >= @arrived
        break;
      waitfor delay '00:00:00.050';
    end
    update {state} set paused = 0 where id = 1;
    if @mode = 'stop' begin throw 50000, '{STOPPED}', 1; end
  end
end"
                ),
                instrumented.copy,
            ],
            cleanup: vec![format!("drop procedure if exists {copy}")],
            copy,
            id: id.to_owned(),
            object: String::new(),
            api: String::new(),
            fires: None,
        })
    }

    fn call(&self, program: &Program, values: &[Option<String>], rollback: bool) -> Vec<String> {
        let mut declared = Vec::new();
        let mut passed = Vec::new();
        let mut shown = vec!["@wds_return as [Return Value]".to_owned()];
        for (ix, (parameter, value)) in program.parameters.iter().zip(values).enumerate() {
            // Left empty: its default, else NULL; an OUTPUT one is shown, so
            // it gets a variable.
            let value = match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                Some(value) => value,
                None if parameter.table || (parameter.has_default && !parameter.output) => continue,
                None => "NULL",
            };
            if parameter.output {
                let variable = format!("@wds_{}", ix + 1);
                declared.push(format!(
                    "declare {variable} {} = {value};",
                    parameter.data_type
                ));
                passed.push(format!("{} = {variable} output", parameter.name));
                shown.push(format!("{variable} as {}", quote_ident(&parameter.name)));
            } else {
                passed.push(format!("{} = {value}", parameter.name));
            }
        }
        match program.returns.as_deref() {
            // Its rows are the copy's.
            Some(TABLE) => shown.clear(),
            Some(scalar) => {
                declared.push(format!("declare @wds_result {scalar};"));
                passed.push(format!("{RESULT} = @wds_result output"));
                shown = vec!["@wds_result as [Return Value]".into()];
            }
            None => {}
        }
        let select = if shown.is_empty() {
            String::new()
        } else {
            format!(";\nselect {}", shown.join(", "))
        };
        let call = format!(
            "declare @wds_return int;\n{}exec @wds_return = {} {}{select}",
            declared
                .iter()
                .map(|d| format!("{d}\n"))
                .collect::<String>(),
            program.copy,
            passed.join(", "),
        );
        if rollback {
            vec![
                "begin transaction".into(),
                call,
                "if @@trancount > 0 rollback".into(),
            ]
        } else {
            vec![call]
        }
    }

    fn state(&self, program: &Program) -> String {
        format!(
            "select arrived, line, paused, vars from {} with (nolock) where id = 1",
            state_table(&program.id)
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
            control_table(&program.id),
            breakpoint_list(breakpoints)
        )
    }

    fn breakpoints(&self, program: &Program, breakpoints: &[usize]) -> String {
        format!(
            "update {} set breakpoints = '{}' where id = 1",
            control_table(&program.id),
            breakpoint_list(breakpoints)
        )
    }

    fn stopped(&self) -> &'static str {
        STOPPED
    }
}

/// What a table-valued function's copy returns: its rows.
const TABLE: &str = "TABLE";

/// The OUTPUT parameter of a scalar function's copy.
const RESULT: &str = "@__wds_result";

/// ",3,8,": the hook looks for ",line,".
fn breakpoint_list(lines: &[usize]) -> String {
    let lines: String = lines.iter().map(|line| format!("{line},")).collect();
    format!(",{lines}")
}

fn state_table(id: &str) -> String {
    format!("##wds_state_{id}")
}

fn control_table(id: &str) -> String {
    format!("##wds_control_{id}")
}

fn hook_procedure(id: &str) -> String {
    format!("##wds_hook_{id}")
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Variable,
    Quoted,
    String,
    Number,
    Comment,
    Space,
    Symbol,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: Kind,
    text: &'a str,
    /// Byte offset in the definition.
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
    let mut at = 0;
    let mut line = 1;
    let word =
        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'@' | b'#' | b'$') || b >= 0x80;
    while at < bytes.len() {
        let b = bytes[at];
        let start = at;
        let kind = if b.is_ascii_whitespace() {
            while at < bytes.len() && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            Kind::Space
        } else if sql[at..].starts_with("--") {
            at = sql[at..].find('\n').map_or(bytes.len(), |end| at + end);
            Kind::Comment
        } else if sql[at..].starts_with("/*") {
            // Block comments nest.
            let mut depth = 0;
            while at < bytes.len() {
                if sql[at..].starts_with("/*") {
                    depth += 1;
                    at += 2;
                } else if sql[at..].starts_with("*/") {
                    depth -= 1;
                    at += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    at += 1;
                }
            }
            Kind::Comment
        } else if b == b'\'' || ((b == b'N' || b == b'n') && bytes.get(at + 1) == Some(&b'\'')) {
            at += if b == b'\'' { 1 } else { 2 };
            while at < bytes.len() {
                if bytes[at] == b'\'' {
                    if bytes.get(at + 1) == Some(&b'\'') {
                        at += 2;
                        continue;
                    }
                    at += 1;
                    break;
                }
                at += 1;
            }
            Kind::String
        } else if b == b'[' || b == b'"' {
            let close = if b == b'[' { b']' } else { b'"' };
            at += 1;
            while at < bytes.len() {
                if bytes[at] == close {
                    if bytes.get(at + 1) == Some(&close) {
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
            while at < bytes.len() && word(bytes[at]) {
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
        tokens.push(Token {
            kind,
            text: &sql[start..at],
            at: start,
            line,
        });
        line += sql[start..at].matches('\n').count();
    }
    tokens
}

/// The words a statement starts with. Some also go on statements (SELECT
/// after UNION, SET after UPDATE); [`Parser::continues`] tells those.
const STARTS: &[&str] = &[
    "ALTER",
    "BEGIN",
    "BREAK",
    "BULK",
    "CHECKPOINT",
    "CLOSE",
    "COMMIT",
    "CONTINUE",
    "CREATE",
    "DBCC",
    "DEALLOCATE",
    "DECLARE",
    "DELETE",
    "DENY",
    "DROP",
    "ELSE",
    "END",
    "EXEC",
    "EXECUTE",
    "FETCH",
    "GOTO",
    "GRANT",
    "IF",
    "INSERT",
    "KILL",
    "MERGE",
    "OPEN",
    "PRINT",
    "RAISERROR",
    "RECEIVE",
    "RECONFIGURE",
    "RETURN",
    "REVOKE",
    "ROLLBACK",
    "SAVE",
    "SELECT",
    "SET",
    "SHUTDOWN",
    "THROW",
    "TRUNCATE",
    "UPDATE",
    "USE",
    "WAITFOR",
    "WHILE",
    "WITH",
];

#[derive(Debug, Clone)]
enum Node {
    /// Tokens `start..end`, significant ones only counted.
    Statement {
        start: usize,
        end: usize,
    },
    /// `end_word` is its END.
    Block {
        body: Vec<Node>,
        end_word: usize,
        end: usize,
    },
    If {
        start: usize,
        then: Box<Node>,
        otherwise: Option<Box<Node>>,
    },
    While {
        start: usize,
        condition_end: usize,
        body: Box<Node>,
    },
    Label,
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    /// Indexes of the tokens that are not space or comments.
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

    /// The definition's bytes `from..to`, as its tokens hold them.
    fn text(&self, from: usize, to: usize) -> String {
        self.tokens
            .iter()
            .filter(|t| t.at >= from && t.at < to)
            .map(|t| t.text)
            .collect()
    }

    fn list(&mut self) -> Vec<Node> {
        let mut nodes = Vec::new();
        while let Some(token) = self.peek() {
            if token.is("END") {
                break;
            }
            match self.node() {
                Some(node) => nodes.push(node),
                None => break,
            }
        }
        nodes
    }

    fn node(&mut self) -> Option<Node> {
        while self.peek()?.symbol(";") {
            self.at += 1;
        }
        let token = *self.peek()?;
        let next = self.token(self.at + 1).copied();
        if token.is("END") || token.is("ELSE") {
            return None;
        }
        if token.is("BEGIN")
            && !next.is_some_and(|n| {
                [
                    "TRAN",
                    "TRANSACTION",
                    "DISTRIBUTED",
                    "DIALOG",
                    "CONVERSATION",
                ]
                .iter()
                .any(|w| n.is(w))
            })
        {
            self.at += 1;
            if next.is_some_and(|n| n.is("TRY") || n.is("CATCH")) {
                self.at += 1;
            }
            let body = self.list();
            // END, and TRY or CATCH after it.
            let end_word = self.at;
            self.at += 1;
            if self.peek().is_some_and(|t| t.is("TRY") || t.is("CATCH")) {
                self.at += 1;
            }
            return Some(Node::Block {
                body,
                end_word,
                end: self.at,
            });
        }
        if token.is("IF") || token.is("WHILE") {
            let start = self.at;
            self.at += 1;
            self.expression();
            let condition_end = self.at;
            let body = Box::new(self.node()?);
            if token.is("WHILE") {
                return Some(Node::While {
                    start,
                    condition_end,
                    body,
                });
            }
            while self.peek().is_some_and(|t| t.symbol(";")) {
                self.at += 1;
            }
            let otherwise = if self.peek().is_some_and(|t| t.is("ELSE")) {
                self.at += 1;
                self.node().map(Box::new)
            } else {
                None
            };
            return Some(Node::If {
                start,
                then: body,
                otherwise,
            });
        }
        if token.kind == Kind::Word
            && next.is_some_and(|n| n.symbol(":"))
            && !self.token(self.at + 2).is_some_and(|n| n.symbol(":"))
        {
            self.at += 2;
            return Some(Node::Label);
        }
        let start = self.at;
        self.statement();
        Some(Node::Statement {
            start,
            end: self.at,
        })
    }

    /// An IF's or WHILE's condition: up to the statement after it.
    fn expression(&mut self) {
        let (mut depth, mut cases) = (0usize, 0usize);
        while let Some(token) = self.peek() {
            if depth == 0 && cases == 0 && STARTS.iter().any(|w| token.is(w)) {
                return;
            }
            match () {
                _ if token.symbol("(") => depth += 1,
                _ if token.symbol(")") => depth = depth.saturating_sub(1),
                _ if token.is("CASE") => cases += 1,
                _ if token.is("END") && cases > 0 => cases -= 1,
                _ => {}
            }
            self.at += 1;
        }
    }

    fn statement(&mut self) {
        let (mut depth, mut cases) = (0usize, 0usize);
        // What the statement does, after a WITH; and what of it was seen.
        let mut main = self.peek().map(|t| t.text.to_ascii_uppercase());
        let mut seen: Vec<String> = Vec::new();
        self.at += 1;
        while let Some(token) = self.peek() {
            if token.symbol(";") && depth == 0 {
                self.at += 1;
                return;
            }
            if depth == 0 && cases == 0 {
                if token.is("END") || token.is("ELSE") {
                    return;
                }
                if STARTS.iter().any(|w| token.is(w)) && !self.continues(&mut main, &seen) {
                    return;
                }
                if token.kind == Kind::Word {
                    seen.push(token.text.to_ascii_uppercase());
                }
            }
            match () {
                _ if token.symbol("(") => depth += 1,
                _ if token.symbol(")") => depth = depth.saturating_sub(1),
                _ if token.is("CASE") => cases += 1,
                _ if token.is("END") && cases > 0 => cases -= 1,
                _ => {}
            }
            self.at += 1;
        }
    }

    /// Whether the word at `self.at` goes on the statement rather than
    /// starting one; `main` is what it does, `seen` its words so far.
    fn continues(&self, main: &mut Option<String>, seen: &[String]) -> bool {
        let token = self.peek().expect("a word");
        let word = token.text.to_ascii_uppercase();
        let previous = self
            .token(self.at - 1)
            .map(|t| t.text.to_ascii_uppercase())
            .unwrap_or_default();
        let after = |words: &[&str]| words.contains(&previous.as_str());
        let kind = main.clone().unwrap_or_default();
        let saw = |words: &[&str]| seen.iter().any(|s| words.contains(&s.as_str()));
        match word.as_str() {
            // MERGE goes on to its ";".
            _ if kind == "MERGE" => true,
            "SELECT" => {
                after(&["UNION", "ALL", "EXCEPT", "INTERSECT", "FOR", "AS"])
                    || (matches!(kind.as_str(), "INSERT" | "WITH")
                        && !saw(&["SELECT", "VALUES", "EXEC", "EXECUTE"]))
            }
            "INSERT" | "UPDATE" | "DELETE"
                if kind == "WITH" && !saw(&["INSERT", "UPDATE", "DELETE", "SELECT"]) =>
            {
                *main = Some(word.clone());
                true
            }
            "INSERT" | "UPDATE" | "DELETE" => after(&["FOR", "THEN", "OF", "ON", ","]),
            "SET" => {
                (kind == "UPDATE" && !saw(&["SET"])) || matches!(kind.as_str(), "ALTER" | "CREATE")
            }
            "EXEC" | "EXECUTE" => {
                after(&["WITH"])
                    || (kind == "INSERT" && !saw(&["SELECT", "VALUES", "EXEC", "EXECUTE"]))
            }
            "WITH" => !self.starts_cte(),
            "IF" => matches!(kind.as_str(), "DROP" | "CREATE" | "ALTER"),
            "OPEN" | "CLOSE" => after(&["CURSOR"]),
            _ => false,
        }
    }

    /// WITH name AS ( or WITH name (columns) AS (: a common table expression.
    fn starts_cte(&self) -> bool {
        let at = |n: usize| self.token(self.at + n);
        if at(1).is_some_and(|t| t.is("XMLNAMESPACES")) {
            return true;
        }
        if !at(1).is_some_and(|t| matches!(t.kind, Kind::Word | Kind::Quoted)) {
            return false;
        }
        match at(2) {
            Some(t) if t.is("AS") => at(3).is_some_and(|t| t.symbol("(")),
            Some(t) if t.symbol("(") => true,
            _ => false,
        }
    }
}

/// A declared variable, from where it is in scope (T-SQL's is the rest of
/// the batch).
struct Variable {
    name: String,
    data_type: String,
    /// The significant token after which it is declared.
    from: usize,
}

struct Instrumented {
    copy: String,
    parameters: Vec<Parameter>,
    stops: Vec<usize>,
    /// A function's result: its type, or [`TABLE`].
    returns: Option<String>,
}

/// The debug copy of `definition`, named `copy`, with its hooks.
fn instrument(
    definition: &str,
    copy: &str,
    id: &str,
    table_types: &[String],
) -> Result<Instrumented, String> {
    let tokens = tokens(definition);
    let sig: Vec<usize> = (0..tokens.len())
        .filter(|&ix| !matches!(tokens[ix].kind, Kind::Space | Kind::Comment))
        .collect();
    let mut parser = Parser { tokens, sig, at: 0 };
    let header = header(&mut parser)?;
    let body_start = parser.at;
    let inline = matches!(
        header.function,
        Some(Function {
            result: Returns::Inline,
            ..
        })
    );
    let nodes = if inline { Vec::new() } else { parser.list() };
    let parser = parser;

    let mut variables: Vec<Variable> = header
        .parameters
        .iter()
        .filter(|p| !p.table)
        .map(|p| Variable {
            name: p.name.clone(),
            data_type: p.data_type.clone(),
            from: 0,
        })
        .collect();
    declarations(&parser, &nodes, &mut variables);
    variables.retain(|v| shown(&v.data_type, table_types));

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let byte = |sig_ix: usize| -> usize {
        parser
            .sig
            .get(sig_ix)
            .map_or(definition.len(), |&t| parser.tokens[t].at)
    };
    let byte_end = |sig_ix: usize| -> usize {
        // After the last significant token before `sig_ix`.
        sig_ix
            .checked_sub(1)
            .and_then(|ix| parser.sig.get(ix))
            .map_or(0, |&t| parser.tokens[t].at + parser.tokens[t].text.len())
    };
    // The name: CREATE [OR ALTER] PROCEDURE name.
    edits.push((
        header.name.0,
        header.name.1,
        format!("CREATE PROCEDURE {copy}"),
    ));
    let mut declare =
        "DECLARE @__wds_rc int = 0, @__wds_err int = 0, @__wds_vars nvarchar(max);\n".to_owned();
    let mut returns = None;
    if let Some(function) = &header.function {
        // RETURNS … AS: the procedure's AS, keeping the lines.
        let (from, to) = function.returns;
        let lines = definition[from..to].matches('\n').count();
        edits.push((from, to, format!("AS{}", "\n".repeat(lines.max(1)))));
        match &function.result {
            Returns::Scalar(data_type) => {
                let comma = if header.parameters.is_empty() {
                    ""
                } else {
                    ", "
                };
                edits.push((
                    function.parameters_end,
                    function.parameters_end,
                    format!("{comma}{RESULT} {data_type} OUTPUT"),
                ));
                returns = Some(data_type.clone());
            }
            Returns::Table(variable, definition) => {
                declare.push_str(&format!("DECLARE {variable} TABLE {definition};\n"));
                returns = Some(TABLE.to_owned());
            }
            Returns::Inline => returns = Some(TABLE.to_owned()),
        }
        if inline {
            declare = format!("BEGIN\n{declare}");
        }
        // RETURN gives the result back, then leaves.
        let result = &function.result;
        for (start, end) in returns_of(&parser, &nodes) {
            let word = parser.token(start).expect("a RETURN");
            let leave = if parser.token(end - 1).is_some_and(|t| t.symbol(";")) {
                " RETURN;"
            } else {
                "; RETURN;"
            };
            let (with, after) = match result {
                Returns::Scalar(_) => (format!("SET {RESULT} ="), leave),
                Returns::Table(variable, _) => (format!("SELECT * FROM {variable}; RETURN"), ""),
                Returns::Inline => continue,
            };
            edits.push((word.at, word.at + word.text.len(), with));
            if !after.is_empty() {
                let at = byte_end(end);
                edits.push((at, at, after.into()));
            }
        }
    }
    edits.push((byte(body_start), byte(body_start), declare));
    let mut stops = Vec::new();
    let hook = |sig_ix: usize, stops: &mut Vec<usize>| -> String {
        let line = parser.token(sig_ix).map_or(0, |t| t.line);
        stops.push(line);
        let in_scope: Vec<String> = variables
            .iter()
            .filter(|v| v.from <= sig_ix)
            .map(|v| {
                format!(
                    "{} AS {}",
                    display(&v.name, &v.data_type),
                    quote_ident(&v.name)
                )
            })
            .collect();
        let vars = if in_scope.is_empty() {
            "SET @__wds_vars = NULL;".to_owned()
        } else {
            format!(
                "SET @__wds_vars = (SELECT {} FOR JSON PATH, WITHOUT_ARRAY_WRAPPER, INCLUDE_NULL_VALUES);",
                in_scope.join(", ")
            )
        };
        format!(
            "SELECT @__wds_rc = @@ROWCOUNT, @__wds_err = @@ERROR; {vars} EXEC {} {line}, @__wds_vars;\n",
            hook_procedure(id)
        )
    };
    if inline {
        // RETURN query: the query, after its hook.
        let word = parser
            .token(body_start)
            .ok_or("The function returns nothing.")?;
        let text = hook(body_start, &mut stops);
        edits.push((word.at, word.at + word.text.len(), text));
        let end = definition.trim_end().trim_end_matches(';').len();
        edits.push((end, definition.len(), "\nEND".into()));
    }
    walk(
        &parser, &nodes, &mut edits, &mut stops, &hook, &byte, &byte_end, false,
    );
    // What reads the counts the hooks overwrite reads the saved ones.
    for &t in &parser.sig[body_start.min(parser.sig.len())..] {
        let token = &parser.tokens[t];
        let saved = match token.text.to_ascii_uppercase().as_str() {
            "@@ROWCOUNT" => "@__wds_rc",
            "@@ERROR" => "@__wds_err",
            _ => continue,
        };
        edits.push((token.at, token.at + token.text.len(), saved.into()));
    }
    edits.sort_by_key(|(start, end, _)| (*start, *end));
    let mut copy_text = String::with_capacity(definition.len() * 2);
    let mut at = 0;
    for (start, end, text) in edits {
        if start < at {
            continue;
        }
        copy_text.push_str(&definition[at..start]);
        copy_text.push_str(&text);
        at = end;
    }
    copy_text.push_str(&definition[at..]);
    stops.sort_unstable();
    stops.dedup();
    Ok(Instrumented {
        copy: copy_text,
        parameters: header.parameters,
        stops,
        returns,
    })
}

/// The RETURN statements of `nodes`, as (start, end).
fn returns_of(parser: &Parser, nodes: &[Node]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for node in nodes {
        match node {
            Node::Statement { start, end } => {
                if parser.token(*start).is_some_and(|t| t.is("RETURN")) {
                    found.push((*start, *end));
                }
            }
            Node::Block { body, .. } => found.extend(returns_of(parser, body)),
            Node::If {
                then, otherwise, ..
            } => {
                found.extend(returns_of(parser, std::slice::from_ref(then.as_ref())));
                if let Some(otherwise) = otherwise {
                    found.extend(returns_of(parser, std::slice::from_ref(otherwise.as_ref())));
                }
            }
            Node::While { body, .. } => {
                found.extend(returns_of(parser, std::slice::from_ref(body.as_ref())))
            }
            Node::Label => {}
        }
    }
    found
}

/// Adds the hooks of `nodes`: before each statement, IF and WHILE; a
/// single statement IF or WHILE runs gets a block around it and its hook.
#[allow(clippy::too_many_arguments)]
fn walk(
    parser: &Parser,
    nodes: &[Node],
    edits: &mut Vec<(usize, usize, String)>,
    stops: &mut Vec<usize>,
    hook: &dyn Fn(usize, &mut Vec<usize>) -> String,
    byte: &dyn Fn(usize) -> usize,
    byte_end: &dyn Fn(usize) -> usize,
    wrap: bool,
) {
    for node in nodes {
        let (start, end) = match node {
            Node::Statement { start, end } => (*start, *end),
            Node::If { start, .. } | Node::While { start, .. } => (*start, node_end(node)),
            Node::Block { body, .. } => {
                walk(parser, body, edits, stops, hook, byte, byte_end, false);
                continue;
            }
            Node::Label => continue,
        };
        let before = byte(start);
        let text = hook(start, stops);
        if wrap {
            edits.push((before, before, format!("BEGIN\n{text}")));
            let after = byte_end(end);
            edits.push((after, after, "\nEND\n".into()));
        } else {
            edits.push((before, before, text));
        }
        match node {
            Node::If {
                then, otherwise, ..
            } => {
                walk(
                    parser,
                    std::slice::from_ref(then.as_ref()),
                    edits,
                    stops,
                    hook,
                    byte,
                    byte_end,
                    true,
                );
                if let Some(otherwise) = otherwise {
                    walk(
                        parser,
                        std::slice::from_ref(otherwise.as_ref()),
                        edits,
                        stops,
                        hook,
                        byte,
                        byte_end,
                        true,
                    );
                }
            }
            Node::While {
                start,
                condition_end,
                body,
            } => {
                // A condition on the counts reads those of the body's last
                // statement: saved at its end, inside the loop.
                let reads_counts = (*start..*condition_end).any(|ix| {
                    parser.token(ix).is_some_and(|t| {
                        t.text.eq_ignore_ascii_case("@@ROWCOUNT")
                            || t.text.eq_ignore_ascii_case("@@ERROR")
                    })
                });
                if reads_counts {
                    let close = match body.as_ref() {
                        Node::Block { end_word, .. } => byte(*end_word),
                        other => byte_end(node_end(other)),
                    };
                    edits.push((
                        close,
                        close,
                        "\nSELECT @__wds_rc = @@ROWCOUNT, @__wds_err = @@ERROR;\n".into(),
                    ));
                }
                walk(
                    parser,
                    std::slice::from_ref(body.as_ref()),
                    edits,
                    stops,
                    hook,
                    byte,
                    byte_end,
                    true,
                );
            }
            _ => {}
        }
    }
}

/// The significant token after the node.
fn node_end(node: &Node) -> usize {
    match node {
        Node::Statement { end, .. } | Node::Block { end, .. } => *end,
        Node::If {
            then, otherwise, ..
        } => otherwise
            .as_deref()
            .map_or_else(|| node_end(then), node_end),
        Node::While { body, .. } => node_end(body),
        Node::Label => 0,
    }
}

/// The DECLAREd variables of `nodes`, in order.
fn declarations(parser: &Parser, nodes: &[Node], variables: &mut Vec<Variable>) {
    for node in nodes {
        match node {
            Node::Statement { start, end } => {
                if !parser.token(*start).is_some_and(|t| t.is("DECLARE")) {
                    continue;
                }
                let mut ix = start + 1;
                while ix < *end {
                    let Some(name) = parser.token(ix).filter(|t| t.kind == Kind::Variable) else {
                        break;
                    };
                    let name = name.text.to_owned();
                    ix += 1;
                    if parser.token(ix).is_some_and(|t| t.is("AS")) {
                        ix += 1;
                    }
                    let type_start = ix;
                    let mut depth = 0usize;
                    while ix < *end {
                        let t = parser.token(ix).expect("in the statement");
                        if depth == 0 && (t.symbol(",") || t.symbol("=") || t.symbol(";")) {
                            break;
                        }
                        if t.symbol("(") {
                            depth += 1;
                        } else if t.symbol(")") {
                            depth = depth.saturating_sub(1);
                        }
                        ix += 1;
                    }
                    let data_type = (type_start..ix)
                        .filter_map(|i| parser.token(i))
                        .map(|t| t.text)
                        .collect::<Vec<_>>()
                        .join(" ");
                    variables.push(Variable {
                        name,
                        data_type,
                        from: *end,
                    });
                    // Past a default, to the next variable.
                    let mut depth = 0usize;
                    while ix < *end {
                        let t = parser.token(ix).expect("in the statement");
                        if t.symbol("(") {
                            depth += 1;
                        } else if t.symbol(")") {
                            depth = depth.saturating_sub(1);
                        } else if depth == 0 && t.symbol(",") {
                            ix += 1;
                            break;
                        }
                        ix += 1;
                    }
                }
            }
            Node::Block { body, .. } => declarations(parser, body, variables),
            Node::If {
                then, otherwise, ..
            } => {
                declarations(parser, std::slice::from_ref(then.as_ref()), variables);
                if let Some(otherwise) = otherwise {
                    declarations(parser, std::slice::from_ref(otherwise.as_ref()), variables);
                }
            }
            Node::While { body, .. } => {
                declarations(parser, std::slice::from_ref(body.as_ref()), variables)
            }
            Node::Label => {}
        }
    }
}

/// Whether a variable of the type has a value to show.
fn shown(data_type: &str, table_types: &[String]) -> bool {
    let lower = data_type.to_lowercase();
    let base = lower.split(['(', ' ']).next().unwrap_or_default();
    let unquoted = base.replace(['[', ']'], "");
    !matches!(base, "table" | "cursor") && !table_types.contains(&unquoted)
}

/// The variable as text for the JSON of its values.
fn display(name: &str, data_type: &str) -> String {
    let lower = data_type.to_lowercase();
    let base = lower.split(['(', ' ']).next().unwrap_or_default();
    match base {
        "binary" | "varbinary" | "image" | "timestamp" | "rowversion" => {
            format!("CONVERT(nvarchar(max), {name}, 1)")
        }
        "datetime" | "datetime2" | "smalldatetime" | "date" | "time" => {
            format!("CONVERT(nvarchar(50), {name}, 121)")
        }
        "datetimeoffset" => format!("CONVERT(nvarchar(50), {name}, 127)"),
        "geography" | "geometry" | "hierarchyid" => format!("{name}.ToString()"),
        "sql_variant" => format!("CONVERT(nvarchar(4000), {name})"),
        _ => format!("CONVERT(nvarchar(max), {name})"),
    }
}

struct Header {
    /// The bytes of CREATE … name, which the copy's name replaces.
    name: (usize, usize),
    parameters: Vec<Parameter>,
    function: Option<Function>,
}

/// What a function's header says besides a procedure's.
struct Function {
    /// The bytes from RETURNS to the body.
    returns: (usize, usize),
    /// The byte of the `)` after its parameters.
    parameters_end: usize,
    result: Returns,
}

enum Returns {
    /// A value of the type.
    Scalar(String),
    /// The rows of a table variable: its name, and its columns as written.
    Table(String, String),
    /// The rows of the query it returns.
    Inline,
}

/// CREATE [OR ALTER] PROC[EDURE] name [parameters] [WITH …] AS, or a
/// function's CREATE FUNCTION name (parameters) RETURNS … [AS]: leaves the
/// parser at the body.
fn header(parser: &mut Parser) -> Result<Header, String> {
    let bad = || "This is not a procedure's or function's definition.".to_owned();
    let create = *parser.peek().filter(|t| t.is("CREATE")).ok_or_else(bad)?;
    parser.at += 1;
    if parser.peek().is_some_and(|t| t.is("OR")) {
        parser.at += 2;
    }
    let function = parser.peek().is_some_and(|t| t.is("FUNCTION"));
    if !function
        && !parser
            .peek()
            .is_some_and(|t| t.is("PROC") || t.is("PROCEDURE"))
    {
        return Err(bad());
    }
    parser.at += 1;
    // schema.name, or name: names joined by dots.
    let mut name_end;
    loop {
        let t = *parser
            .peek()
            .filter(|t| matches!(t.kind, Kind::Word | Kind::Quoted))
            .ok_or_else(bad)?;
        name_end = t.at + t.text.len();
        parser.at += 1;
        if !parser.peek().is_some_and(|t| t.symbol(".")) {
            break;
        }
        parser.at += 1;
    }
    if function {
        return function_header(parser, (create.at, name_end));
    }
    let mut parameters = Vec::new();
    let mut depth = 0usize;
    loop {
        let t = *parser.peek().ok_or_else(bad)?;
        if depth == 0 && t.is("AS") {
            parser.at += 1;
            break;
        }
        if t.is("WITH") && depth == 0 {
            if parser
                .token(parser.at + 1)
                .is_some_and(|n| n.is("NATIVE_COMPILATION"))
            {
                return Err("Natively compiled procedures cannot be debugged.".into());
            }
            // Its options, up to the body's AS (EXECUTE AS has one of its own).
            parser.at += 1;
            while let Some(t) = parser.peek() {
                if t.is("AS")
                    && !parser
                        .token(parser.at - 1)
                        .is_some_and(|p| p.is("EXECUTE") || p.is("EXEC"))
                {
                    break;
                }
                parser.at += 1;
            }
            continue;
        }
        if t.symbol("(") {
            depth += 1;
        } else if t.symbol(")") {
            depth = depth.saturating_sub(1);
        }
        if t.kind == Kind::Variable && depth <= 1 {
            parameters.push(parameter(parser));
            continue;
        }
        parser.at += 1;
    }
    Ok(Header {
        name: (create.at, name_end),
        parameters,
        function: None,
    })
}

/// A function's header from its parameters on.
fn function_header(parser: &mut Parser, name: (usize, usize)) -> Result<Header, String> {
    let bad = || "This is not a function's definition.".to_owned();
    if !parser.peek().is_some_and(|t| t.symbol("(")) {
        return Err(bad());
    }
    parser.at += 1;
    let mut parameters = Vec::new();
    let parameters_end = loop {
        let t = *parser.peek().ok_or_else(bad)?;
        if t.symbol(")") {
            parser.at += 1;
            break t.at;
        }
        if t.kind == Kind::Variable {
            parameters.push(parameter(parser));
            continue;
        }
        parser.at += 1;
    };
    let returns = *parser.peek().filter(|t| t.is("RETURNS")).ok_or_else(bad)?;
    parser.at += 1;
    let next = *parser.peek().ok_or_else(bad)?;
    let result = if next.kind == Kind::Variable {
        // RETURNS @t TABLE (columns)
        parser.at += 1;
        if !parser.peek().is_some_and(|t| t.is("TABLE")) {
            return Err(bad());
        }
        parser.at += 1;
        let open = *parser.peek().filter(|t| t.symbol("(")).ok_or_else(bad)?;
        let mut depth = 0usize;
        let close = loop {
            let t = *parser.peek().ok_or_else(bad)?;
            parser.at += 1;
            if t.symbol("(") {
                depth += 1;
            } else if t.symbol(")") {
                depth -= 1;
                if depth == 0 {
                    break t;
                }
            }
        };
        Returns::Table(next.text.to_owned(), parser.text(open.at, close.at + 1))
    } else if next.is("TABLE") {
        parser.at += 1;
        Returns::Inline
    } else {
        let mut words = Vec::new();
        let mut depth = 0usize;
        while let Some(t) = parser.peek().copied() {
            if depth == 0 && (t.is("WITH") || t.is("AS") || t.is("BEGIN") || t.is("RETURN")) {
                break;
            }
            if t.symbol("(") {
                depth += 1;
            } else if t.symbol(")") {
                depth = depth.saturating_sub(1);
            }
            words.push(t.text);
            parser.at += 1;
        }
        Returns::Scalar(
            words
                .join(" ")
                .replace(" ( ", "(")
                .replace(" )", ")")
                .replace(" , ", ","),
        )
    };
    // Its options, up to the body (EXECUTE AS has an AS of its own).
    if parser.peek().is_some_and(|t| t.is("WITH")) {
        while let Some(t) = parser.peek() {
            if t.is("BEGIN") || t.is("RETURN") {
                break;
            }
            if t.is("AS")
                && !parser
                    .token(parser.at - 1)
                    .is_some_and(|p| p.is("EXECUTE") || p.is("EXEC"))
            {
                break;
            }
            parser.at += 1;
        }
    }
    if parser.peek().is_some_and(|t| t.is("AS")) {
        parser.at += 1;
    }
    let body = parser.peek().ok_or_else(bad)?;
    Ok(Header {
        name,
        parameters,
        function: Some(Function {
            returns: (returns.at, body.at),
            parameters_end,
            result,
        }),
    })
}

/// `@name [AS] type [VARYING] [= default] [OUT[PUT]] [READONLY]`, up to its
/// comma.
fn parameter(parser: &mut Parser) -> Parameter {
    let name = parser.peek().expect("a variable").text.to_owned();
    parser.at += 1;
    if parser.peek().is_some_and(|t| t.is("AS")) {
        parser.at += 1;
    }
    let mut type_words = Vec::new();
    let (mut has_default, mut output, mut table) = (false, false, false);
    let mut depth = 0usize;
    let mut in_default = false;
    while let Some(t) = parser.peek().copied() {
        if depth == 0 && (t.symbol(",") || t.is("AS") || t.is("WITH") || t.is("FOR")) {
            break;
        }
        if t.symbol(")") && depth == 0 {
            break;
        }
        if t.symbol("(") {
            depth += 1;
        } else if t.symbol(")") {
            depth -= 1;
        }
        if depth == 0 && t.symbol("=") {
            has_default = true;
            in_default = true;
        } else if depth == 0 && (t.is("OUT") || t.is("OUTPUT")) {
            output = true;
        } else if depth == 0 && t.is("READONLY") {
            table = true;
        } else if !in_default && !t.is("VARYING") {
            type_words.push(t.text);
        }
        parser.at += 1;
    }
    if parser.peek().is_some_and(|t| t.symbol(",")) {
        parser.at += 1;
    }
    Parameter {
        name,
        data_type: type_words
            .join(" ")
            .replace(" ( ", "(")
            .replace(" )", ")")
            .replace(" , ", ","),
        output,
        has_default,
        table,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROC: &str = "create procedure hydro.acknowledge_alerts
    @code char(5),
    @acknowledged int = null output
as
begin
    set nocount on;
    declare @n int = 0, @t table (a int), @when datetime2 = sysdatetime()
    update a
    set acknowledged = 1
    from hydro.alerts a
    where a.code = @code
    set @acknowledged = @@rowcount
    if @acknowledged > 0
        select @n = count(*) from hydro.alerts
    else
    begin
        print 'none'
        return 1
    end
    while @n > 0
        set @n = @n - 1
end;";

    #[test]
    fn copies_with_hooks() {
        let copy = instrument(PROC, "[hydro].[wds_debug_x]", "x", &[]).unwrap();
        println!("{}", copy.copy);
        assert_eq!(copy.stops, [6, 7, 8, 12, 13, 14, 17, 18, 20, 21]);
        assert_eq!(copy.parameters.len(), 2);
        assert_eq!(copy.parameters[0].data_type, "char(5)");
        assert!(copy.parameters[1].output && copy.parameters[1].has_default);
        assert!(
            copy.copy
                .starts_with("CREATE PROCEDURE [hydro].[wds_debug_x]\n    @code char(5)")
        );
        assert!(copy.copy.contains("set @acknowledged = @__wds_rc"));
        assert!(!copy.copy.contains("@@rowcount"));
        // The single statements of IF, ELSE and WHILE are in blocks of their hook.
        assert!(copy.copy.contains("BEGIN\nSELECT @__wds_rc = @@ROWCOUNT"));
        let hooks = copy.copy.matches("EXEC ##wds_hook_x").count();
        assert_eq!(hooks, 10);
        // The table variable has no value to show; the others do.
        assert!(
            copy.copy
                .contains("CONVERT(nvarchar(50), @when, 121) AS [@when]")
        );
        assert!(!copy.copy.contains("[@t]"));
    }

    #[test]
    fn tells_statements_apart() {
        let body = "create procedure p as
insert into t (a) select a from u union all select b from v
select 1
with c as (select 1 x) insert into t select x from c
update t set a = 1 from t join u on u.a = t.a
set @x = 1
declare k cursor for select a from t for update
merge t using u on t.a = u.a when matched then update set a = 1 when not matched then insert (a) values (1);
drop table if exists #t
select case when 1 = 1 then 2 else 3 end
exec p2 @a = 1 with recompile";
        let copy = instrument(body, "p_copy", "y", &[]).unwrap();
        assert_eq!(copy.stops, [2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    }

    #[test]
    fn copies_a_scalar_function_as_a_procedure() {
        let body = "-- the level's colour
create function hydro.level_status (@station_id int, @level decimal(7, 1))
returns varchar(6) with schemabinding, returns null on null input
as
begin
    if @level is null
        return null
    return (select case when @level > 1 then 'red' else 'green' end);
end;";
        let copy = instrument(body, "[hydro].[wds_debug_f]", "f", &[]).unwrap();
        assert_eq!(copy.returns.as_deref(), Some("varchar(6)"));
        assert_eq!(copy.stops, [6, 7, 8]);
        let text = &copy.copy;
        assert!(text.starts_with("-- the level's colour\nCREATE PROCEDURE [hydro].[wds_debug_f] (@station_id int, @level decimal(7, 1), @__wds_result varchar(6) OUTPUT)\nAS\n\nDECLARE @__wds_rc"), "{text}");
        assert!(text.contains("SET @__wds_result = null; RETURN;"), "{text}");
        assert!(text.contains("SET @__wds_result = (select case when @level > 1 then 'red' else 'green' end); RETURN;"), "{text}");
        let call = SqlServer.call(
            &Program {
                source: String::new(),
                parameters: copy.parameters,
                stops: Vec::new(),
                setup: Vec::new(),
                cleanup: Vec::new(),
                copy: "[hydro].[wds_debug_f]".into(),
                id: "f".into(),
                object: String::new(),
                api: String::new(),
                returns: copy.returns,
                fires: None,
            },
            &[Some("1".into()), Some("2.5".into())],
            false,
        );
        assert_eq!(
            call,
            [
                "declare @wds_return int;\ndeclare @wds_result varchar(6);\nexec @wds_return = [hydro].[wds_debug_f] @station_id = 1, @level = 2.5, @__wds_result = @wds_result output;\nselect @wds_result as [Return Value]"
            ]
        );
    }

    #[test]
    fn copies_table_functions_as_procedures() {
        let body = "create function f (@code char(5)) returns @periods table (
    started_at datetime2(0) not null,
    hours int
) as
begin
    insert into @periods (started_at, hours) values (sysdatetime(), 1);
    return;
end";
        let copy = instrument(body, "[dbo].[wds_debug_t]", "t", &[]).unwrap();
        assert_eq!(copy.returns.as_deref(), Some(TABLE));
        assert_eq!(copy.stops, [6, 7]);
        let text = &copy.copy;
        assert!(
            text.contains(
                "DECLARE @periods TABLE (\n    started_at datetime2(0) not null,\n    hours int\n);"
            ),
            "{text}"
        );
        assert!(text.contains("SELECT * FROM @periods; RETURN;"), "{text}");
        assert!(
            text.starts_with(
                "CREATE PROCEDURE [dbo].[wds_debug_t] (@code char(5)) AS\n\n\n\nDECLARE"
            ),
            "{text}"
        );

        let inline =
            "create function g (@status varchar(12)) returns table with schemabinding as return
    select 1 as visible where @status <> 'retired';";
        let copy = instrument(inline, "[dbo].[wds_debug_i]", "i", &[]).unwrap();
        assert_eq!(copy.stops, [1]);
        let text = &copy.copy;
        assert!(
            text.starts_with(
                "CREATE PROCEDURE [dbo].[wds_debug_i] (@status varchar(12)) AS\nBEGIN\nDECLARE"
            ),
            "{text}"
        );
        assert!(text.ends_with("EXEC ##wds_hook_i 1, @__wds_vars;\n\n    select 1 as visible where @status <> 'retired'\nEND"), "{text}");
    }
}
