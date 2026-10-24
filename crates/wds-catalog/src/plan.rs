//! Execution plans: what the server would do to run a statement, as a tree
//! of operators with their estimated costs, and the indexes it misses; or,
//! run, what it did. Each dialect says how its server tells the plan and
//! reads it.

use crate::index::{IndexColumn, IndexDef};
use crate::{Dialect, Quote, Row};

/// How a dialect's server is asked for plans.
pub struct Explain {
    /// Run alone on the window's session first; [`Self::after`] runs after
    /// the script even when it fails.
    pub before: &'static [&'static str],
    pub after: &'static [&'static str],
    /// The script's statements one by one, else its batches.
    pub statements: bool,
    /// The statements it takes, by their first word in lower case; none
    /// for any. Others stop it before anything runs.
    pub only: &'static [&'static str],
    /// What runs for a statement or batch, in order; the rows they return
    /// tell its plan.
    pub wrap: fn(&str) -> Vec<String>,
    /// Each statement or batch runs in a transaction that is rolled back,
    /// whatever happens: what it changes is undone.
    pub transaction: bool,
    /// The plans of a statement or batch (`sql`) from the rows of each
    /// statement [`Self::wrap`] gave.
    pub parse: Parse,
}

/// See [`Explain::parse`].
pub type Parse = fn(sql: &str, rows: &[Vec<Row>]) -> Result<Vec<Statement>, String>;

impl Explain {
    /// Estimated plans, which run nothing: the defaults to build on.
    pub(crate) const ESTIMATED: Explain = Explain {
        before: &[],
        after: &[],
        statements: true,
        only: &[],
        wrap: |sql| vec![sql.to_owned()],
        transaction: false,
        parse: |_, _| Ok(Vec::new()),
    };
}

/// The first column of the first row any statement returned: a plan told
/// as one text.
pub(crate) fn plan_text(rows: &[Vec<Row>]) -> Result<&str, String> {
    rows.iter()
        .flatten()
        .next()
        .and_then(|row| row.first())
        .and_then(|cell| cell.as_deref())
        .ok_or_else(|| "The server returned no plan.".to_owned())
}

/// One statement's plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub text: String,
    /// The estimated cost of all of it, in the server's units.
    pub cost: f64,
    /// `None` for a statement without a plan, such as SET.
    pub root: Option<Operator>,
    pub missing: Vec<MissingIndex>,
    /// How long it ran, where it was run.
    pub time_ms: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Operator {
    /// "Clustered Index Scan", "Hash Join".
    pub name: String,
    /// What else says what it does: "Left Outer Join", "Hashed".
    pub detail: String,
    /// The table, index or function it reads.
    pub object: String,
    pub kind: OperatorKind,
    /// Its own cost and its inputs'.
    pub total_cost: f64,
    /// Estimated, per run of it.
    pub rows: f64,
    /// What it did, where the statement was run.
    pub actual: Option<Actual>,
    /// Everything the server tells of it, in its order.
    pub properties: Vec<(String, String)>,
    /// Its inputs.
    pub children: Vec<Operator>,
}

/// What an operator did when the statement ran.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Actual {
    /// All its runs' rows.
    pub rows: f64,
    /// How many times it ran.
    pub loops: f64,
    /// All its runs' time, its inputs' too, where the server tells it.
    pub time_ms: Option<f64>,
}

impl Operator {
    /// Its cost without its inputs'.
    pub fn own_cost(&self) -> f64 {
        let inputs: f64 = self.children.iter().map(|c| c.total_cost).sum();
        (self.total_cost - inputs).max(0.)
    }
}

/// What an operator's icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperatorKind {
    /// The statement itself: SELECT, INSERT, …
    Result,
    /// Reads all of a table.
    Scan,
    /// Reads all or a range of an index.
    IndexScan,
    /// Finds rows by an index.
    Seek,
    Join,
    Sort,
    Aggregate,
    Filter,
    Compute,
    Hash,
    /// Writes rows.
    Modify,
    #[default]
    Other,
}

/// An index the server, or WDS, finds the statement would be cheaper with.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MissingIndex {
    /// How much cheaper, in percent; `None` where WDS only guesses.
    pub impact: Option<f64>,
    pub schema: String,
    pub table: String,
    /// Compared with `=`, then otherwise, then only read.
    pub equality: Vec<String>,
    pub inequality: Vec<String>,
    pub include: Vec<String>,
}

impl MissingIndex {
    /// The CREATE INDEX that makes it.
    pub fn script(&self, dialect: Dialect) -> String {
        let columns: Vec<String> = self
            .equality
            .iter()
            .chain(&self.inequality)
            .cloned()
            .collect();
        // Upper case beside upper-case names, as Oracle's.
        let prefix = match self.table.chars().any(char::is_lowercase) {
            true => "ix",
            false => "IX",
        };
        let mut name = format!("{prefix}_{}_{}", self.table, columns.join("_"));
        name.retain(|c| c.is_alphanumeric() || c == '_');
        name.truncate(60);
        let def = IndexDef {
            schema: self.schema.clone(),
            name,
            table: self.table.clone(),
            columns: columns
                .into_iter()
                .map(|name| IndexColumn {
                    name,
                    expression: false,
                    descending: false,
                })
                .collect(),
            include: self.include.clone(),
            ..IndexDef::default()
        };
        dialect
            .forms()
            .create_index(&def, Quote::Needed)
            .iter()
            .map(|statement| format!("{statement};"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The columns a condition compares with `=` (or `IN`, `= ANY`), and those
/// it compares with `<`, `>`, `<=` or `>=`, each once; `owned` says which
/// qualifiers (`s`, `db.alerts`) are the table's.
pub(crate) fn compared(
    condition: &str,
    owned: impl Fn(&[String]) -> bool,
) -> (Vec<String>, Vec<String>) {
    let tokens = tokens(condition);
    let (mut equality, mut inequality) = (Vec::new(), Vec::new());
    for (ix, token) in tokens.iter().enumerate() {
        let Token::Name(parts) = token else {
            continue;
        };
        let (column, qualifier) = parts.split_last().expect("names have a part");
        if !owned(qualifier) {
            continue;
        }
        let after = tokens[ix + 1..]
            .iter()
            .find(|t| !matches!(t, Token::Close | Token::Cast));
        let before = tokens[..ix].iter().rev().find(|t| **t != Token::Open);
        // An index on the column does not serve a function of it.
        if before == Some(&Token::Call) {
            continue;
        }
        let equal = match (after, before) {
            (Some(Token::Compare(op)), _) | (_, Some(Token::Compare(op))) => *op == "=",
            (Some(Token::In), _) => true,
            _ => continue,
        };
        let list = if equal {
            &mut equality
        } else {
            &mut inequality
        };
        if !list.contains(column) {
            list.push(column.clone());
        }
    }
    inequality.retain(|c| !equality.contains(c));
    (equality, inequality)
}

#[derive(Debug, PartialEq)]
enum Token {
    /// A column, maybe qualified: its parts, unquoted.
    Name(Vec<String>),
    Compare(&'static str),
    In,
    Open,
    Close,
    /// PostgreSQL's `::type`.
    Cast,
    /// A function's name.
    Call,
    /// Literals, functions, other words and signs.
    Other,
}

/// Words that are no columns.
const KEYWORDS: &[&str] = &[
    "and",
    "or",
    "not",
    "is",
    "null",
    "like",
    "any",
    "all",
    "some",
    "array",
    "true",
    "false",
    "between",
    "exists",
    "case",
    "when",
    "then",
    "else",
    "end",
    "date",
    "timestamp",
    "interval",
];

fn tokens(text: &str) -> Vec<Token> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '#');
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let at = |i: usize| chars.get(i).map(|(_, c)| *c);
    let mut tokens = Vec::new();
    let mut i = 0;
    while let Some(c) = at(i) {
        match c {
            c if c.is_whitespace() => i += 1,
            '\'' => {
                i += 1;
                while let Some(d) = at(i) {
                    i += 1;
                    if d == '\'' {
                        if at(i) == Some('\'') {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
                tokens.push(Token::Other);
            }
            '(' => {
                tokens.push(Token::Open);
                i += 1;
            }
            ')' => {
                tokens.push(Token::Close);
                i += 1;
            }
            ':' if at(i + 1) == Some(':') => {
                // The type, which may be several words: `character varying`.
                i += 2;
                while at(i).is_some_and(|d| word(d) || matches!(d, ' ' | '.' | '"' | '[' | ']')) {
                    i += 1;
                }
                tokens.push(Token::Cast);
            }
            '<' | '>' | '=' | '!' => {
                let two: String = [c, at(i + 1).unwrap_or(' ')].iter().collect();
                let (op, len) = match two.as_str() {
                    "<=" => ("<=", 2),
                    ">=" => (">=", 2),
                    "<>" | "!=" => ("<>", 2),
                    _ if c == '!' => ("!", 1),
                    _ => (&text[chars[i].0..chars[i].0 + 1], 1),
                };
                tokens.push(match op {
                    "=" => Token::Compare("="),
                    "<" => Token::Compare("<"),
                    ">" => Token::Compare(">"),
                    "<=" => Token::Compare("<="),
                    ">=" => Token::Compare(">="),
                    _ => Token::Other,
                });
                i += len;
            }
            c if word(c) || matches!(c, '"' | '`' | '[') => {
                let mut parts: Vec<String> = Vec::new();
                let mut quoted = false;
                let mut number = false;
                loop {
                    match at(i) {
                        Some(q @ ('"' | '`' | '[')) => {
                            let close = if q == '[' { ']' } else { q };
                            let start = i + 1;
                            i = start;
                            while at(i).is_some_and(|d| d != close) {
                                i += 1;
                            }
                            parts.push(chars[start..i].iter().map(|(_, c)| c).collect());
                            quoted = true;
                            i += 1;
                        }
                        Some(d) if word(d) => {
                            number |= parts.is_empty() && d.is_ascii_digit();
                            let start = i;
                            while at(i).is_some_and(word) {
                                i += 1;
                            }
                            parts.push(chars[start..i].iter().map(|(_, c)| c).collect());
                        }
                        _ => break,
                    }
                    if at(i) == Some('.')
                        && at(i + 1).is_some_and(|d| word(d) || "\"`[".contains(d))
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let mut next = i;
                while at(next).is_some_and(char::is_whitespace) {
                    next += 1;
                }
                let call = at(next) == Some('(');
                let single = parts.len() == 1 && !quoted;
                let keyword = single && KEYWORDS.contains(&parts[0].to_lowercase().as_str());
                tokens.push(match () {
                    _ if single && parts[0].eq_ignore_ascii_case("in") => Token::In,
                    // `NOT (…)`, `ANY (…)` are no calls.
                    _ if call && !keyword => Token::Call,
                    _ if number || keyword => Token::Other,
                    _ => Token::Name(parts),
                });
            }
            _ => {
                tokens.push(Token::Other);
                i += 1;
            }
        }
    }
    tokens
}

/// Each statement's share of the cost of them all, in percent.
pub fn shares(statements: &[Statement]) -> Vec<f64> {
    let total: f64 = statements.iter().map(|s| s.cost).sum();
    statements
        .iter()
        .map(|s| match total > 0. {
            true => s.cost / total * 100.,
            false => 0.,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_costs_leave_out_the_inputs() {
        let scan = Operator {
            total_cost: 3.,
            ..Operator::default()
        };
        let sort = Operator {
            total_cost: 5.,
            children: vec![scan],
            ..Operator::default()
        };
        assert_eq!(sort.own_cost(), 2.);
    }

    #[test]
    fn conditions_compare_columns() {
        let alias = |alias: &'static str| {
            move |q: &[String]| q.is_empty() || q.last().is_some_and(|l| l == alias)
        };
        let postgres = "((s.status = 'active'::hydro.station_status) AND (s.warning_level_cm > 150) AND ((s.code)::character varying = 'x'::text) AND (r.river_id = s.river_id))";
        assert_eq!(
            compared(postgres, alias("s")),
            (
                vec!["status".to_owned(), "code".into(), "river_id".into()],
                vec!["warning_level_cm".to_owned()]
            )
        );
        let mysql = "((`waterdata`.`a`.`acknowledged` = 0) and (`waterdata`.`a`.`water_level` > 100.0) and (`waterdata`.`a`.`level` in ('red','orange')))";
        assert_eq!(
            compared(mysql, alias("a")),
            (
                vec!["acknowledged".to_owned(), "level".into()],
                vec!["water_level".to_owned()]
            )
        );
        let oracle =
            r#""A"."ACKNOWLEDGED"=FALSE AND 100<"A"."WATER_LEVEL_CM" AND UPPER("A"."NOTE")='X'"#;
        assert_eq!(
            compared(oracle, alias("A")),
            (
                vec!["ACKNOWLEDGED".to_owned()],
                vec!["WATER_LEVEL_CM".to_owned()]
            )
        );
        let none = "(status = ANY ('{a,b}'::text[])) AND (level <> 0)";
        assert_eq!(compared(none, alias("s")).0, ["status"]);
    }

    #[test]
    fn a_missing_index_scripted() {
        let missing = MissingIndex {
            impact: Some(80.),
            schema: "hydro".into(),
            table: "alerts".into(),
            equality: vec!["acknowledged".into()],
            inequality: vec!["raised_at".into()],
            include: vec!["level".into()],
        };
        assert_eq!(
            missing.script(Dialect::Postgres),
            "CREATE INDEX ix_alerts_acknowledged_raised_at\n    ON hydro.alerts USING btree (acknowledged, raised_at)\n    INCLUDE (level);"
        );
    }
}
