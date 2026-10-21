//! Names and the simplest statements of SQLite. Names are matched without
//! regard to case, and kept as written.

pub use crate::Quote;

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A name SQLite reads without quotes: a letter or `_` first, then letters,
/// digits, `_` and `$`, and not a keyword.
fn bare(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'))
        && RESERVED
            .binary_search(&name.to_ascii_uppercase().as_str())
            .is_err()
}

pub fn name(name: &str, quote: Quote) -> String {
    match quote {
        Quote::Needed if bare(name) => name.to_owned(),
        _ => quote_ident(name),
    }
}

pub fn qualified(schema: &str, name: &str, quote: Quote) -> String {
    if schema.is_empty() {
        self::name(name, quote)
    } else {
        format!("{}.{}", self::name(schema, quote), self::name(name, quote))
    }
}

pub fn select_top(schema: Option<&str>, table: &str, rows: usize, quote: Quote) -> String {
    let table = qualified(schema.unwrap_or_default(), table, quote);
    format!("SELECT * FROM {table} LIMIT {rows}")
}

/// A database of a connection is another file it attaches.
pub fn create_schema(schema: &str, quote: Quote) -> String {
    format!("ATTACH DATABASE '<file>' AS {}", self::name(schema, quote))
}

pub fn drop_schema(schema: &str, quote: Quote) -> String {
    format!("DETACH DATABASE {}", self::name(schema, quote))
}

/// The statements of a batch, each run on its own, as SQLite's driver runs
/// only the first; a trigger's body keeps its `;`s.
pub fn statements(batch: &str) -> Vec<String> {
    let bytes = batch.as_bytes();
    let mut statements = Vec::new();
    let (mut start, mut at) = (0, 0);
    // The statement's first words, and in a trigger's body how deep in
    // BEGIN or CASE it is.
    let mut words: Vec<String> = Vec::new();
    let mut depth = 0usize;
    let mut push = |from: usize, to: usize| {
        let statement = batch[from..to].trim();
        if !statement.is_empty() {
            statements.push(statement.to_owned());
        }
    };
    while at < bytes.len() {
        let b = bytes[at];
        match b {
            b'\'' | b'"' | b'`' | b'[' => {
                let close = if b == b'[' { b']' } else { b };
                at += 1;
                while at < bytes.len() {
                    if bytes[at] == close {
                        if close != b']' && bytes.get(at + 1) == Some(&close) {
                            at += 2;
                            continue;
                        }
                        break;
                    }
                    at += 1;
                }
                at += 1;
            }
            b'-' if bytes.get(at + 1) == Some(&b'-') => {
                at = batch[at..].find('\n').map_or(bytes.len(), |n| at + n);
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at = batch[at + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |n| at + 2 + n + 2);
            }
            b';' => {
                let trigger = words.len() >= 2
                    && words[0] == "CREATE"
                    && words[1..].iter().take(2).any(|w| w == "TRIGGER");
                at += 1;
                if !trigger || depth == 0 && words.iter().any(|w| w == "END") {
                    push(start, at - 1);
                    start = at;
                    words.clear();
                    depth = 0;
                }
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let from = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || bytes[at] == b'_') {
                    at += 1;
                }
                let word = batch[from..at].to_ascii_uppercase();
                match word.as_str() {
                    "BEGIN" | "CASE" => depth += 1,
                    "END" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                // A trigger's END is the one that closes its BEGIN.
                if word == "END" && depth > 0 {
                    continue;
                }
                if words.len() < 4 || word == "END" {
                    words.push(word);
                }
            }
            _ => at += 1,
        }
    }
    push(start, batch.len());
    statements
}

/// The next token of `sql` from `at`, past spaces and comments: a word, a
/// quoted name or string, or one symbol, as (start, end) in bytes.
pub(super) fn token(sql: &str, mut at: usize) -> Option<(usize, usize)> {
    let bytes = sql.as_bytes();
    loop {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if sql[at..].starts_with("--") {
            at = sql[at..].find('\n').map_or(bytes.len(), |n| at + n);
        } else if sql[at..].starts_with("/*") {
            at = sql[at + 2..]
                .find("*/")
                .map_or(bytes.len(), |n| at + 2 + n + 2);
        } else {
            break;
        }
    }
    let &b = bytes.get(at)?;
    let end = match b {
        b'"' | b'`' | b'[' | b'\'' => {
            let close = if b == b'[' { b']' } else { b };
            let mut end = at + 1;
            while end < bytes.len() {
                if bytes[end] == close {
                    if close != b']' && bytes.get(end + 1) == Some(&close) {
                        end += 2;
                        continue;
                    }
                    break;
                }
                end += 1;
            }
            (end + 1).min(bytes.len())
        }
        // A number, with its decimals and exponent.
        b if b.is_ascii_digit()
            || (b == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit)) =>
        {
            let mut end = at + 1;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric()
                    || bytes[end] == b'.'
                    || (matches!(bytes[end], b'+' | b'-') && matches!(bytes[end - 1], b'e' | b'E')))
            {
                end += 1;
            }
            end
        }
        b if b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80 => {
            let mut end = at;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric()
                    || matches!(bytes[end], b'_' | b'$')
                    || bytes[end] >= 0x80)
            {
                end += 1;
            }
            end
        }
        _ => at + sql[at..].chars().next().map_or(1, char::len_utf8),
    };
    Some((at, end))
}

/// The tokens of `sql` from `at` on, as their spans.
pub(super) fn tokens_from(sql: &str, at: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    std::iter::successors(token(sql, at), move |&(_, end)| token(sql, end))
}

/// A name and the database before it, from the token at `start`: its span.
fn name_at(sql: &str, start: (usize, usize)) -> (usize, usize) {
    let mut span = start;
    let mut rest = tokens_from(sql, start.1);
    if let (Some(dot), Some(name)) = (rest.next(), rest.next())
        && &sql[dot.0..dot.1] == "."
    {
        span.1 = name.1;
    }
    span
}

/// Where a CREATE statement names what it makes, with the database before
/// it if any: (start, end) in bytes.
pub fn created_name(statement: &str) -> Option<(usize, usize)> {
    let skipped = [
        "CREATE",
        "TEMP",
        "TEMPORARY",
        "UNIQUE",
        "VIRTUAL",
        "TABLE",
        "VIEW",
        "INDEX",
        "TRIGGER",
        "IF",
        "NOT",
        "EXISTS",
    ];
    let first = tokens_from(statement, 0).find(|&(start, end)| {
        !skipped
            .iter()
            .any(|w| statement[start..end].eq_ignore_ascii_case(w))
    })?;
    Some(name_at(statement, first))
}

/// Where a CREATE TRIGGER statement names its table, after its ON.
pub fn trigger_table(statement: &str) -> Option<(usize, usize)> {
    let mut tokens = tokens_from(statement, 0);
    tokens.find(|&(start, end)| statement[start..end].eq_ignore_ascii_case("ON"))?;
    Some(name_at(statement, tokens.next()?))
}

/// A CREATE INDEX statement's key columns, as written, each with whether it
/// is descending, and its WHERE condition.
pub fn index_parts(statement: &str) -> Option<(Vec<(String, bool)>, String)> {
    let mut tokens = tokens_from(statement, 0);
    tokens.find(|&(start, end)| statement[start..end].eq_ignore_ascii_case("ON"))?;
    let open = tokens.find(|&(start, end)| &statement[start..end] == "(")?;
    let (mut depth, mut from) = (1, open.1);
    let mut items = Vec::new();
    let mut close = None;
    for (start, end) in tokens.by_ref() {
        match &statement[start..end] {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    items.push(&statement[from..start]);
                    close = Some(end);
                    break;
                }
            }
            "," if depth == 1 => {
                items.push(&statement[from..start]);
                from = end;
            }
            _ => {}
        }
    }
    let close = close?;
    let columns = items
        .into_iter()
        .map(|item| {
            let item = item.trim();
            let last = item.rsplit(char::is_whitespace).next().unwrap_or_default();
            if last.eq_ignore_ascii_case("DESC") || last.eq_ignore_ascii_case("ASC") {
                let column = item[..item.len() - last.len()].trim_end().to_owned();
                (column, last.eq_ignore_ascii_case("DESC"))
            } else {
                (item.to_owned(), false)
            }
        })
        .collect();
    let predicate = match token(statement, close) {
        Some((start, end)) if statement[start..end].eq_ignore_ascii_case("WHERE") => statement
            [end..]
            .trim()
            .trim_end_matches(';')
            .trim_end()
            .to_owned(),
        _ => String::new(),
    };
    Some((columns, predicate))
}

/// Whether `text` is one name, quoted or not, rather than an expression.
pub fn is_name(text: &str) -> bool {
    tokens_from(text, 0).count() == 1
        && token(text, 0).is_some_and(|(start, end)| {
            let first = text.as_bytes()[start];
            end == text.len()
                && (first.is_ascii_alphabetic() || matches!(first, b'_' | b'"' | b'`' | b'['))
        })
}

/// A name as written, without its quotes.
pub fn unquoted(name: &str) -> String {
    match name.as_bytes().first() {
        Some(b'"') => name.trim_matches('"').replace("\"\"", "\""),
        Some(b'`') => name.trim_matches('`').replace("``", "`"),
        Some(b'[') => name
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned(),
        _ => name.to_owned(),
    }
}

/// SQLite's keywords, sorted, which a name must be quoted to be.
pub const RESERVED: &[&str] = &[
    "ABORT",
    "ACTION",
    "ADD",
    "AFTER",
    "ALL",
    "ALTER",
    "ALWAYS",
    "ANALYZE",
    "AND",
    "AS",
    "ASC",
    "ATTACH",
    "AUTOINCREMENT",
    "BEFORE",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "CONFLICT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "DATABASE",
    "DEFAULT",
    "DEFERRABLE",
    "DEFERRED",
    "DELETE",
    "DESC",
    "DETACH",
    "DISTINCT",
    "DO",
    "DROP",
    "EACH",
    "ELSE",
    "END",
    "ESCAPE",
    "EXCEPT",
    "EXCLUDE",
    "EXCLUSIVE",
    "EXISTS",
    "EXPLAIN",
    "FAIL",
    "FILTER",
    "FIRST",
    "FOLLOWING",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "GENERATED",
    "GLOB",
    "GROUP",
    "GROUPS",
    "HAVING",
    "IF",
    "IGNORE",
    "IMMEDIATE",
    "IN",
    "INDEX",
    "INDEXED",
    "INITIALLY",
    "INNER",
    "INSERT",
    "INSTEAD",
    "INTERSECT",
    "INTO",
    "IS",
    "ISNULL",
    "JOIN",
    "KEY",
    "LAST",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MATCH",
    "MATERIALIZED",
    "NATURAL",
    "NO",
    "NOT",
    "NOTHING",
    "NOTNULL",
    "NULL",
    "NULLS",
    "OF",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OTHERS",
    "OUTER",
    "OVER",
    "PARTITION",
    "PLAN",
    "PRAGMA",
    "PRECEDING",
    "PRIMARY",
    "QUERY",
    "RAISE",
    "RANGE",
    "RECURSIVE",
    "REFERENCES",
    "REGEXP",
    "REINDEX",
    "RELEASE",
    "RENAME",
    "REPLACE",
    "RESTRICT",
    "RETURNING",
    "RIGHT",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SELECT",
    "SET",
    "TABLE",
    "TEMP",
    "TEMPORARY",
    "THEN",
    "TIES",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "UNBOUNDED",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USING",
    "VACUUM",
    "VALUES",
    "VIEW",
    "VIRTUAL",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
    "WITHOUT",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_are_sorted() {
        assert!(RESERVED.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(RESERVED.len(), 147);
    }

    #[test]
    fn quotes_what_needs_it() {
        assert_eq!(name("stations", Quote::Needed), "stations");
        assert_eq!(name("order", Quote::Needed), "\"order\"");
        assert_eq!(name("a b", Quote::Needed), "\"a b\"");
        assert_eq!(name("stations", Quote::Always), "\"stations\"");
    }

    #[test]
    fn finds_what_a_statement_makes() {
        let view = "CREATE VIEW IF NOT EXISTS main.\"open alerts\" AS select 1";
        let (start, end) = created_name(view).unwrap();
        assert_eq!(&view[start..end], "main.\"open alerts\"");
        let trigger =
            "CREATE TRIGGER t /* on what */ INSTEAD OF UPDATE OF a ON v BEGIN select 1; END";
        let (start, end) = created_name(trigger).unwrap();
        assert_eq!(&trigger[start..end], "t");
        let (start, end) = trigger_table(trigger).unwrap();
        assert_eq!(&trigger[start..end], "v");
        let index = "CREATE UNIQUE INDEX stations_name ON stations (lower(name))";
        let (start, end) = created_name(index).unwrap();
        assert_eq!(&index[start..end], "stations_name");
    }

    #[test]
    fn reads_an_index() {
        let (columns, predicate) = index_parts(
            "CREATE INDEX i ON t (station_id, lower(name) COLLATE nocase DESC, \"day\" ASC) WHERE acknowledged = 0",
        )
        .unwrap();
        assert_eq!(
            columns,
            [
                ("station_id".to_owned(), false),
                ("lower(name) COLLATE nocase".to_owned(), true),
                ("\"day\"".to_owned(), false)
            ]
        );
        assert_eq!(predicate, "acknowledged = 0");
        assert!(is_name("station_id") && is_name("\"day x\""));
        assert!(!is_name("lower(name)") && !is_name("a COLLATE b"));
        assert_eq!(unquoted("\"day x\""), "day x");
    }

    #[test]
    fn splits_statements_but_trigger_bodies() {
        let batch = "create temp table a(x); insert into a values (';');
-- a comment; still one
create trigger t after insert on a begin
  update a set x = case when x = 1 then 2 else 3 end;
  select raise(abort, 'no;');
end;
select * from a
";
        assert_eq!(
            statements(batch),
            [
                "create temp table a(x)",
                "insert into a values (';')",
                "-- a comment; still one\ncreate trigger t after insert on a begin\n  update a set x = case when x = 1 then 2 else 3 end;\n  select raise(abort, 'no;');\nend",
                "select * from a",
            ]
        );
        assert_eq!(statements("select 1;;"), ["select 1"]);
    }
}
