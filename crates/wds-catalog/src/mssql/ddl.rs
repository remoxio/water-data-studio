//! DDL statements and names for SQL Server objects.

pub use crate::Quote;

pub fn quote_ident(name: &str) -> String {
    format!("[{}]", name.replace(']', "]]"))
}

/// Brackets a name unless it is a regular identifier.
pub fn ident(name: &str) -> String {
    let mut chars = name.chars();
    let regular = chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '@' | '$' | '#'))
        && RESERVED
            .binary_search(&name.to_uppercase().as_str())
            .is_err();
    if regular {
        name.to_owned()
    } else {
        quote_ident(name)
    }
}

pub fn name(name: &str, quote: Quote) -> String {
    match quote {
        Quote::Needed => ident(name),
        Quote::Always => quote_ident(name),
    }
}

/// `schema.name`, or `name` without a schema.
pub fn qualified(schema: &str, name: &str, quote: Quote) -> String {
    if schema.is_empty() {
        self::name(name, quote)
    } else {
        format!("{}.{}", self::name(schema, quote), self::name(name, quote))
    }
}

/// Names as [`ident`] writes them, between dots, commas, white space and
/// parentheses, written again in the given quoting.
pub fn requote(text: &str, quote: Quote) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if is_separator(c) {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let len = part_len(rest);
        out.push_str(&name(&unquote(&rest[..len]), quote));
        rest = &rest[len..];
    }
    out
}

/// The length of the dotted name `text` starts with.
pub fn name_len(text: &str) -> usize {
    let mut len = 0;
    loop {
        len += part_len(&text[len..]);
        if text[len..].starts_with('.') {
            len += 1;
        } else {
            return len;
        }
    }
}

fn is_separator(c: char) -> bool {
    matches!(c, '.' | ',' | '(' | ')') || c.is_whitespace()
}

/// The length of the name part `text` starts with, brackets included.
fn part_len(text: &str) -> usize {
    if !text.starts_with('[') {
        return text.find(is_separator).unwrap_or(text.len());
    }
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((at, c)) = chars.next() {
        if c == ']' {
            if chars.peek().is_some_and(|(_, next)| *next == ']') {
                chars.next();
            } else {
                return at + 1;
            }
        }
    }
    text.len()
}

fn unquote(part: &str) -> String {
    match part.strip_prefix('[').and_then(|p| p.strip_suffix(']')) {
        Some(inner) => inner.replace("]]", "]"),
        None => part.to_owned(),
    }
}

/// A module as written (view, trigger, routine) around its `CREATE`,
/// `ALTER` or `CREATE OR ALTER <kind> <name>`: the comments before it, and
/// all after the name.
pub fn split_opening<'a>(definition: &'a str, kind: &str) -> Option<(&'a str, &'a str)> {
    let start = skip_comments(definition);
    let lead = &definition[..definition.len() - start.len()];
    let rest = match keyword(start, "CREATE") {
        Some(rest) => match keyword(rest, "OR") {
            Some(or) => keyword(or, "ALTER")?,
            None => rest,
        },
        None => keyword(start, "ALTER")?,
    };
    let rest = keyword(rest, kind)?;
    Some((lead, &rest[name_len(rest)..]))
}

/// What follows `word` (any case) and the space after it.
pub fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    let text = text.trim_start();
    let rest = text.get(word.len()..)?;
    (text[..word.len()].eq_ignore_ascii_case(word) && rest.starts_with(char::is_whitespace))
        .then(|| rest.trim_start())
}

fn skip_comments(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_start();
        if let Some(rest) = trimmed.strip_prefix("--") {
            text = rest.split_once('\n').map_or("", |(_, rest)| rest);
        } else if let Some(rest) = trimmed.strip_prefix("/*") {
            text = rest.split_once("*/").map_or("", |(_, rest)| rest);
        } else {
            return trimmed;
        }
    }
}

/// Transact-SQL's reserved keywords, sorted.
pub const RESERVED: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "AUTHORIZATION",
    "BACKUP",
    "BEGIN",
    "BETWEEN",
    "BREAK",
    "BROWSE",
    "BULK",
    "BY",
    "CASCADE",
    "CASE",
    "CHECK",
    "CHECKPOINT",
    "CLOSE",
    "CLUSTERED",
    "COALESCE",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "COMPUTE",
    "CONSTRAINT",
    "CONTAINS",
    "CONTAINSTABLE",
    "CONTINUE",
    "CONVERT",
    "CREATE",
    "CROSS",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "CURSOR",
    "DATABASE",
    "DBCC",
    "DEALLOCATE",
    "DECLARE",
    "DEFAULT",
    "DELETE",
    "DENY",
    "DESC",
    "DISK",
    "DISTINCT",
    "DISTRIBUTED",
    "DOUBLE",
    "DROP",
    "DUMP",
    "ELSE",
    "END",
    "ERRLVL",
    "ESCAPE",
    "EXCEPT",
    "EXEC",
    "EXECUTE",
    "EXISTS",
    "EXIT",
    "EXTERNAL",
    "FETCH",
    "FILE",
    "FILLFACTOR",
    "FOR",
    "FOREIGN",
    "FREETEXT",
    "FREETEXTTABLE",
    "FROM",
    "FULL",
    "FUNCTION",
    "GOTO",
    "GRANT",
    "GROUP",
    "HAVING",
    "HOLDLOCK",
    "IDENTITY",
    "IDENTITYCOL",
    "IDENTITY_INSERT",
    "IF",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "KILL",
    "LEFT",
    "LIKE",
    "LINENO",
    "LOAD",
    "MERGE",
    "NATIONAL",
    "NOCHECK",
    "NONCLUSTERED",
    "NOT",
    "NULL",
    "NULLIF",
    "OF",
    "OFF",
    "OFFSETS",
    "ON",
    "OPEN",
    "OPENDATASOURCE",
    "OPENQUERY",
    "OPENROWSET",
    "OPENXML",
    "OPTION",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "PERCENT",
    "PIVOT",
    "PLAN",
    "PRECISION",
    "PRIMARY",
    "PRINT",
    "PROC",
    "PROCEDURE",
    "PUBLIC",
    "RAISERROR",
    "READ",
    "READTEXT",
    "RECONFIGURE",
    "REFERENCES",
    "REPLICATION",
    "RESTORE",
    "RESTRICT",
    "RETURN",
    "REVERT",
    "REVOKE",
    "RIGHT",
    "ROLLBACK",
    "ROWCOUNT",
    "ROWGUIDCOL",
    "RULE",
    "SAVE",
    "SCHEMA",
    "SECURITYAUDIT",
    "SELECT",
    "SEMANTICKEYPHRASETABLE",
    "SEMANTICSIMILARITYDETAILSTABLE",
    "SEMANTICSIMILARITYTABLE",
    "SESSION_USER",
    "SET",
    "SETUSER",
    "SHUTDOWN",
    "SOME",
    "STATISTICS",
    "SYSTEM_USER",
    "TABLE",
    "TABLESAMPLE",
    "TEXTSIZE",
    "THEN",
    "TO",
    "TOP",
    "TRAN",
    "TRANSACTION",
    "TRIGGER",
    "TRUNCATE",
    "TRY_CONVERT",
    "TSEQUAL",
    "UNION",
    "UNIQUE",
    "UNPIVOT",
    "UPDATE",
    "UPDATETEXT",
    "USE",
    "USER",
    "VALUES",
    "VARYING",
    "VIEW",
    "WAITFOR",
    "WHEN",
    "WHERE",
    "WHILE",
    "WITH",
    "WRITETEXT",
];

pub fn create_schema(schema: &str, quote: Quote) -> String {
    format!("CREATE SCHEMA {}", name(schema, quote))
}

pub fn drop_schema(schema: &str, quote: Quote) -> String {
    format!("DROP SCHEMA {}", name(schema, quote))
}

pub fn drop_database(database: &str, quote: Quote) -> String {
    format!("DROP DATABASE {}", name(database, quote))
}

pub fn select_top(schema: Option<&str>, table: &str, rows: usize, quote: Quote) -> String {
    let table = qualified(schema.unwrap_or_default(), table, quote);
    format!("SELECT TOP {rows} * FROM {table}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_bracketed_only_when_needed() {
        assert_eq!(ident("hydro"), "hydro");
        assert_eq!(ident("Stations"), "Stations");
        assert_eq!(ident("vízállás"), "vízállás");
        assert_eq!(ident("_tmp$1"), "_tmp$1");
        assert_eq!(ident("1st"), "[1st]");
        assert_eq!(ident("order"), "[order]");
        assert_eq!(ident("two words"), "[two words]");
        assert_eq!(ident("a]b"), "[a]]b]");
        assert_eq!(ident(""), "[]");
        assert!(RESERVED.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn requoting() {
        assert_eq!(
            requote("hydro.station_code", Quote::Always),
            "[hydro].[station_code]"
        );
        assert_eq!(
            requote("[a]]b].[two words]", Quote::Needed),
            "[a]]b].[two words]"
        );
        assert_eq!(requote("[a]]b].x", Quote::Always), "[a]]b].[x]");
        assert_eq!(
            requote("ps(valid_from)", Quote::Always),
            "[ps]([valid_from])"
        );
        assert_eq!(requote("(a, [b, c])", Quote::Always), "([a], [b, c])");
        assert_eq!(name_len("history.[x)y]) rest"), 13);
        assert_eq!(name_len("parent FOR PATH"), 6);
    }

    #[test]
    fn statements() {
        assert_eq!(
            create_schema("hydro", Quote::Always),
            "CREATE SCHEMA [hydro]"
        );
        assert_eq!(drop_schema("hydro", Quote::Needed), "DROP SCHEMA hydro");
        assert_eq!(
            drop_database("water data", Quote::Needed),
            "DROP DATABASE [water data]"
        );
        assert_eq!(
            select_top(Some("hydro"), "alerts", 1000, Quote::Needed),
            "SELECT TOP 1000 * FROM hydro.alerts"
        );
        assert_eq!(
            select_top(None, "Order", 10, Quote::Needed),
            "SELECT TOP 10 * FROM [Order]"
        );
    }
}
