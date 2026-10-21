//! Debugging procedures, the same for every dialect that has it: the
//! dialect's [`Debugger`] makes a debug copy of a procedure whose statements
//! first tell where they are and what the variables hold, then wait while
//! paused. A second connection reads that and tells them to go on.

use crate::Row;
use crate::scripts::Reads;

/// A parameter of the procedure being debugged.
#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub data_type: String,
    pub output: bool,
    /// It has a default, so it can be left out.
    pub has_default: bool,
    /// Table-valued: it cannot be given a value here.
    pub table: bool,
}

/// What a debug run needs, made from the procedure's definition.
#[derive(Debug, Clone)]
pub struct Program {
    /// The procedure's source as the debugger shows it; lines count from 1.
    pub source: String,
    pub parameters: Vec<Parameter>,
    /// The lines a statement starts on: where it can stop.
    pub stops: Vec<usize>,
    /// Run first, on the connection that runs the procedure: the helper
    /// tables, the hook and the debug copy.
    pub setup: Vec<String>,
    /// Run last, whatever happened: drops the debug copy.
    pub cleanup: Vec<String>,
    /// The debug copy, as the call names it.
    pub copy: String,
    /// What the helpers' names end with, unique to the run.
    pub id: String,
}

/// How a paused statement goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    /// To the next statement.
    Step,
    /// To the next breakpoint.
    Continue,
    /// Ends the run.
    Stop,
}

/// Where the run is, as its hook last told.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// How many statements have started; a step waits for this to grow.
    pub arrived: u64,
    pub line: usize,
    pub paused: bool,
    /// The variables in scope and what they hold, NULL as `None`.
    pub variables: Vec<(String, Option<String>)>,
}

pub trait Debugger: Sync {
    /// What [`Self::program`] reads. Takes the schema and the procedure.
    fn reads(&self, schema: &str, name: &str) -> Reads;
    /// The debug program, its helpers named with `id`. `Err` says why the
    /// procedure cannot be debugged.
    fn program(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        id: &str,
    ) -> Result<Program, String>;
    /// The statements that call the debug copy with the parameters' values,
    /// each SQL as typed; `None` gives its default, else NULL. When
    /// `rollback`, in a transaction rolled back after. The last of them may fail: the ones
    /// after it still run.
    fn call(&self, program: &Program, values: &[Option<String>], rollback: bool) -> Vec<String>;
    /// One row of [`State`]; run on the controlling connection.
    fn state(&self, program: &Program) -> String;
    fn parse_state(&self, rows: &[Row]) -> Option<State>;
    /// Tells the statement paused after `arrived` started to go on, with the
    /// breakpoints from then on; also sets them before the run.
    fn resume(&self, program: &Program, how: Resume, arrived: u64, breakpoints: &[usize])
    -> String;
    /// Sets the breakpoints while the run goes on.
    fn breakpoints(&self, program: &Program, breakpoints: &[usize]) -> String;
    /// What an error says when the run was stopped.
    fn stopped(&self) -> &'static str;
}

/// `value` as a string of a JSON object's values by key, in order; `None`
/// when it is not one. Values that are not strings are kept as written.
pub fn json_object(text: &str) -> Option<Vec<(String, Option<String>)>> {
    let mut chars = text.trim().chars().peekable();
    let mut pairs = Vec::new();
    if chars.next()? != '{' {
        return None;
    }
    let string = |chars: &mut std::iter::Peekable<std::str::Chars>| -> Option<String> {
        let mut out = String::new();
        loop {
            match chars.next()? {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'u' => {
                        let hex: String = (0..4).filter_map(|_| chars.next()).collect();
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    }
                    other => out.push(other),
                },
                other => out.push(other),
            }
        }
    };
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ',') {
            chars.next();
        }
        match chars.next()? {
            '}' => return Some(pairs),
            '"' => {}
            _ => return None,
        }
        let key = string(&mut chars)?;
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ':') {
            chars.next();
        }
        let value = if chars.peek() == Some(&'"') {
            chars.next();
            Some(string(&mut chars)?)
        } else {
            let mut raw = String::new();
            while let Some(c) = chars.peek().copied() {
                if c == ',' || c == '}' {
                    break;
                }
                raw.push(c);
                chars.next();
            }
            let raw = raw.trim().to_owned();
            (raw != "null").then_some(raw)
        };
        pairs.push((key, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json_objects() {
        assert_eq!(
            json_object(r#"{"@code":"DA001","@n":null,"@x":12,"@s":"a\"bé"}"#).unwrap(),
            [
                ("@code".to_owned(), Some("DA001".to_owned())),
                ("@n".to_owned(), None),
                ("@x".to_owned(), Some("12".to_owned())),
                ("@s".to_owned(), Some("a\"bé".to_owned())),
            ]
        );
        assert_eq!(json_object("{}").unwrap(), []);
        assert!(json_object("[1]").is_none());
    }
}
