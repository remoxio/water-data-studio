//! Text changes of the SQL menu: letter case, comments, value lists.

use std::ops::Range;

use crate::Dialect;

/// What the lexer must know of a dialect's quoting and comments.
#[derive(Debug, Clone, Copy, Default)]
pub struct Syntax {
    backslash_escapes: bool,
    hash_comments: bool,
    bracket_names: bool,
    dollar_quotes: bool,
}

impl Syntax {
    pub fn of(dialect: Option<Dialect>) -> Self {
        let mysql = matches!(
            dialect,
            Some(Dialect::MySql | Dialect::MariaDb | Dialect::MySql4)
        );
        Self {
            backslash_escapes: mysql,
            hash_comments: mysql,
            bracket_names: matches!(dialect, Some(Dialect::SqlServer | Dialect::Sqlite)),
            dollar_quotes: matches!(dialect, Some(Dialect::Postgres) | None),
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '#')
}

/// Keywords and names: words outside strings, comments and quoted names,
/// but not numbers or variables (`@total`, `:new`).
type Chars<'a> = std::iter::Peekable<std::str::CharIndices<'a>>;

/// Past the next `end`.
fn skip_to(text: &str, chars: &mut Chars, end: &str) {
    while let Some((ix, _)) = chars.next() {
        if text[ix..].starts_with(end) {
            for _ in 1..end.chars().count() {
                chars.next();
            }
            return;
        }
    }
}

pub fn words(text: &str, syntax: Syntax) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    scan(text, syntax, |found| {
        if let Scanned::Word(word) = found {
            words.push(word);
        }
    });
    words
}

/// Whether `text` is a query that only reads, so running it again changes
/// nothing; a doubt says no.
pub fn reads_only(text: &str, syntax: Syntax) -> bool {
    const READING: [&str; 4] = ["select", "with", "values", "table"];
    const WRITING: [&str; 16] = [
        "insert", "update", "delete", "merge", "upsert", "into", "create", "drop", "alter",
        "truncate", "rename", "grant", "revoke", "exec", "execute", "call",
    ];
    let words: Vec<&str> = words(text, syntax)
        .into_iter()
        .map(|word| &text[word])
        .collect();
    let any = |word: &str, of: &[&str]| of.iter().any(|k| word.eq_ignore_ascii_case(k));
    words.first().is_some_and(|first| any(first, &READING))
        && !words.iter().any(|word| any(word, &WRITING))
}

/// "UPDATE" or "DELETE" when `statement` is one that changes every row of
/// its table: without WHERE, and without a join, LIMIT or TOP to narrow it.
pub fn changes_every_row(statement: &str, syntax: Syntax) -> Option<&'static str> {
    const VERBS: [&str; 5] = ["select", "insert", "update", "delete", "merge"];
    const NARROWING: [&str; 4] = ["where", "join", "limit", "top"];
    let mut depth = 0usize;
    let mut words = Vec::new();
    scan(statement, syntax, |found| match found {
        Scanned::Open(_) => depth += 1,
        Scanned::Close(_) => depth = depth.saturating_sub(1),
        Scanned::Word(word) if depth == 0 => words.push(&statement[word]),
        _ => {}
    });
    let any = |word: &str, of: &[&str]| of.iter().any(|k| word.eq_ignore_ascii_case(k));
    let first = *words.first()?;
    // A WITH's query is the first verb after its parts.
    let verb = match first.eq_ignore_ascii_case("with") {
        true => *words.iter().find(|word| any(word, &VERBS))?,
        false => first,
    };
    let verb = match verb.to_ascii_lowercase().as_str() {
        "update" => "UPDATE",
        "delete" => "DELETE",
        _ => return None,
    };
    (!words.iter().any(|word| any(word, &NARROWING))).then_some(verb)
}

/// Whether `text` is one query that only reads, so its rows can be read
/// a page at a time and counted by running it again.
pub fn single_query(text: &str, syntax: Syntax) -> bool {
    // SQL Server runs `SELECT 1 SELECT 2` as two, with no semicolon.
    reads_only(text, syntax)
        && statements(text, syntax).len() == 1
        && top_level(text, syntax).selects.len() <= 1
}

/// The outer level of a query, outside parentheses.
pub(crate) struct TopLevel {
    /// Where its SELECTs start, but those of UNION and the like.
    pub selects: Vec<usize>,
    /// Where its ORDER BY starts.
    pub order: Option<usize>,
    /// It has TOP or OFFSET.
    pub limited: bool,
}

pub(crate) fn top_level(text: &str, syntax: Syntax) -> TopLevel {
    const JOINING: [&str; 6] = ["union", "intersect", "except", "minus", "all", "distinct"];
    let mut top = TopLevel {
        selects: Vec::new(),
        order: None,
        limited: false,
    };
    let (mut depth, mut previous) = (0usize, None::<Range<usize>>);
    scan(text, syntax, |found| match found {
        Scanned::Open(_) => depth += 1,
        Scanned::Close(_) => depth = depth.saturating_sub(1),
        Scanned::Word(word) if depth == 0 => {
            let is = |k: &str| text[word.clone()].eq_ignore_ascii_case(k);
            let after = previous.clone().map(|p| (p.start, &text[p]));
            let after_any = |of: &[&str]| {
                after.is_some_and(|(_, a)| of.iter().any(|k| a.eq_ignore_ascii_case(k)))
            };
            if is("select") && !after_any(&JOINING) {
                top.selects.push(word.start);
            } else if is("by") && after_any(&["order"]) {
                top.order = after.map(|(at, _)| at);
            } else if is("top") || is("offset") {
                top.limited = true;
            }
            previous = Some(word);
        }
        _ => {}
    });
    top
}

/// The statements of `text`, split at the semicolons outside strings,
/// quoted names and comments; those of comments only are left out.
pub fn statements(text: &str, syntax: Syntax) -> Vec<String> {
    let mut ends = Vec::new();
    scan(text, syntax, |found| {
        if let Scanned::Semicolon(at) = found {
            ends.push(at);
        }
    });
    let mut start = 0;
    let mut statements = Vec::new();
    for end in ends.into_iter().chain([text.len()]) {
        let statement = text[start..end].trim();
        if !words(statement, syntax).is_empty() {
            statements.push(statement.to_owned());
        }
        start = end + 1;
    }
    statements
}

pub(crate) enum Scanned {
    Word(Range<usize>),
    Semicolon(usize),
    Open(usize),
    Close(usize),
    /// A line comment, to the end of its line, or a block comment.
    Comment(Range<usize>),
    /// Strings, quoted names, numbers, variables and signs.
    Other(Range<usize>),
}

/// Where `end` ends after `from`, or the text's end.
fn end_of(text: &str, from: usize, end: &str) -> usize {
    text[from..]
        .find(end)
        .map_or(text.len(), |at| from + at + end.len())
}

pub(crate) fn scan(text: &str, syntax: Syntax, mut found: impl FnMut(Scanned)) {
    let mut chars = text.char_indices().peekable();
    let at = |chars: &mut Chars| chars.peek().map_or(text.len(), |(ix, _)| *ix);
    while let Some((ix, c)) = chars.next() {
        let next = chars.peek().map(|(_, c)| *c);
        match c {
            '-' if next == Some('-') => {
                skip_to(text, &mut chars, "\n");
                let end = text[ix..].find('\n').map_or(text.len(), |n| ix + n);
                found(Scanned::Comment(ix..end));
            }
            '#' if syntax.hash_comments => {
                skip_to(text, &mut chars, "\n");
                let end = text[ix..].find('\n').map_or(text.len(), |n| ix + n);
                found(Scanned::Comment(ix..end));
            }
            '/' if next == Some('*') => {
                chars.next();
                skip_to(text, &mut chars, "*/");
                found(Scanned::Comment(ix..end_of(text, ix + 2, "*/")));
            }
            '\'' | '"' | '`' => {
                let mut escaped = false;
                while let Some((_, d)) = chars.next() {
                    if escaped {
                        escaped = false;
                    } else if d == '\\' && c == '\'' && syntax.backslash_escapes {
                        escaped = true;
                    } else if d == c {
                        if chars.peek().map(|(_, e)| *e) == Some(c) {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
                found(Scanned::Other(ix..at(&mut chars)));
            }
            '[' if syntax.bracket_names => {
                skip_to(text, &mut chars, "]");
                found(Scanned::Other(ix..at(&mut chars)));
            }
            '$' if syntax.dollar_quotes => {
                let tag_len = text[ix + 1..]
                    .find(|d: char| !(d.is_alphanumeric() || d == '_'))
                    .filter(|&len| text[ix + 1 + len..].starts_with('$'))
                    .filter(|&len| {
                        !text[ix + 1..].starts_with(|d: char| d.is_ascii_digit()) || len == 0
                    });
                match tag_len {
                    Some(len) => {
                        let tag = &text[ix..ix + len + 2];
                        for _ in 0..tag.chars().count() - 1 {
                            chars.next();
                        }
                        skip_to(text, &mut chars, tag);
                    }
                    None => while chars.next_if(|(_, d)| is_word(*d)).is_some() {},
                }
                found(Scanned::Other(ix..at(&mut chars)));
            }
            ':' if next == Some(':') => {
                chars.next();
                found(Scanned::Other(ix..ix + 2));
            }
            '@' | ':' => {
                while chars.next_if(|(_, d)| is_word(*d) || *d == '@').is_some() {}
                found(Scanned::Other(ix..at(&mut chars)));
            }
            c if c.is_ascii_digit() => {
                while chars.next_if(|(_, d)| is_word(*d) || *d == '.').is_some() {}
                found(Scanned::Other(ix..at(&mut chars)));
            }
            c if is_word(c) => {
                let mut end = ix + c.len_utf8();
                while let Some((at, d)) = chars.next_if(|(_, d)| is_word(*d)) {
                    end = at + d.len_utf8();
                }
                found(Scanned::Word(ix..end));
            }
            ';' => found(Scanned::Semicolon(ix)),
            '(' => found(Scanned::Open(ix)),
            ')' => found(Scanned::Close(ix)),
            c if !c.is_whitespace() => found(Scanned::Other(ix..ix + c.len_utf8())),
            _ => {}
        }
    }
}

/// `text[within]` with each word in upper case where `upper` says so, in
/// lower case elsewhere.
pub fn recase(
    text: &str,
    within: Range<usize>,
    syntax: Syntax,
    upper: impl Fn(&Range<usize>) -> bool,
) -> String {
    let mut out = String::with_capacity(within.len());
    let mut at = within.start;
    for word in words(text, syntax) {
        let (start, end) = (word.start.max(within.start), word.end.min(within.end));
        if start >= end {
            continue;
        }
        out.push_str(&text[at..start]);
        let part = &text[start..end];
        out.push_str(&match upper(&word) {
            true => part.to_uppercase(),
            false => part.to_lowercase(),
        });
        at = end;
    }
    out.push_str(&text[at..within.end]);
    out
}

/// `text` gets `text` in place of `range`, then `selection`, which is in the
/// changed text.
#[derive(Debug, PartialEq)]
pub struct Change {
    pub range: Range<usize>,
    pub text: String,
    pub selection: Range<usize>,
}

/// Edits as (where, bytes removed, bytes put in), in order, and offsets
/// moved through them.
struct Edits(Vec<(usize, usize, usize)>);

impl Edits {
    fn map(&self, offset: usize) -> usize {
        let mut shift = 0isize;
        for &(at, removed, added) in &self.0 {
            if offset < at {
                break;
            }
            if offset < at + removed {
                return (at as isize + shift) as usize;
            }
            shift += added as isize - removed as isize;
        }
        (offset as isize + shift) as usize
    }

    fn apply(&self, text: &str, range: Range<usize>, inserts: &[&str]) -> String {
        let mut out = String::new();
        let mut at = range.start;
        for (&(pos, removed, _), insert) in self.0.iter().zip(inserts) {
            out.push_str(&text[at..pos]);
            out.push_str(insert);
            at = pos + removed;
        }
        out.push_str(&text[at..range.end]);
        out
    }
}

fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |ix| ix + 1)
}

fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |ix| offset + ix)
}

/// The whole lines the selection touches; a selection ending at the start
/// of a line leaves that line out.
fn lines_of(text: &str, selection: &Range<usize>) -> Range<usize> {
    let last =
        match selection.end > selection.start && line_start(text, selection.end) == selection.end {
            true => selection.end - 1,
            false => selection.end,
        };
    line_start(text, selection.start)..line_end(text, last.max(selection.start))
}

fn lines(text: &str, range: &Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = range.start;
    for line in text[range.clone()].split('\n') {
        out.push(at..at + line.len());
        at += line.len() + 1;
    }
    out
}

fn line_commented(line: &str) -> bool {
    line.trim_start().starts_with("--")
}

fn line_comment_change(text: &str, range: Range<usize>, selection: &Range<usize>) -> Change {
    let rows: Vec<Range<usize>> = lines(text, &range)
        .into_iter()
        .filter(|row| !text[row.clone()].trim().is_empty())
        .collect();
    let all = !rows.is_empty() && rows.iter().all(|row| line_commented(&text[row.clone()]));
    let indent = |row: &Range<usize>| {
        let line = &text[row.clone()];
        line.len() - line.trim_start().len()
    };
    let (edits, inserts): (Vec<_>, Vec<&str>) = if all {
        rows.iter()
            .map(|row| {
                let at = row.start + indent(row);
                let spaced = text[at + 2..row.end].starts_with(' ');
                ((at, 2 + usize::from(spaced), 0), "")
            })
            .unzip()
    } else {
        let at = rows.iter().map(indent).min().unwrap_or(0);
        rows.iter()
            .map(|row| ((row.start + at, 0, 3), "-- "))
            .unzip()
    };
    let edits = Edits(edits);
    Change {
        text: edits.apply(text, range.clone(), &inserts),
        range,
        selection: edits.map(selection.start)..edits.map(selection.end),
    }
}

pub fn toggle_line_comment(text: &str, selection: Range<usize>) -> Change {
    line_comment_change(text, lines_of(text, &selection), &selection)
}

pub fn toggle_block_comment(text: &str, selection: Range<usize>) -> Change {
    let unwrap = |open: usize, close: usize| {
        let inner_start = open + 2 + usize::from(text[open + 2..].starts_with(' '));
        let inner_end = close - usize::from(close > inner_start && text[..close].ends_with(' '));
        let inner = text[inner_start..inner_end].to_owned();
        let edits = Edits(vec![
            (open, inner_start - open, 0),
            (inner_end, close + 2 - inner_end, 0),
        ]);
        Change {
            range: open..close + 2,
            selection: edits.map(selection.start)..edits.map(selection.end),
            text: inner,
        }
    };
    if selection.is_empty() {
        let cursor = selection.start;
        if let Some(open) = text[..cursor].rfind("/*")
            && let Some(close) = text[open + 2..].find("*/").map(|ix| open + 2 + ix)
            && cursor <= close + 2
        {
            return unwrap(open, close);
        }
        return Change {
            range: cursor..cursor,
            text: "/*  */".into(),
            selection: cursor + 3..cursor + 3,
        };
    }
    let part = &text[selection.clone()];
    let open = selection.start + (part.len() - part.trim_start().len());
    let close_end = selection.start + part.trim_end().len();
    let trimmed = &text[open..close_end];
    if trimmed.len() >= 4 && trimmed.starts_with("/*") && trimmed.ends_with("*/") {
        return unwrap(open, close_end - 2);
    }
    Change {
        range: selection.clone(),
        text: format!("/* {part} */"),
        selection: selection.start..selection.end + 6,
    }
}

fn is_separator(line: &str, separator: &str) -> bool {
    !separator.is_empty() && line.trim().eq_ignore_ascii_case(separator)
}

/// The statement at `offset`: its lines between blank and separator lines.
pub fn statement_lines(text: &str, offset: usize, separator: &str) -> Option<Range<usize>> {
    let row = line_start(text, offset)..line_end(text, offset);
    let plain = |row: &Range<usize>| {
        let line = &text[row.clone()];
        !line.trim().is_empty() && !is_separator(line, separator)
    };
    if !plain(&row) {
        return None;
    }
    let mut first = row.clone();
    while first.start > 0 {
        let above = line_start(text, first.start - 1)..first.start - 1;
        if !plain(&above) {
            break;
        }
        first = above;
    }
    let mut last = row;
    while last.end < text.len() {
        let below = last.end + 1..line_end(text, last.end + 1);
        if !plain(&below) {
            break;
        }
        last = below;
    }
    Some(first.start..last.end)
}

/// The statement at the caret, or the selected lines, in or out of a block
/// comment; with `*/` in it, line comments instead.
pub fn toggle_statement_comment(
    text: &str,
    selection: Range<usize>,
    separator: &str,
) -> Option<Change> {
    let range = match selection.is_empty() {
        true => statement_lines(text, selection.start, separator)?,
        false => lines_of(text, &selection),
    };
    let part = &text[range.clone()];
    let rows = lines(text, &range);
    let first = text[rows[0].clone()].trim();
    let last = text[rows[rows.len() - 1].clone()].trim();
    if rows.len() >= 3 && first == "/*" && last == "*/" {
        let (open, close) = (rows[0].clone(), rows[rows.len() - 1].clone());
        let edits = Edits(vec![
            (open.start, open.end + 1 - open.start, 0),
            (close.start - 1, close.end + 1 - close.start, 0),
        ]);
        return Some(Change {
            text: text[open.end + 1..close.start - 1].to_owned(),
            range,
            selection: edits.map(selection.start)..edits.map(selection.end),
        });
    }
    let commented = rows
        .iter()
        .filter(|row| !text[(*row).clone()].trim().is_empty())
        .all(|row| line_commented(&text[row.clone()]));
    if commented || part.contains("*/") {
        return Some(line_comment_change(text, range, &selection));
    }
    let edits = Edits(vec![(range.start, 0, 3), (range.end, 0, 3)]);
    Some(Change {
        text: format!("/*\n{part}\n*/"),
        selection: edits.map(selection.start)..edits.map(selection.end),
        range,
    })
}

/// How Convert to Value List splits and writes values.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueList {
    pub on_lines: bool,
    pub on_commas: bool,
    pub on_semicolons: bool,
    pub on_tabs: bool,
    pub on_spaces: bool,
    pub quote: Option<char>,
    pub bare_numbers: bool,
    pub separator: String,
    pub before: String,
    pub after: String,
    pub wrap: Option<usize>,
}

impl Default for ValueList {
    fn default() -> Self {
        Self {
            on_lines: true,
            on_commas: true,
            on_semicolons: false,
            on_tabs: true,
            on_spaces: false,
            quote: Some('\''),
            bare_numbers: false,
            separator: ", ".into(),
            before: "(".into(),
            after: ")".into(),
            wrap: None,
        }
    }
}

fn is_number(value: &str) -> bool {
    let digits = value.trim_start_matches(['-', '+']);
    let leading_zero = digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.");
    !leading_zero && !digits.is_empty() && digits.parse::<f64>().is_ok()
}

pub fn value_list(text: &str, o: &ValueList) -> String {
    let splits = |c: char| {
        (o.on_lines && matches!(c, '\n' | '\r'))
            || (o.on_commas && c == ',')
            || (o.on_semicolons && c == ';')
            || (o.on_tabs && c == '\t')
            || (o.on_spaces && c == ' ')
    };
    let items: Vec<String> = text
        .split(splits)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            let unquoted = ['\'', '"']
                .into_iter()
                .find(|q| value.len() >= 2 && value.starts_with(*q) && value.ends_with(*q))
                .map(|q| value[1..value.len() - 1].replace(&format!("{q}{q}"), &q.to_string()));
            let value = unquoted.as_deref().unwrap_or(value);
            match o.quote {
                Some(_) if o.bare_numbers && is_number(value) => value.to_owned(),
                Some(q) => format!("{q}{}{q}", value.replace(q, &format!("{q}{q}"))),
                None => value.to_owned(),
            }
        })
        .collect();
    let mut out = o.before.clone();
    let mut width = out.chars().count();
    for (ix, item) in items.iter().enumerate() {
        let piece = match ix + 1 < items.len() {
            true => format!("{item}{}", o.separator),
            false => item.clone(),
        };
        let len = piece.trim_end().chars().count();
        if let Some(wrap) = o.wrap
            && width > 0
            && width + len > wrap
        {
            out.truncate(out.trim_end().len());
            out.push('\n');
            width = 0;
        }
        out.push_str(&piece);
        width += piece.chars().count();
    }
    out.push_str(&o.after);
    out
}

/// A value of a column's type to stand in an INSERT until one is written.
pub fn placeholder(data_type: &str) -> &'static str {
    let ty = data_type.trim().to_ascii_lowercase();
    if ty.ends_with(']') {
        return "'{}'";
    }
    let base = ty.split(['(', ' ']).next().unwrap_or_default();
    let base = base.rsplit('.').next().unwrap_or_default();
    if base.starts_with("bool") {
        return "FALSE";
    }
    const NUMERIC: &[&str] = &[
        "numeric",
        "decimal",
        "dec",
        "number",
        "float",
        "real",
        "double",
        "money",
        "smallmoney",
        "serial",
        "bigserial",
        "smallserial",
        "fixed",
        "binary_float",
        "binary_double",
        "bit",
    ];
    const INTEGERS: &[&str] = &[
        "int",
        "integer",
        "tinyint",
        "smallint",
        "mediumint",
        "bigint",
        "int1",
        "int2",
        "int3",
        "int4",
        "int8",
        "hugeint",
        "pls_integer",
        "binary_integer",
    ];
    let numeric = NUMERIC.iter().any(|n| base.starts_with(n)) || INTEGERS.contains(&base);
    if numeric { "0" } else { "''" }
}

/// The dotted name around `offset`, as written, and its parts.
pub fn name_at(text: &str, offset: usize) -> Option<(Range<usize>, Vec<String>)> {
    let part = |c: char| is_word(c) || matches!(c, '.' | '"' | '`' | '[' | ']');
    let start = offset
        - text[..offset]
            .chars()
            .rev()
            .take_while(|c| part(*c))
            .map(char::len_utf8)
            .sum::<usize>();
    let end = offset
        + text[offset..]
            .chars()
            .take_while(|c| part(*c))
            .map(char::len_utf8)
            .sum::<usize>();
    let written = text[start..end].trim_matches('.');
    if written.is_empty() || written.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let start = start + text[start..end].find(written)?;
    let parts = written
        .split('.')
        .map(|p| p.trim_matches(['"', '`', '[', ']']).to_owned())
        .collect::<Vec<_>>();
    if parts.iter().any(String::is_empty) {
        return None;
    }
    Some((start..start + written.len(), parts))
}

/// A `*` or `alias.*` next to the caret, and its alias.
pub fn star_at(text: &str, offset: usize) -> Option<(Range<usize>, Option<String>)> {
    let at = match (
        text[..offset].ends_with('*'),
        text[offset..].starts_with('*'),
    ) {
        (true, _) => offset - 1,
        (_, true) => offset,
        _ => return None,
    };
    let before = &text[..at];
    match before.strip_suffix('.') {
        Some(head) => {
            let (range, parts) = name_at(head, head.len())?;
            Some((range.start..at + 1, parts.last().cloned()))
        }
        None => Some((at..at + 1, None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_queries() {
        let ms = Syntax::of(Some(Dialect::SqlServer));
        for (text, single) in [
            ("select 1", true),
            ("select * from a union all select * from b", true),
            ("with c as (select 1 as a) select * from c", true),
            ("select * from t where x in (select y from u);", true),
            ("select 1; select 2", false),
            ("select 1 select 2", false),
            ("insert into t select 1", false),
            ("exec p", false),
        ] {
            assert_eq!(single_query(text, ms), single, "{text}");
        }
    }

    #[test]
    fn finds_changes_of_every_row() {
        let pg = Syntax::of(Some(Dialect::Postgres));
        for (text, every) in [
            ("delete from t", Some("DELETE")),
            ("DELETE t", Some("DELETE")),
            ("update t set a = 1", Some("UPDATE")),
            (
                "update t set a = (select max(b) from u where u.id = 1)",
                Some("UPDATE"),
            ),
            (
                "with x as (select 1 where true) delete from t",
                Some("DELETE"),
            ),
            ("-- where\ndelete from t", Some("DELETE")),
            ("delete from t where 'where' = a", None),
            ("update t set a = 1 where current of c", None),
            ("delete t1 from t1 join t2 on t1.id = t2.id", None),
            ("delete top (10) from t", None),
            ("update t set a = 1 limit 5", None),
            ("select * from t", None),
            ("insert into t select * from u", None),
            (
                "create trigger x after delete on t for each row delete from u",
                None,
            ),
        ] {
            assert_eq!(changes_every_row(text, pg), every, "{text}");
        }
    }

    #[test]
    fn statements_split_outside_quotes() {
        let syntax = Syntax::of(Some(Dialect::Postgres));
        let text = "select ';' as a; -- one; two\ncreate function f() returns int as $$ select 1; $$ language sql;\n-- only a comment;";
        assert_eq!(
            statements(text, syntax),
            [
                "select ';' as a",
                "-- one; two\ncreate function f() returns int as $$ select 1; $$ language sql",
            ]
        );
    }

    fn word_texts(text: &str, syntax: Syntax) -> Vec<&str> {
        words(text, syntax).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn words_leave_out_strings_comments_quotes_and_variables() {
        let pg = Syntax::of(Some(Dialect::Postgres));
        let text = "select s.Code, 'Mixed Text' as \"Label\", x::text -- a Comment\n\
                    from t /* c */ where a = $1 and b = $q$ body $q$ and 1e5 > 2";
        assert_eq!(
            word_texts(text, pg),
            [
                "select", "s", "Code", "as", "x", "text", "from", "t", "where", "a", "and", "b",
                "and"
            ]
        );
        let ms = Syntax::of(Some(Dialect::SqlServer));
        assert_eq!(
            word_texts("select [Two Words], @Total, #temp from t", ms),
            ["select", "#temp", "from", "t"]
        );
        let my = Syntax::of(Some(Dialect::MySql));
        assert_eq!(
            word_texts("select 'it\\'s', `Name` # note\nfrom t", my),
            ["select", "from", "t"]
        );
    }

    #[test]
    fn recase_changes_only_the_words_asked() {
        let pg = Syntax::of(Some(Dialect::Postgres));
        let text = "select s.Code, 'Mixed' from Stations s";
        assert_eq!(
            recase(text, 0..text.len(), pg, |_| true),
            "SELECT S.CODE, 'Mixed' FROM STATIONS S"
        );
        assert_eq!(recase(text, 7..13, pg, |_| true), "S.CODE");
        let keywords = [0..6, 23..27];
        let upper = |w: &Range<usize>| keywords.contains(w);
        assert_eq!(
            recase(text, 0..text.len(), pg, upper),
            "SELECT s.code, 'Mixed' FROM stations s"
        );
    }

    fn applied(text: &str, change: &Change) -> String {
        format!(
            "{}{}{}",
            &text[..change.range.start],
            change.text,
            &text[change.range.end..]
        )
    }

    #[test]
    fn line_comments_toggle_on_the_lines_touched() {
        let text = "select *\n  from t\nwhere x";
        let on = toggle_line_comment(text, 3..12);
        let commented = applied(text, &on);
        assert_eq!(commented, "-- select *\n--   from t\nwhere x");
        assert_eq!(on.selection, 6..18);
        let off = toggle_line_comment(&commented, 0..1);
        assert_eq!(applied(&commented, &off), "select *\n--   from t\nwhere x");
        let text = "  a\n\n  -- b";
        let mixed = toggle_line_comment(text, 0..text.len());
        assert_eq!(applied(text, &mixed), "  -- a\n\n  -- -- b");
    }

    #[test]
    fn block_comments_wrap_the_selection_or_open_at_the_caret() {
        let text = "select a, b from t";
        let on = toggle_block_comment(text, 10..11);
        let wrapped = applied(text, &on);
        assert_eq!(wrapped, "select a, /* b */ from t");
        let off = toggle_block_comment(&wrapped, 13..13);
        assert_eq!(applied(&wrapped, &off), text);
        let empty = toggle_block_comment(text, 6..6);
        assert_eq!(applied(text, &empty), "select/*  */ a, b from t");
        assert_eq!(empty.selection, 9..9);
    }

    #[test]
    fn statements_end_at_blank_and_separator_lines() {
        let text = "select 1\nfrom a\n\nselect 2\nGO\nselect 3";
        assert_eq!(statement_lines(text, 3, "GO"), Some(0..15));
        assert_eq!(statement_lines(text, 20, "GO"), Some(17..25));
        assert_eq!(statement_lines(text, 16, "GO"), None);
        let on = toggle_statement_comment(text, 3..3, "GO").unwrap();
        let wrapped = applied(text, &on);
        assert_eq!(
            wrapped,
            "/*\nselect 1\nfrom a\n*/\n\nselect 2\nGO\nselect 3"
        );
        assert_eq!(on.selection, 6..6);
        let off = toggle_statement_comment(&wrapped, 6..6, "GO").unwrap();
        assert_eq!(applied(&wrapped, &off), text);
        let text = "select 1 /* c */\nfrom a";
        let lines = toggle_statement_comment(text, 0..0, "GO").unwrap();
        assert_eq!(applied(text, &lines), "-- select 1 /* c */\n-- from a");
    }

    #[test]
    fn value_lists_quote_split_and_wrap() {
        let o = ValueList::default();
        assert_eq!(
            value_list("DU001\nTI001\n'Sa 001'\n42\nO'Neil\n", &o),
            "('DU001', 'TI001', 'Sa 001', '42', 'O''Neil')"
        );
        let o = ValueList {
            bare_numbers: true,
            wrap: Some(12),
            ..ValueList::default()
        };
        assert_eq!(
            value_list("1, 2.5, 007, abc, -3", &o),
            "(1, 2.5,\n'007',\n'abc', -3)"
        );
    }

    #[test]
    fn placeholders_follow_the_type() {
        for (ty, value) in [
            ("integer", "0"),
            ("numeric(6,1)", "0"),
            ("NUMBER", "0"),
            ("int(11) unsigned", "0"),
            ("tinyint(1)", "0"),
            ("character varying(80)", "''"),
            ("interval", "''"),
            ("hydro.geo_point", "''"),
            ("boolean", "FALSE"),
            ("integer[]", "'{}'"),
            ("double precision", "0"),
        ] {
            assert_eq!(placeholder(ty), value, "{ty}");
        }
    }

    #[test]
    fn queries_that_only_read() {
        let syntax = Syntax::of(Some(Dialect::Postgres));
        for sql in [
            "select * from hydro.rivers",
            "-- photos\nSELECT photo FROM station_photos WHERE caption = 'insert into'",
            "with r as (select 1) select * from r",
            "values (1)",
        ] {
            assert!(reads_only(sql, syntax), "{sql}");
        }
        for sql in [
            "insert into t select * from s",
            "select * into copy from t",
            "with gone as (delete from t returning *) select * from gone",
            "update t set a = 1",
            "exec dbo.report",
            "/* select */ call report()",
            "",
        ] {
            assert!(!reads_only(sql, syntax), "{sql}");
        }
    }

    #[test]
    fn names_and_stars_at_the_caret() {
        let text = "select r.* from hydro.rivers r";
        assert_eq!(
            name_at(text, 20),
            Some((16..28, vec!["hydro".into(), "rivers".into()]))
        );
        assert_eq!(star_at(text, 10), Some((7..10, Some("r".into()))));
        assert_eq!(star_at("select * from t", 8), Some((7..8, None)));
        assert_eq!(star_at("select a from t", 8), None);
        assert_eq!(name_at("a, 12", 5), None);
    }
}
