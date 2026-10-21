//! Names and the simplest DDL statements of Oracle. Oracle folds names
//! without quotes to upper case.

pub use crate::Quote;

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A name as Oracle reads it without quotes: upper case letters, digits,
/// `_`, `$` and `#`, starting with a letter, and not reserved.
pub(crate) fn bare(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | '$' | '#'))
        && RESERVED.binary_search(&name).is_err()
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
    let table = match schema {
        Some(schema) => qualified(schema, table, quote),
        None => name(table, quote),
    };
    format!("SELECT * FROM {table} FETCH FIRST {rows} ROWS ONLY")
}

/// A schema is a user; one only to own objects has no password.
pub fn create_schema(schema: &str, quote: Quote) -> String {
    format!("CREATE USER {} NO AUTHENTICATION", name(schema, quote))
}

pub fn drop_schema(schema: &str, quote: Quote) -> String {
    format!("DROP USER {} CASCADE", name(schema, quote))
}

/// The database a connection reaches is a pluggable one.
pub fn drop_database(database: &str, quote: Quote) -> String {
    format!(
        "DROP PLUGGABLE DATABASE {} INCLUDING DATAFILES",
        name(database, quote)
    )
}

/// Where the string `text` starts with ends: after its closing quote, a
/// doubled one standing for itself; a q'[…]' string after its delimiter.
pub(crate) fn string_end(text: &str, q_quoted: bool) -> usize {
    if q_quoted && let Some(open) = text[1..].chars().next() {
        let close = match open {
            '[' => ']',
            '(' => ')',
            '{' => '}',
            '<' => '>',
            other => other,
        };
        let from = 1 + open.len_utf8();
        let closing = format!("{close}'");
        return text[from..]
            .find(&closing)
            .map_or(text.len(), |end| from + end + closing.len());
    }
    let bytes = text.as_bytes();
    let mut ix = 1;
    loop {
        match text[ix..].find('\'') {
            None => return text.len(),
            Some(at) => {
                ix += at + 1;
                if bytes.get(ix) == Some(&b'\'') {
                    ix += 1;
                } else {
                    return ix;
                }
            }
        }
    }
}

/// The statements of a batch, each run on its own. A PL/SQL block or unit,
/// or a query declaring functions, is one up to the batch's end; other
/// statements end at a `;` outside strings and comments, left out.
pub fn statements(batch: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut rest = batch.trim();
    while !rest.is_empty() {
        match plsql(rest) {
            Some(Plsql::Unit) => {
                statements.push(rest.to_owned());
                break;
            }
            Some(Plsql::Query) => {
                statements.push(rest.trim_end_matches(';').trim_end().to_owned());
                break;
            }
            None => {}
        }
        let end = statement_end(rest);
        let statement = rest[..end].trim();
        if !statement.is_empty() {
            statements.push(statement.to_owned());
        }
        rest = rest.get(end + 1..).unwrap_or("").trim();
    }
    statements
}

enum Plsql {
    /// A block, or CREATE of a procedure, function, package, type, trigger,
    /// library or Java source: its `;` are its own.
    Unit,
    /// WITH FUNCTION or WITH PROCEDURE: the query after them has no `;`.
    Query,
}

fn plsql(statement: &str) -> Option<Plsql> {
    let mut rest = statement;
    let mut words = Vec::new();
    while words.len() < 8 {
        rest = rest.trim_start();
        if rest.starts_with("--") {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.find("*/").map_or("", |end| &comment[end + 2..]);
        } else if rest.starts_with("<<") && words.is_empty() {
            return Some(Plsql::Unit);
        } else {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '#')))
                .unwrap_or(rest.len());
            if end == 0 {
                break;
            }
            words.push(rest[..end].to_ascii_uppercase());
            rest = &rest[end..];
        }
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["DECLARE" | "BEGIN", ..] => Some(Plsql::Unit),
        ["WITH", "FUNCTION" | "PROCEDURE", ..] => Some(Plsql::Query),
        ["CREATE", rest @ ..] => {
            let unit = rest.iter().find(|word| {
                !matches!(
                    **word,
                    "OR" | "REPLACE"
                        | "EDITIONABLE"
                        | "NONEDITIONABLE"
                        | "EDITIONING"
                        | "AND"
                        | "RESOLVE"
                        | "COMPILE"
                        | "NOFORCE"
                        | "SHARING"
                )
            })?;
            matches!(
                *unit,
                "FUNCTION" | "PROCEDURE" | "PACKAGE" | "TYPE" | "TRIGGER" | "LIBRARY" | "JAVA"
            )
            .then_some(Plsql::Unit)
        }
        _ => None,
    }
}

/// Where the first `;` outside strings, quoted names and comments is, or
/// the end.
fn statement_end(sql: &str) -> usize {
    let mut at = 0;
    while let Some(found) = sql[at..].find([';', '\'', '"', '-', '/']) {
        let start = at + found;
        let rest = &sql[start..];
        at = start
            + if rest.starts_with(';') {
                return start;
            } else if rest.starts_with('\'') {
                string_end(rest, sql[..start].ends_with(['q', 'Q']))
            } else if let Some(name) = rest.strip_prefix('"') {
                name.find('"').map_or(rest.len(), |end| end + 2)
            } else if rest.starts_with("--") {
                rest.find('\n').unwrap_or(rest.len())
            } else if let Some(comment) = rest.strip_prefix("/*") {
                comment.find("*/").map_or(rest.len(), |end| end + 4)
            } else {
                1
            };
    }
    sql.len()
}

/// Oracle's reserved words, sorted.
pub const RESERVED: &[&str] = &[
    "ACCESS",
    "ADD",
    "ALL",
    "ALTER",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "AUDIT",
    "BETWEEN",
    "BY",
    "CHAR",
    "CHECK",
    "CLUSTER",
    "COLUMN",
    "COMMENT",
    "COMPRESS",
    "CONNECT",
    "CREATE",
    "CURRENT",
    "DATE",
    "DECIMAL",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DROP",
    "ELSE",
    "EXCLUSIVE",
    "EXISTS",
    "FILE",
    "FLOAT",
    "FOR",
    "FROM",
    "GRANT",
    "GROUP",
    "HAVING",
    "IDENTIFIED",
    "IMMEDIATE",
    "IN",
    "INCREMENT",
    "INDEX",
    "INITIAL",
    "INSERT",
    "INTEGER",
    "INTERSECT",
    "INTO",
    "IS",
    "LEVEL",
    "LIKE",
    "LOCK",
    "LONG",
    "MAXEXTENTS",
    "MINUS",
    "MLSLABEL",
    "MODE",
    "MODIFY",
    "NOAUDIT",
    "NOCOMPRESS",
    "NOT",
    "NOWAIT",
    "NULL",
    "NUMBER",
    "OF",
    "OFFLINE",
    "ON",
    "ONLINE",
    "OPTION",
    "OR",
    "ORDER",
    "PCTFREE",
    "PRIOR",
    "PUBLIC",
    "RAW",
    "RENAME",
    "RESOURCE",
    "REVOKE",
    "ROW",
    "ROWID",
    "ROWNUM",
    "ROWS",
    "SELECT",
    "SESSION",
    "SET",
    "SHARE",
    "SIZE",
    "SMALLINT",
    "START",
    "SUCCESSFUL",
    "SYNONYM",
    "SYSDATE",
    "TABLE",
    "THEN",
    "TO",
    "TRIGGER",
    "UID",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USER",
    "VALIDATE",
    "VALUES",
    "VARCHAR",
    "VARCHAR2",
    "VIEW",
    "WHENEVER",
    "WHERE",
    "WITH",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upper_case_names_need_no_quotes() {
        assert!(RESERVED.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(
            qualified("HYDRO", "STATIONS", Quote::Needed),
            "HYDRO.STATIONS"
        );
        assert_eq!(name("Stations", Quote::Needed), "\"Stations\"");
        assert_eq!(name("LEVEL", Quote::Needed), "\"LEVEL\"");
        assert_eq!(name("ALERT$LOG", Quote::Needed), "ALERT$LOG");
        assert_eq!(name("STATIONS", Quote::Always), "\"STATIONS\"");
        assert_eq!(
            select_top(Some("HYDRO"), "ALERTS", 1000, Quote::Needed),
            "SELECT * FROM HYDRO.ALERTS FETCH FIRST 1000 ROWS ONLY"
        );
    }

    #[test]
    fn batches_split_into_statements() {
        assert_eq!(
            statements("select 1 from dual;\nselect ';' from dual -- ;\n;\n"),
            ["select 1 from dual", "select ';' from dual -- ;"]
        );
        let block = "-- note\ncreate or replace editionable procedure p is\nbegin\n  null;\nend;";
        assert_eq!(statements(block), [block]);
        assert_eq!(
            statements("insert into t values ('a;b');\nbegin null; end;"),
            ["insert into t values ('a;b')", "begin null; end;"]
        );
        assert_eq!(
            statements(
                "with function f return number is begin return 1; end;\nselect f from dual;"
            ),
            ["with function f return number is begin return 1; end;\nselect f from dual"]
        );
        assert_eq!(
            statements("create table t (a number)"),
            ["create table t (a number)"]
        );
        assert_eq!(
            statements("select q'[;]' from dual; "),
            ["select q'[;]' from dual"]
        );
    }
}
