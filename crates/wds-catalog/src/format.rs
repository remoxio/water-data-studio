//! Format Statement and Format Script: queries and DML laid out a clause a
//! line, with lists and conditions chopped down when they run long. Only
//! whitespace and the case of keywords change; other statements, as
//! routines, keep the layout they have.

use std::ops::Range;

use crate::Dialect;
use crate::sql_edit::{Scanned, Syntax, scan};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeywordCase {
    Upper,
    Lower,
    Unchanged,
}

#[derive(Debug, Clone)]
pub struct FormatOptions {
    pub keyword_case: KeywordCase,
    /// Lists and conditions longer than this are chopped down.
    pub line_width: usize,
    /// What a table's columns are indented by.
    pub indent: usize,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            keyword_case: KeywordCase::Upper,
            line_width: 120,
            indent: 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Comma,
    Semicolon,
    Open,
    Close,
    LineComment,
    BlockComment,
    Other,
}

#[derive(Debug, Clone)]
struct Tok {
    range: Range<usize>,
    kind: Kind,
    /// Whitespace before it in the source.
    space: bool,
    /// Line breaks before it in the source.
    lines: usize,
}

/// The tokens of `text`; `None` when something between them is not
/// whitespace, which the scanner never leaves.
fn tokens(text: &str, syntax: Syntax) -> Option<Vec<Tok>> {
    let mut toks = Vec::new();
    let mut end = 0;
    let mut clean = true;
    scan(text, syntax, |found| {
        let (range, kind) = match found {
            Scanned::Word(range) => (range, Kind::Word),
            Scanned::Semicolon(at) => (at..at + 1, Kind::Semicolon),
            Scanned::Open(at) => (at..at + 1, Kind::Open),
            Scanned::Close(at) => (at..at + 1, Kind::Close),
            Scanned::Comment(range) if text[range.clone()].starts_with("/*") => {
                (range, Kind::BlockComment)
            }
            Scanned::Comment(range) => (range, Kind::LineComment),
            Scanned::Other(range) if &text[range.clone()] == "," => (range, Kind::Comma),
            Scanned::Other(range) => (range, Kind::Other),
        };
        let gap = &text[end.min(range.start)..range.start];
        clean &= gap.chars().all(char::is_whitespace);
        toks.push(Tok {
            space: !gap.is_empty(),
            lines: gap.matches('\n').count(),
            range: range.clone(),
            kind,
        });
        end = range.end;
    });
    clean.then_some(toks)
}

/// `text` formatted, as starting `column` characters into its line; `None`
/// when it cannot be without changing more than whitespace.
pub fn format(
    text: &str,
    column: usize,
    dialect: Option<Dialect>,
    separator: &str,
    options: &FormatOptions,
) -> Option<String> {
    let syntax = Syntax::of(dialect);
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut batch = String::new();
    let mut first = true;
    // MySQL's client takes statements up to another delimiter as they are.
    let mut delimited = false;
    let flush = |batch: &mut String, out: &mut String, first: &mut bool| -> Option<()> {
        let start = if *first { column } else { 0 };
        out.push_str(&format_batch(batch, start, dialect, syntax, options)?);
        batch.clear();
        *first = false;
        Some(())
    };
    for line in text.split_inclusive('\n') {
        let delimiter = delimiter(line);
        if delimiter.is_some()
            || (!separator.is_empty() && line.trim().eq_ignore_ascii_case(separator))
        {
            match delimited {
                true => out.push_str(&batch),
                false => flush(&mut batch, &mut out, &mut first)?,
            }
            batch.clear();
            out.push_str(line);
            if let Some(delimiter) = delimiter {
                delimited = delimiter != ";";
            }
        } else {
            batch.push_str(line);
        }
    }
    if delimited {
        out.push_str(&batch);
        batch.clear();
    }
    flush(&mut batch, &mut out, &mut first)?;
    same_tokens(text, &out, syntax).then_some(out)
}

/// Whether `new` holds `old`'s tokens, words in any case.
fn same_tokens(old: &str, new: &str, syntax: Syntax) -> bool {
    let (Some(a), Some(b)) = (tokens(old, syntax), tokens(new, syntax)) else {
        return false;
    };
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| {
            let (x_text, y_text) = (&old[x.range.clone()], &new[y.range.clone()]);
            x.kind == y.kind
                && match x.kind {
                    Kind::Word => x_text.eq_ignore_ascii_case(y_text),
                    Kind::LineComment => x_text.trim_end() == y_text.trim_end(),
                    _ => x_text == y_text,
                }
        })
}

/// Where the statement at `offset` is: the one it is in, else one ending
/// or starting on its line.
pub fn statement_at(
    text: &str,
    offset: usize,
    dialect: Option<Dialect>,
    separator: &str,
) -> Option<Range<usize>> {
    // The batch with the offset: between the separator lines around it.
    let (mut start, mut end, mut line_start) = (0, text.len(), 0);
    for line in text.split_inclusive('\n') {
        let line_end = line_start + line.len();
        if !separator.is_empty() && line.trim().eq_ignore_ascii_case(separator) {
            if offset < line_start {
                end = line_start;
                break;
            }
            start = line_end;
        }
        line_start = line_end;
    }
    let batch = &text[start..end];
    let at = offset.checked_sub(start)?.min(batch.len());
    let spans = statement_ranges(batch, dialect);
    let line_of = |pos: usize| batch[..pos].matches('\n').count();
    let found = spans
        .iter()
        .find(|span| span.start <= at && at <= span.end)
        .or_else(|| {
            spans
                .iter()
                .rev()
                .find(|span| span.end <= at && line_of(span.end) == line_of(at))
        })
        .or_else(|| {
            spans
                .iter()
                .find(|span| span.start >= at && line_of(span.start) == line_of(at))
        })?;
    Some(start + found.start..start + found.end)
}

/// Where the statements of `batch` are: they end at semicolons outside
/// parentheses and BEGIN … END, at Oracle's `/` lines, and where SQL
/// Server's next statement starts.
pub fn statement_ranges(batch: &str, dialect: Option<Dialect>) -> Vec<Range<usize>> {
    let Some(toks) = tokens(batch, Syntax::of(dialect)) else {
        return std::iter::once(0..batch.len()).collect();
    };
    units(batch, &toks, dialect)
        .into_iter()
        .map(|unit| toks[unit.start].range.start..toks[unit.end - 1].range.end)
        .collect()
}

/// Where `offset` in `old` is in `new`, which has the same text but for
/// whitespace and letter case.
pub fn moved_offset(old: &str, new: &str, offset: usize) -> usize {
    let seen = old[..offset.min(old.len())]
        .chars()
        .filter(|c| !c.is_whitespace())
        .count();
    if seen == 0 {
        return 0;
    }
    let mut count = 0;
    for (ix, c) in new.char_indices() {
        if !c.is_whitespace() {
            count += 1;
            if count == seen {
                return ix + c.len_utf8();
            }
        }
    }
    new.len()
}

fn upper(text: &str) -> String {
    text.to_ascii_uppercase()
}

fn word_is(text: &str, tok: Option<&Tok>, words: &[&str]) -> bool {
    tok.is_some_and(|tok| {
        tok.kind == Kind::Word
            && words
                .iter()
                .any(|w| text[tok.range.clone()].eq_ignore_ascii_case(w))
    })
}

/// The batch's statements, as ranges of its tokens: split at semicolons
/// outside parentheses and BEGIN … END, at lines of `/` alone, and on SQL
/// Server, whose semicolons are optional, where a statement starts.
fn units(text: &str, toks: &[Tok], dialect: Option<Dialect>) -> Vec<Range<usize>> {
    let tsql = dialect == Some(Dialect::SqlServer);
    let mut units = Vec::new();
    let (mut start, mut parens, mut blocks) = (0, 0usize, 0usize);
    // A routine's batch is all its own on SQL Server.
    let mut whole = false;
    let significant = |ix: usize| {
        toks[..ix]
            .iter()
            .rev()
            .find(|tok| !matches!(tok.kind, Kind::LineComment | Kind::BlockComment))
    };
    for (ix, tok) in toks.iter().enumerate() {
        let word = (tok.kind == Kind::Word).then(|| upper(&text[tok.range.clone()]));
        let next = toks.get(ix + 1);
        if tok.kind == Kind::Other && &text[tok.range.clone()] == "/" && alone(text, &tok.range) {
            if start < ix {
                units.push(start..ix);
            }
            units.push(ix..ix + 1);
            start = ix + 1;
            continue;
        }
        if tsql
            && start < ix
            && parens == 0
            && blocks == 0
            && !whole
            && let Some(word) = &word
            && starts_statement(text, &toks[start..ix], significant(ix), word)
        {
            units.push(start..ix);
            start = ix;
        }
        if tsql
            && start == ix
            && word
                .as_deref()
                .is_some_and(|w| w == "CREATE" || w == "ALTER")
        {
            whole = toks[ix + 1..].iter().take(4).any(|tok| {
                word_is(
                    text,
                    Some(tok),
                    &["PROC", "PROCEDURE", "FUNCTION", "TRIGGER", "VIEW"],
                )
            });
        }
        match tok.kind {
            Kind::Open => parens += 1,
            Kind::Close => parens = parens.saturating_sub(1),
            Kind::Semicolon if parens == 0 && blocks == 0 && !whole => {
                units.push(start..ix + 1);
                start = ix + 1;
            }
            _ => {}
        }
        match word.as_deref() {
            Some("BEGIN")
                if !word_is(
                    text,
                    next,
                    &[
                        "TRAN",
                        "TRANSACTION",
                        "WORK",
                        "DISTRIBUTED",
                        "ISOLATION",
                        "DEFERRED",
                        "IMMEDIATE",
                        "EXCLUSIVE",
                        "DIALOG",
                        "CONVERSATION",
                    ],
                ) && next.is_some_and(|next| next.kind == Kind::Word) =>
            {
                blocks += 1;
            }
            Some("CASE") => blocks += 1,
            Some("END") if !word_is(text, next, &["IF", "LOOP", "WHILE", "REPEAT", "FOR"]) => {
                blocks = blocks.saturating_sub(1);
            }
            _ => {}
        }
    }
    if start < toks.len() {
        units.push(start..toks.len());
    }
    units
}

/// Whether the token at `range` is alone on its line.
fn alone(text: &str, range: &Range<usize>) -> bool {
    let line_start = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[range.end..]
        .find('\n')
        .map_or(text.len(), |at| range.end + at);
    text[line_start..range.start].trim().is_empty() && text[range.end..line_end].trim().is_empty()
}

/// Whether `word` starts another statement after `unit`, on SQL Server.
fn starts_statement(text: &str, unit: &[Tok], prev: Option<&Tok>, word: &str) -> bool {
    let first = unit
        .iter()
        .find(|tok| tok.kind == Kind::Word)
        .map(|tok| upper(&text[tok.range.clone()]))
        .unwrap_or_default();
    let after =
        |words: &[&str]| word_is(text, prev, words) || prev.is_some_and(|p| p.kind == Kind::Comma);
    if matches!(first.as_str(), "GRANT" | "REVOKE" | "DENY") {
        return false;
    }
    let has = |words: &[&str]| unit.iter().any(|tok| word_is(text, Some(tok), words));
    match word {
        "SELECT" => {
            !after(&[
                "UNION",
                "ALL",
                "DISTINCT",
                "EXCEPT",
                "INTERSECT",
                "AS",
                "FOR",
            ]) && !(first == "INSERT" && !has(&["SELECT", "VALUES", "EXEC", "EXECUTE"]))
                && !(first == "WITH" && !has(&["SELECT", "INSERT", "UPDATE", "DELETE", "MERGE"]))
        }
        "UPDATE" => !after(&["FOR", "THEN", "ON"]) && first != "WITH",
        "DELETE" | "INSERT" => !after(&["THEN", "ON", "AFTER", "OF", "FOR"]) && first != "WITH",
        "SET" => first != "UPDATE" && !after(&["UPDATE", "DELETE", "THEN"]),
        "MERGE" | "DECLARE" | "EXEC" | "EXECUTE" | "PRINT" | "IF" | "ELSE" | "WHILE" | "RETURN"
        | "USE" | "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "GRANT" | "REVOKE" | "DENY"
        | "RAISERROR" | "THROW" | "COMMIT" | "ROLLBACK" | "BEGIN" | "GOTO" | "WAITFOR"
        | "DEALLOCATE" | "OPEN" | "CLOSE" | "BREAK" | "CONTINUE" | "DBCC" | "BACKUP"
        | "RESTORE" => !after(&["THEN"]),
        _ => false,
    }
}

/// Whether the statement is one this formatter lays out: queries, DML,
/// views and tables.
fn formats(text: &str, toks: &[Tok], dialect: Option<Dialect>) -> bool {
    let words: Vec<String> = toks
        .iter()
        .filter(|tok| tok.kind == Kind::Word)
        .take(12)
        .map(|tok| upper(&text[tok.range.clone()]))
        .collect();
    // Strings the scanner reads otherwise: Oracle's q'[…]', PostgreSQL's E'…'.
    let odd_string = toks.windows(2).any(|pair| {
        pair[0].kind == Kind::Word
            && pair[1].kind == Kind::Other
            && pair[1].range.start == pair[0].range.end
            && text[pair[1].range.clone()].starts_with('\'')
            && match dialect {
                Some(Dialect::Oracle) => {
                    ["Q", "NQ"].contains(&upper(&text[pair[0].range.clone()]).as_str())
                }
                Some(Dialect::Postgres) | None => {
                    upper(&text[pair[0].range.clone()]) == "E"
                        && text[pair[1].range.clone()].contains('\\')
                }
                _ => false,
            }
    });
    if odd_string {
        return false;
    }
    match words.first().map(String::as_str) {
        Some(
            "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "VALUES" | "FROM"
            | "WHERE" | "JOIN" | "GROUP" | "ORDER" | "HAVING" | "UNION",
        ) => true,
        Some("REPLACE") => words.get(1).is_some_and(|w| w == "INTO"),
        Some("CREATE" | "ALTER") => {
            const OBJECTS: [&str; 16] = [
                "VIEW",
                "TABLE",
                "PROCEDURE",
                "PROC",
                "FUNCTION",
                "TRIGGER",
                "INDEX",
                "SEQUENCE",
                "PACKAGE",
                "TYPE",
                "SCHEMA",
                "DATABASE",
                "USER",
                "ROLE",
                "EVENT",
                "SYNONYM",
            ];
            let object = words.iter().find(|w| OBJECTS.contains(&w.as_str()));
            match object.map(String::as_str) {
                Some("VIEW") => true,
                Some("TABLE") => words[0] == "CREATE",
                _ => false,
            }
        }
        _ => false,
    }
}

/// The delimiter a MySQL client's `DELIMITER` line sets.
fn delimiter(line: &str) -> Option<&str> {
    let line = line.trim();
    let (word, rest) = line.split_once(char::is_whitespace)?;
    word.eq_ignore_ascii_case("delimiter").then(|| rest.trim())
}

fn format_batch(
    batch: &str,
    column: usize,
    dialect: Option<Dialect>,
    syntax: Syntax,
    options: &FormatOptions,
) -> Option<String> {
    let toks = tokens(batch, syntax)?;
    let mut out = String::with_capacity(batch.len());
    let mut at = 0;
    let mut laid_out = false;
    for unit in units(batch, &toks, dialect) {
        let toks = &toks[unit];
        let (start, end) = (toks[0].range.start, toks[toks.len() - 1].range.end);
        let formats = formats(batch, toks, dialect);
        let gap = &batch[at..start];
        // Each statement laid out starts a line.
        if at > 0 && !gap.contains('\n') && (formats || laid_out) {
            let line = out.rsplit('\n').next().unwrap_or("");
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            out.push('\n');
            out.push_str(&indent);
        } else {
            out.push_str(gap);
        }
        let column = match out.rfind('\n') {
            Some(at) => out[at + 1..].chars().count(),
            None => column + out.chars().count(),
        };
        match formats {
            true => out.push_str(&Layout::new(batch, toks, column, dialect, options).run()),
            false => out.push_str(&batch[start..end]),
        }
        laid_out = formats;
        at = end;
    }
    out.push_str(&batch[at..]);
    Some(out)
}

/// What a statement does, which says what its words start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Unknown,
    With,
    Select,
    Insert,
    Update,
    Delete,
    Merge,
    CreateTable,
    Create,
}

/// What follows a clause's keywords.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Items parted by commas.
    List,
    /// Conditions joined by AND and OR.
    Condition,
    /// A join: its table, then ON's conditions.
    Join,
    Plain,
}

/// A query or statement, or a subquery in parentheses.
#[derive(Debug)]
struct Block {
    /// The column its clauses start at.
    base: usize,
    /// The parentheses it is within.
    depth: usize,
    verb: Verb,
    /// CASE expressions open at its level.
    cases: usize,
    shape: Shape,
    /// The clause is chopped down at its commas, or its ANDs and ORs.
    chop: bool,
    /// The token where the clause's first item starts, and its column.
    first_item: Option<usize>,
    item_column: Option<usize>,
    /// A BETWEEN waits for its AND.
    between: bool,
    /// A token of it was laid out; `begun`, one not a comment.
    started: bool,
    begun: bool,
    /// A table's columns were laid out.
    defined: bool,
}

impl Block {
    fn new(base: usize, depth: usize, verb: Verb) -> Self {
        Self {
            base,
            depth,
            verb,
            cases: 0,
            shape: Shape::Plain,
            chop: false,
            first_item: None,
            item_column: None,
            between: false,
            started: false,
            begun: false,
            defined: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Paren {
    Plain,
    Subquery,
    /// A table's columns and constraints, one a line.
    Columns {
        indent: usize,
    },
}

struct Layout<'a> {
    text: &'a str,
    toks: &'a [Tok],
    dialect: Option<Dialect>,
    options: &'a FormatOptions,
    out: String,
    column: usize,
    /// Nothing but indentation is on the line yet.
    fresh: bool,
}

const JOINS: [&str; 7] = ["JOIN", "INNER", "LEFT", "RIGHT", "FULL", "CROSS", "NATURAL"];

impl<'a> Layout<'a> {
    fn new(
        text: &'a str,
        toks: &'a [Tok],
        column: usize,
        dialect: Option<Dialect>,
        options: &'a FormatOptions,
    ) -> Self {
        Self {
            text,
            toks,
            dialect,
            options,
            out: String::new(),
            column,
            fresh: true,
        }
    }

    fn text(&self, ix: usize) -> &'a str {
        &self.text[self.toks[ix].range.clone()]
    }

    fn word(&self, ix: usize) -> Option<String> {
        let tok = self.toks.get(ix)?;
        (tok.kind == Kind::Word).then(|| upper(self.text(ix)))
    }

    fn is(&self, ix: usize, words: &[&str]) -> bool {
        self.word(ix)
            .is_some_and(|word| words.contains(&word.as_str()))
    }

    /// The next token that is not a comment.
    fn next(&self, ix: usize) -> Option<usize> {
        (ix + 1..self.toks.len())
            .find(|&j| !matches!(self.toks[j].kind, Kind::LineComment | Kind::BlockComment))
    }

    fn previous(&self, ix: usize) -> Option<usize> {
        (0..ix)
            .rev()
            .find(|&j| !matches!(self.toks[j].kind, Kind::LineComment | Kind::BlockComment))
    }

    fn next_is(&self, ix: usize, words: &[&str]) -> bool {
        self.next(ix).is_some_and(|j| self.is(j, words))
    }

    fn previous_is(&self, ix: usize, words: &[&str]) -> bool {
        self.previous(ix).is_some_and(|j| self.is(j, words))
    }

    /// The clause the word at `ix` starts at its block's level, and its
    /// shape.
    fn clause(&self, ix: usize, verb: Verb, first: bool) -> Option<Shape> {
        let word = self.word(ix)?;
        let next_open = self
            .next(ix)
            .is_some_and(|j| self.toks[j].kind == Kind::Open);
        // A table's or view's options are no clauses; its query's are.
        if matches!(verb, Verb::Create | Verb::CreateTable)
            && !matches!(word.as_str(), "SELECT" | "WITH" | "VALUES")
        {
            return None;
        }
        let shape = match word.as_str() {
            "SELECT" => Shape::List,
            "WITH" if first => Shape::List,
            "WITH" if self.next_is(ix, &["CHECK", "NO", "DATA", "LOCAL", "CASCADED", "READ"]) => {
                Shape::Plain
            }
            "FROM" if !self.previous_is(ix, &["DELETE", "DISTINCT"]) => Shape::List,
            "WHERE" | "HAVING" | "QUALIFY" => Shape::Condition,
            "GROUP" | "ORDER" if self.next_is(ix, &["BY", "SIBLINGS"]) => Shape::List,
            "CONNECT" if self.next_is(ix, &["BY"]) => Shape::Condition,
            "START" if self.next_is(ix, &["WITH"]) && verb == Verb::Select => Shape::Condition,
            "WINDOW" | "RETURNING" => Shape::List,
            "OUTPUT"
                if matches!(
                    verb,
                    Verb::Insert | Verb::Update | Verb::Delete | Verb::Merge
                ) =>
            {
                Shape::List
            }
            "SET" if verb == Verb::Update => Shape::List,
            "VALUES" if first || matches!(verb, Verb::Insert | Verb::Unknown) => Shape::List,
            "INTO" if verb == Verb::Select => Shape::Plain,
            "UNION" | "INTERSECT" | "EXCEPT" | "MINUS" => Shape::Plain,
            "LIMIT" | "OFFSET" => Shape::Plain,
            "FETCH" if self.next_is(ix, &["FIRST", "NEXT"]) => Shape::Plain,
            "FOR"
                if verb == Verb::Select
                    && self.next_is(
                        ix,
                        &[
                            "UPDATE", "SHARE", "XML", "JSON", "BROWSE", "NO", "KEY", "READ",
                        ],
                    ) =>
            {
                Shape::Plain
            }
            "OPTION" if next_open => Shape::Plain,
            "ON" if self.next_is(ix, &["CONFLICT", "DUPLICATE"]) => Shape::Plain,
            "USING" | "WHEN" if verb == Verb::Merge => Shape::Join,
            "INSERT" if !self.previous_is(ix, &["THEN"]) => Shape::Plain,
            "UPDATE" if !self.previous_is(ix, &["FOR", "THEN", "DO", "KEY", "ON"]) => Shape::Plain,
            "DELETE" if !self.previous_is(ix, &["THEN", "ON"]) => Shape::Plain,
            "MERGE" => Shape::Plain,
            "REPLACE" if self.next_is(ix, &["INTO"]) && first => Shape::Plain,
            "OUTER" | "CROSS" if self.next_is(ix, &["APPLY"]) => Shape::Join,
            "STRAIGHT_JOIN" if verb != Verb::Select || !first => Shape::Join,
            word if JOINS.contains(&word) => {
                let joined = word == "JOIN"
                    || self.next_is(
                        ix,
                        &[
                            "JOIN", "OUTER", "INNER", "LEFT", "RIGHT", "FULL", "SEMI", "ANTI",
                        ],
                    );
                let continues = self.previous_is(ix, &JOINS) || self.previous_is(ix, &["OUTER"]);
                // LEFT( and RIGHT( are functions.
                if !joined || continues || (word != "JOIN" && next_open) {
                    return None;
                }
                Shape::Join
            }
            _ => return None,
        };
        Some(shape)
    }

    /// Where the clause starting at `ix` ends: the first token after it at
    /// its level that starts another, closes its parentheses, or ends it.
    fn clause_end(&self, ix: usize, verb: Verb, join: bool) -> usize {
        let (mut depth, mut cases) = (0usize, 0usize);
        for j in ix + 1..self.toks.len() {
            match self.toks[j].kind {
                Kind::Open => depth += 1,
                Kind::Close if depth == 0 => return j,
                Kind::Close => depth -= 1,
                Kind::Semicolon if depth == 0 => return j,
                Kind::Word if depth == 0 => {
                    if self.is(j, &["CASE"]) {
                        cases += 1;
                    } else if self.is(j, &["END"]) && cases > 0 {
                        cases -= 1;
                    } else if cases == 0
                        && (self.clause(j, verb, false).is_some() || (join && self.is(j, &["ON"])))
                        && !self.continues_keyword(j)
                    {
                        return j;
                    }
                }
                _ => {}
            }
        }
        self.toks.len()
    }

    /// The words of a clause's keyword after its first: BY of GROUP BY,
    /// ALL of UNION ALL.
    fn continues_keyword(&self, ix: usize) -> bool {
        self.previous(ix).is_some_and(|p| {
            self.is(
                p,
                &[
                    "GROUP",
                    "ORDER",
                    "CONNECT",
                    "UNION",
                    "INTERSECT",
                    "EXCEPT",
                    "MINUS",
                ],
            ) && self.is(ix, &["BY", "SIBLINGS", "ALL", "DISTINCT", "SELECT"])
                && !self.is(ix, &["SELECT"])
        })
    }

    /// The flat width of tokens `from..to`, and whether they must take
    /// several lines anyway: a comment, a subquery.
    fn measure(&self, from: usize, to: usize) -> (usize, bool) {
        let mut width = 0;
        let mut lines = false;
        for j in from..to {
            let tok = &self.toks[j];
            match tok.kind {
                Kind::LineComment | Kind::BlockComment => lines = true,
                Kind::Open if self.next_is(j, &["SELECT", "WITH", "VALUES"]) => lines = true,
                _ => {}
            }
            if j > from && self.spaced(j) {
                width += 1;
            }
            width += self.text(j).chars().count();
        }
        (width, lines)
    }

    /// Whether a space goes before token `ix`, on the same line.
    fn spaced(&self, ix: usize) -> bool {
        let tok = &self.toks[ix];
        match tok.kind {
            Kind::Comma | Kind::Semicolon | Kind::Close => return false,
            _ => {}
        }
        match ix.checked_sub(1).map(|p| self.toks[p].kind) {
            Some(Kind::Open) => false,
            Some(Kind::Comma) => true,
            _ => tok.space,
        }
    }

    /// The first item of a clause: past its keywords and modifiers, as
    /// DISTINCT, TOP (10), DISTINCT ON (…).
    fn first_item(&self, ix: usize) -> Option<usize> {
        let mut j = self.next(ix)?;
        loop {
            let word = self.word(j).unwrap_or_default();
            match word.as_str() {
                "BY"
                | "SIBLINGS"
                | "DISTINCT"
                | "ALL"
                | "UNIQUE"
                | "DISTINCTROW"
                | "RECURSIVE"
                | "PERCENT"
                | "TIES"
                | "SQL_CALC_FOUND_ROWS"
                | "STRAIGHT_JOIN" => j = self.next(j)?,
                "WITH" if self.next_is(j, &["TIES"]) => j = self.next(j)?,
                "TOP" | "ON" => {
                    let arg = self.next(j)?;
                    j = match self.toks[arg].kind {
                        Kind::Open => self.after_parens(arg)?,
                        _ if word == "TOP" => self.next(arg)?,
                        _ => return Some(j),
                    };
                }
                _ => return Some(j),
            }
        }
    }

    /// The token after the parentheses opened at `ix`.
    fn after_parens(&self, ix: usize) -> Option<usize> {
        let mut depth = 0;
        for j in ix..self.toks.len() {
            match self.toks[j].kind {
                Kind::Open => depth += 1,
                Kind::Close => {
                    depth -= 1;
                    if depth == 0 {
                        return self.next(j);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn newline(&mut self, indent: usize) {
        while self.out.ends_with(' ') {
            self.out.pop();
        }
        if self.fresh && self.out.is_empty() {
            return;
        }
        if !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.out.extend(std::iter::repeat_n(' ', indent));
        self.column = indent;
        self.fresh = true;
    }

    fn put(&mut self, text: &str, space: bool) {
        if space && !self.fresh {
            self.out.push(' ');
            self.column += 1;
        }
        self.out.push_str(text);
        self.column = match text.rfind('\n') {
            Some(at) => text[at + 1..].chars().count(),
            None => self.column + text.chars().count(),
        };
        self.fresh = false;
    }

    /// The word at `ix`, in the keyword case where that is safe: a reserved
    /// word, never a name after or before a dot, which a server whose
    /// names keep their case would read as another.
    fn cased(&self, ix: usize) -> String {
        let text = self.text(ix);
        let dotted = |j: Option<usize>| j.is_some_and(|j| self.text(j) == ".");
        let case = self.options.keyword_case;
        let after = (ix > 0).then(|| ix - 1);
        if case == KeywordCase::Unchanged
            || dotted(after)
            || dotted(Some(ix + 1).filter(|&j| j < self.toks.len()))
            || !recased(&upper(text), self.dialect)
        {
            return text.to_owned();
        }
        match case {
            KeywordCase::Upper => text.to_ascii_uppercase(),
            _ => text.to_ascii_lowercase(),
        }
    }

    fn run(mut self) -> String {
        let first = (0..self.toks.len()).find(|&j| self.toks[j].kind == Kind::Word);
        let first_verb = match first.and_then(|j| self.word(j)).as_deref() {
            Some("WITH") => Verb::With,
            Some("SELECT" | "VALUES") => Verb::Select,
            Some("INSERT" | "REPLACE") => Verb::Insert,
            Some("UPDATE") => Verb::Update,
            Some("DELETE") => Verb::Delete,
            Some("MERGE") => Verb::Merge,
            Some("CREATE")
                if (0..self.toks.len())
                    .take_while(|&j| self.toks[j].kind != Kind::Open)
                    .any(|j| self.is(j, &["TABLE"])) =>
            {
                Verb::CreateTable
            }
            Some("CREATE" | "ALTER") => Verb::Create,
            _ => Verb::Unknown,
        };
        let mut blocks = vec![Block::new(self.column, 0, first_verb)];
        let mut parens: Vec<Paren> = Vec::new();
        // A line break owed before the next token, at this column.
        let mut owed: Option<usize> = None;
        let indent = self.options.indent;
        for ix in 0..self.toks.len() {
            let tok = self.toks[ix].clone();
            let depth = parens.len();
            let current = blocks.len() - 1;
            let block = blocks.last_mut().expect("never empty");
            let level = depth == block.depth && block.cases == 0;
            // Where a line goes on within the clause.
            let carry = match (block.shape, parens.last()) {
                (_, Some(Paren::Columns { indent })) if depth == block.depth + 1 => *indent,
                (Shape::List, _) => block.item_column.unwrap_or(block.base + indent),
                (Shape::Condition | Shape::Join, _) => {
                    block.item_column.unwrap_or(block.base + indent)
                }
                _ if !block.begun => block.base,
                _ => block.base + indent,
            };
            if matches!(tok.kind, Kind::LineComment | Kind::BlockComment) {
                if tok.lines > 0 {
                    let starts_clause = self.next(ix).is_some_and(|j| {
                        level && self.clause(j, block.verb, !block.begun).is_some()
                    });
                    let column = match starts_clause {
                        true => block.base,
                        false => owed.unwrap_or(carry),
                    };
                    self.newline(column);
                    owed = None;
                }
                let space = !self.fresh;
                self.put(self.text(ix), space);
                let breaks = tok.kind == Kind::LineComment
                    || self.toks.get(ix + 1).is_some_and(|next| next.lines > 0);
                if breaks && owed.is_none() {
                    owed = Some(carry);
                }
                block.started = true;
                continue;
            }
            let word = self.word(ix);
            let clause = match level && tok.kind == Kind::Word && !self.continues_keyword(ix) {
                true => self.clause(ix, block.verb, !block.begun),
                false => None,
            };
            if let Some(shape) = clause {
                if block.started {
                    self.newline(block.base);
                }
                owed = None;
                let verb = match word.as_deref() {
                    Some("SELECT")
                        if matches!(
                            block.verb,
                            Verb::Unknown | Verb::With | Verb::Create | Verb::CreateTable
                        ) =>
                    {
                        Some(Verb::Select)
                    }
                    Some("INSERT") if matches!(block.verb, Verb::Unknown | Verb::With) => {
                        Some(Verb::Insert)
                    }
                    Some("UPDATE") if matches!(block.verb, Verb::Unknown | Verb::With) => {
                        Some(Verb::Update)
                    }
                    Some("DELETE") if matches!(block.verb, Verb::Unknown | Verb::With) => {
                        Some(Verb::Delete)
                    }
                    Some("MERGE") if matches!(block.verb, Verb::Unknown | Verb::With) => {
                        Some(Verb::Merge)
                    }
                    _ => None,
                };
                if let Some(verb) = verb {
                    block.verb = verb;
                }
                let end = self.clause_end(ix, block.verb, shape == Shape::Join);
                let (width, lines) = self.measure(ix, end);
                block.shape = shape;
                block.chop = lines || self.column + width > self.options.line_width;
                block.first_item = match shape {
                    Shape::Plain | Shape::Join => None,
                    _ => self.first_item(ix),
                };
                block.item_column = None;
                block.between = false;
            } else if let Some(column) = owed.take() {
                self.newline(column);
            } else if let Some(Paren::Columns { indent: columns }) = parens.last()
                && depth == block.depth + 1
                && tok.lines > 0
                && tok.kind != Kind::Close
                && self
                    .previous(ix)
                    .is_some_and(|p| self.toks[p].kind != Kind::Comma)
            {
                let column = columns + indent;
                self.newline(column);
            } else if matches!(block.verb, Verb::Create | Verb::CreateTable)
                && tok.lines > 0
                && block.begun
                && !matches!(parens.last(), Some(Paren::Columns { .. }))
            {
                // A table's or view's options keep their lines.
                let nested = depth.saturating_sub(block.depth)
                    - usize::from(tok.kind == Kind::Close).min(depth.saturating_sub(block.depth));
                let column = block.base + indent * nested;
                self.newline(column);
            }
            let block = blocks.last_mut().expect("never empty");
            if block.first_item == Some(ix) {
                let space = usize::from(self.spaced(ix) && !self.fresh);
                let column = self.column + space;
                // Past a long DISTINCT ON (…), items line up after the keyword.
                block.item_column = Some(
                    match column > block.base + 16 && block.shape == Shape::List {
                        true => block.base + 7,
                        false => column,
                    },
                );
            }
            match tok.kind {
                Kind::Comma => {
                    self.put(",", false);
                    let columns = matches!(parens.last(), Some(Paren::Columns { .. }))
                        && depth == block.depth + 1;
                    if let (true, Some(Paren::Columns { indent })) = (columns, parens.last()) {
                        owed = Some(*indent);
                    } else if level && block.chop && block.shape == Shape::List {
                        owed = Some(block.item_column.unwrap_or(block.base + indent));
                    }
                }
                Kind::Open => {
                    let space = self.spaced(ix);
                    self.put("(", space);
                    if self.next_is(ix, &["SELECT", "WITH", "VALUES"]) {
                        parens.push(Paren::Subquery);
                        blocks.push(Block::new(self.column, depth + 1, Verb::Select));
                    } else if level && block.verb == Verb::CreateTable && !block.defined {
                        block.defined = true;
                        let columns = block.base + indent;
                        parens.push(Paren::Columns { indent: columns });
                        owed = Some(columns);
                    } else {
                        parens.push(Paren::Plain);
                    }
                }
                Kind::Close => {
                    match parens.pop() {
                        Some(Paren::Subquery) if blocks.len() > 1 => {
                            blocks.pop();
                        }
                        Some(Paren::Columns { .. }) => {
                            let base = blocks.last().expect("never empty").base;
                            self.newline(base);
                            owed = None;
                        }
                        _ => {}
                    }
                    self.put(")", false);
                }
                Kind::Semicolon => self.put(";", false),
                Kind::Word => {
                    let word = word.unwrap_or_default();
                    if level && block.chop && clause.is_none() {
                        let breaks = (word == "AND" && !block.between) || word == "OR";
                        if breaks
                            && matches!(block.shape, Shape::Condition | Shape::Join)
                            && block.item_column.is_some()
                        {
                            let column = block.item_column.unwrap_or(block.base);
                            let at = column.saturating_sub(word.len() + 1).max(block.base);
                            self.newline(at);
                        }
                    }
                    if level && word == "ON" && block.shape == Shape::Join && clause.is_none() {
                        let end = self.clause_end(ix, block.verb, false);
                        let (width, lines) = self.measure(ix, end);
                        block.chop = lines || self.column + width > self.options.line_width;
                        block.first_item = self.next(ix);
                        block.item_column = None;
                    }
                    if level && word == "BETWEEN" {
                        block.between = true;
                    } else if level && word == "AND" {
                        block.between = false;
                    }
                    if depth == block.depth {
                        if word == "CASE" {
                            block.cases += 1;
                        } else if word == "END" && block.cases > 0 {
                            block.cases -= 1;
                        }
                    }
                    let space = self.spaced(ix);
                    let cased = self.cased(ix);
                    self.put(&cased, space);
                }
                Kind::Other => {
                    let space = self.spaced(ix);
                    self.put(self.text(ix), space);
                }
                Kind::LineComment | Kind::BlockComment => unreachable!(),
            }
            if let Some(block) = blocks.get_mut(current) {
                block.started = true;
                block.begun = true;
            }
        }
        self.out
    }
}

/// Keywords the formatter may change the case of.
const KEYWORDS: &[&str] = &[
    "ALL",
    "AND",
    "ANY",
    "APPLY",
    "AS",
    "ASC",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "CONFLICT",
    "CONNECT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DO",
    "ELSE",
    "END",
    "ESCAPE",
    "EXCEPT",
    "EXISTS",
    "FALSE",
    "FETCH",
    "FIRST",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "GROUP",
    "HAVING",
    "ILIKE",
    "IN",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTERVAL",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MATCHED",
    "MATERIALIZED",
    "MERGE",
    "MINUS",
    "NATURAL",
    "NEXT",
    "NOT",
    "NOTHING",
    "NULL",
    "NULLS",
    "OFFSET",
    "ON",
    "ONLY",
    "OPTION",
    "OR",
    "ORDER",
    "OUTER",
    "OUTPUT",
    "OVER",
    "PARTITION",
    "PERCENT",
    "PRIMARY",
    "QUALIFY",
    "READ",
    "RECURSIVE",
    "REFERENCES",
    "REPLACE",
    "RETURNING",
    "RIGHT",
    "ROW",
    "ROWS",
    "SELECT",
    "SET",
    "SOME",
    "START",
    "TABLE",
    "TEMPORARY",
    "THEN",
    "TIES",
    "TOP",
    "TRUE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
];

/// Reserved on every server: no name is these words unquoted.
const RESERVED_EVERYWHERE: &[&str] = &[
    "ALL", "AND", "AS", "BETWEEN", "BY", "CASE", "CREATE", "CROSS", "DELETE", "DISTINCT", "ELSE",
    "END", "EXISTS", "FROM", "FULL", "GROUP", "HAVING", "IN", "INNER", "INSERT", "INTO", "IS",
    "JOIN", "LEFT", "LIKE", "NOT", "NULL", "ON", "OR", "ORDER", "OUTER", "RIGHT", "SELECT", "SET",
    "TABLE", "THEN", "UNION", "UPDATE", "VALUES", "WHEN", "WHERE", "WITH",
];

/// Whether `word` (upper case) may change case: on servers that fold
/// unquoted names, any keyword; elsewhere only reserved ones, as a name
/// that is not may keep its case there.
fn recased(word: &str, dialect: Option<Dialect>) -> bool {
    if !KEYWORDS.contains(&word) {
        return false;
    }
    match dialect {
        Some(Dialect::Postgres | Dialect::Oracle | Dialect::Db2 | Dialect::Sqlite) => true,
        Some(Dialect::SqlServer) => crate::mssql::ddl::RESERVED.contains(&word),
        Some(Dialect::MySql | Dialect::MariaDb | Dialect::MySql4) => {
            crate::mysql::ddl::RESERVED.contains(&word)
        }
        _ => RESERVED_EVERYWHERE.contains(&word),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(sql: &str, dialect: Option<Dialect>) -> String {
        format(sql, 0, dialect, "GO", &FormatOptions::default()).expect("formats")
    }

    fn pg(sql: &str) -> String {
        fmt(sql, Some(Dialect::Postgres))
    }

    #[test]
    fn short_query_keeps_lists_on_a_line() {
        assert_eq!(
            pg("select a, b from t where x = 1 and y = 2 order by a"),
            "SELECT a, b\nFROM t\nWHERE x = 1 AND y = 2\nORDER BY a"
        );
    }

    #[test]
    fn long_lists_and_conditions_are_chopped() {
        let sql = "select customer_id, order_date, shipped_date, total_amount, discount_amount, \
                   tax_amount, shipping_amount, created_by, notes from orders o join customers c on c.id = o.customer_id \
                   where o.total_amount > 100 and o.order_date >= '2020-01-01' and c.active = 1 \
                   and c.region in ('north', 'south', 'east', 'west', 'central', 'abroad')";
        assert_eq!(
            pg(sql),
            "SELECT customer_id,\n       order_date,\n       shipped_date,\n       total_amount,\n       \
             discount_amount,\n       tax_amount,\n       shipping_amount,\n       created_by,\n       notes\nFROM orders o\nJOIN customers c ON \
             c.id = o.customer_id\nWHERE o.total_amount > 100\n  AND o.order_date >= '2020-01-01'\n  \
             AND c.active = 1\n  AND c.region IN ('north', 'south', 'east', 'west', 'central', 'abroad')"
        );
    }

    #[test]
    fn subqueries_line_up_inside_their_parentheses() {
        assert_eq!(
            pg("select a from (select a, b from t where b > 0) s where a in (select a from u)"),
            "SELECT a\nFROM (SELECT a, b\n      FROM t\n      WHERE b > 0) s\nWHERE a IN (SELECT a\n            FROM u)"
        );
    }

    #[test]
    fn dml_and_ctes() {
        assert_eq!(
            pg(
                "insert into t (a, b) values (1, 2), (3, 4) on conflict (a) do update set b = excluded.b"
            ),
            "INSERT INTO t (a, b)\nVALUES (1, 2), (3, 4)\nON CONFLICT (a) DO UPDATE SET b = excluded.b"
        );
        assert_eq!(
            pg("update t set a = 1, b = 2 where id = 3 returning *"),
            "UPDATE t\nSET a = 1, b = 2\nWHERE id = 3\nRETURNING *"
        );
        assert_eq!(
            pg("delete from t where id = 3"),
            "DELETE FROM t\nWHERE id = 3"
        );
        assert_eq!(
            pg(
                "with x as (select 1 as a), y as (select 2 as a) select * from x union all select * from y"
            ),
            "WITH x AS (SELECT 1 AS a),\n     y AS (SELECT 2 AS a)\nSELECT *\nFROM x\nUNION ALL\nSELECT *\nFROM y"
        );
    }

    #[test]
    fn statements_keep_their_separation() {
        assert_eq!(
            pg("select 1;   select 2;\n\n\nselect a from t;"),
            "SELECT 1;\nSELECT 2;\n\n\nSELECT a\nFROM t;"
        );
    }

    #[test]
    fn comments_strings_and_names_stay() {
        assert_eq!(
            pg("select a, -- the a\n  'x  y' as \"Two  Words\" /* keep */ from t"),
            "SELECT a, -- the a\n       'x  y' AS \"Two  Words\" /* keep */\nFROM t"
        );
        assert_eq!(pg("-- top\nselect 1"), "-- top\nSELECT 1");
    }

    #[test]
    fn between_and_case_are_not_chopped() {
        let sql = "select case when a between 1 and 2 then 'low' when a between 3 and 4 then 'mid' \
                   else 'high' end as band from readings where measured between '2020-01-01' and \
                   '2020-12-31' and station_id in (select id from stations where active)";
        assert_eq!(
            pg(sql),
            "SELECT CASE WHEN a BETWEEN 1 AND 2 THEN 'low' WHEN a BETWEEN 3 AND 4 THEN 'mid' ELSE 'high' END AS band\n\
             FROM readings\nWHERE measured BETWEEN '2020-01-01' AND '2020-12-31'\n  AND station_id IN (SELECT id\n                     FROM stations\n                     WHERE active)"
        );
    }

    #[test]
    fn create_table_has_a_column_a_line() {
        assert_eq!(
            pg("create table t (id int primary key, name varchar(20) not null, check (id > 0))"),
            "CREATE TABLE t (\n    id int PRIMARY KEY,\n    name varchar(20) NOT NULL,\n    CHECK (id > 0)\n)"
        );
        assert_eq!(
            pg("create view v as select a from t"),
            "CREATE VIEW v AS\nSELECT a\nFROM t"
        );
    }

    #[test]
    fn routines_and_other_statements_keep_their_layout() {
        let body = "CREATE FUNCTION f() RETURNS int AS $$\n  select 1\n$$ LANGUAGE sql;\ngrant select on t to u;";
        assert_eq!(pg(body), body);
        let oracle = "begin\n  update t set a = 1;\n  commit;\nend;\n/\nselect * from dual";
        assert_eq!(
            fmt(oracle, Some(Dialect::Oracle)),
            "begin\n  update t set a = 1;\n  commit;\nend;\n/\nSELECT *\nFROM dual"
        );
    }

    #[test]
    fn sql_server_statements_without_semicolons() {
        let sql = "declare @x int = 1\nselect top 10 a, b from dbo.t with (nolock) where id = @x\nGO\nexec sp_who";
        assert_eq!(
            fmt(sql, Some(Dialect::SqlServer)),
            "declare @x int = 1\nSELECT TOP 10 a, b\nFROM dbo.t WITH (nolock)\nWHERE id = @x\nGO\nexec sp_who"
        );
        let procedure = "create procedure p as\nbegin\n  select 1\nend";
        assert_eq!(fmt(procedure, Some(Dialect::SqlServer)), procedure);
    }

    #[test]
    fn names_keep_their_case_where_servers_keep_it() {
        // `status` is no reserved word on MySQL, and `t.order` a name.
        assert_eq!(
            fmt("select status, t.order from t", Some(Dialect::MySql)),
            "SELECT status, t.order\nFROM t"
        );
        assert_eq!(
            fmt("select a from t limit 5", Some(Dialect::Postgres)),
            "SELECT a\nFROM t\nLIMIT 5"
        );
    }

    #[test]
    fn statement_at_the_caret() {
        let text = "select 1;\nselect a\nfrom t;\n\nselect 3";
        let second = text.find("select a").unwrap();
        let range = statement_at(text, second + 3, Some(Dialect::Postgres), "").unwrap();
        assert_eq!(&text[range], "select a\nfrom t;");
        let after = text.find("from t;").unwrap() + 7;
        let range = statement_at(text, after, Some(Dialect::Postgres), "").unwrap();
        assert_eq!(&text[range], "select a\nfrom t;");
        let end = statement_at(text, text.len(), Some(Dialect::Postgres), "").unwrap();
        assert_eq!(&text[end], "select 3");
    }

    #[test]
    fn caret_follows_its_token() {
        let old = "select a from t";
        let new = "SELECT a\nFROM t";
        assert_eq!(
            moved_offset(old, new, old.find("from").unwrap()),
            new.find("FROM").unwrap() - 1
        );
    }
}
