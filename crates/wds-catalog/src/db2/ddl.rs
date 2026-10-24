//! Names and the simplest DDL statements of Db2. Db2 folds names without
//! quotes to upper case.

pub use crate::Quote;

pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A name as Db2 reads it without quotes: upper case letters, digits, `_`,
/// `$`, `#` and `@`, starting with a letter, and not reserved.
pub(crate) fn bare(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| {
            c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | '$' | '#' | '@')
        })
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

pub fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

pub fn select_top(schema: Option<&str>, table: &str, rows: usize, quote: Quote) -> String {
    let table = match schema {
        Some(schema) => qualified(schema, table, quote),
        None => name(table, quote),
    };
    format!("SELECT * FROM {table} FETCH FIRST {rows} ROWS ONLY")
}

pub fn create_schema(schema: &str, quote: Quote) -> String {
    format!("CREATE SCHEMA {}", name(schema, quote))
}

/// RESTRICT: Db2 drops only an empty schema.
pub fn drop_schema(schema: &str, quote: Quote) -> String {
    format!("DROP SCHEMA {} RESTRICT", name(schema, quote))
}

/// A database is dropped from the instance, not from a connection to it.
pub fn drop_database(database: &str, quote: Quote) -> String {
    format!("DROP DATABASE {}", name(database, quote))
}

/// The statements of a batch, each run on its own and without its `;`. A
/// compound statement, and a routine or trigger made of one, keeps the `;`
/// between its BEGIN and END; `@` ends a statement too, as it does for the
/// command line.
pub fn statements(batch: &str) -> Vec<String> {
    let bytes = batch.as_bytes();
    let mut statements = Vec::new();
    let mut push = |from: usize, to: usize| {
        let statement = batch[from..to].trim();
        if !statement.is_empty() {
            statements.push(statement.to_owned());
        }
    };
    let (mut start, mut at, mut depth) = (0, 0, 0usize);
    // The word before the one read, to tell END IF from END.
    let mut last = String::new();
    while at < bytes.len() {
        match bytes[at] {
            b'\'' | b'"' => {
                let close = bytes[at];
                at += 1;
                while at < bytes.len() {
                    if bytes[at] == close {
                        if bytes.get(at + 1) == Some(&close) {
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
            b';' if depth == 0 => {
                push(start, at);
                at += 1;
                start = at;
            }
            b'@' if bytes
                .get(at + 1)
                .is_none_or(|next| next.is_ascii_whitespace()) =>
            {
                push(start, at);
                at += 1;
                start = at;
                depth = 0;
            }
            c if c.is_ascii_alphabetic() => {
                let end = batch[at..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '#')))
                    .map_or(bytes.len(), |n| at + n);
                let word = batch[at..end].to_ascii_uppercase();
                match word.as_str() {
                    "BEGIN" => depth += 1,
                    "CASE" if last != "END" => depth += 1,
                    // END IF, END LOOP and the like close what never opened.
                    "IF" | "LOOP" | "WHILE" | "FOR" | "REPEAT" if last == "END" => depth += 1,
                    "END" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                last = word;
                at = end;
            }
            _ => at += 1,
        }
    }
    push(start, bytes.len());
    statements
}

/// Db2's reserved words, sorted.
pub const RESERVED: &[&str] = &[
    "ADD",
    "AFTER",
    "ALL",
    "ALLOCATE",
    "ALLOW",
    "ALTER",
    "AND",
    "ANY",
    "AS",
    "ASENSITIVE",
    "ASSOCIATE",
    "ASUTIME",
    "AT",
    "AUDIT",
    "AUX",
    "AUXILIARY",
    "BEFORE",
    "BEGIN",
    "BETWEEN",
    "BUFFERPOOL",
    "BY",
    "CALL",
    "CAPTURE",
    "CASCADED",
    "CASE",
    "CAST",
    "CCSID",
    "CHAR",
    "CHARACTER",
    "CHECK",
    "CLONE",
    "CLOSE",
    "CLUSTER",
    "COLLECTION",
    "COLLID",
    "COLUMN",
    "COMMENT",
    "COMMIT",
    "CONCAT",
    "CONDITION",
    "CONNECT",
    "CONNECTION",
    "CONSTRAINT",
    "CONTAINS",
    "CONTENT",
    "CONTINUE",
    "CREATE",
    "CURRENT",
    "CURRENT_DATE",
    "CURRENT_LC_CTYPE",
    "CURRENT_PATH",
    "CURRENT_SCHEMA",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURSOR",
    "DATA",
    "DATABASE",
    "DAY",
    "DAYS",
    "DBINFO",
    "DECLARE",
    "DEFAULT",
    "DELETE",
    "DESCRIPTOR",
    "DETERMINISTIC",
    "DISABLE",
    "DISALLOW",
    "DISTINCT",
    "DO",
    "DOCUMENT",
    "DOUBLE",
    "DROP",
    "DSSIZE",
    "DYNAMIC",
    "EDITPROC",
    "ELSE",
    "ELSEIF",
    "ENCODING",
    "ENCRYPTION",
    "END",
    "END-EXEC",
    "ENDING",
    "ERASE",
    "ESCAPE",
    "EXCEPT",
    "EXCEPTION",
    "EXECUTE",
    "EXISTS",
    "EXIT",
    "EXPLAIN",
    "EXTERNAL",
    "FENCED",
    "FETCH",
    "FIELDPROC",
    "FINAL",
    "FOR",
    "FREE",
    "FROM",
    "FULL",
    "FUNCTION",
    "GENERATED",
    "GET",
    "GLOBAL",
    "GO",
    "GOTO",
    "GRANT",
    "GROUP",
    "HANDLER",
    "HAVING",
    "HOLD",
    "HOUR",
    "HOURS",
    "IF",
    "IMMEDIATE",
    "IN",
    "INCLUSIVE",
    "INDEX",
    "INHERIT",
    "INNER",
    "INOUT",
    "INSENSITIVE",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "ISOBID",
    "ITERATE",
    "JAR",
    "JOIN",
    "KEEP",
    "KEY",
    "LABEL",
    "LANGUAGE",
    "LATERAL",
    "LC_CTYPE",
    "LEAVE",
    "LEFT",
    "LIKE",
    "LOCAL",
    "LOCALE",
    "LOCATOR",
    "LOCATORS",
    "LOCK",
    "LOCKMAX",
    "LOCKSIZE",
    "LONG",
    "LOOP",
    "MAINTAINED",
    "MATERIALIZED",
    "MICROSECOND",
    "MICROSECONDS",
    "MINUTE",
    "MINUTES",
    "MODIFIES",
    "MONTH",
    "MONTHS",
    "NEXT",
    "NEXTVAL",
    "NO",
    "NONE",
    "NOT",
    "NULL",
    "NULLS",
    "NUMPARTS",
    "OBID",
    "OF",
    "OLD",
    "ON",
    "OPEN",
    "OPTIMIZATION",
    "OPTIMIZE",
    "OR",
    "ORDER",
    "ORGANIZATION",
    "OUT",
    "OUTER",
    "PACKAGE",
    "PADDED",
    "PARAMETER",
    "PART",
    "PARTITION",
    "PARTITIONED",
    "PARTITIONING",
    "PATH",
    "PERIOD",
    "PIECESIZE",
    "PLAN",
    "PRECISION",
    "PREPARE",
    "PREVVAL",
    "PRIOR",
    "PRIQTY",
    "PRIVILEGES",
    "PROCEDURE",
    "PROGRAM",
    "PSID",
    "PUBLIC",
    "QUERY",
    "QUERYNO",
    "READS",
    "REFERENCES",
    "REFRESH",
    "RELEASE",
    "RENAME",
    "REPEAT",
    "RESIGNAL",
    "RESTRICT",
    "RESULT",
    "RESULT_SET_LOCATOR",
    "RETURN",
    "RETURNS",
    "REVOKE",
    "RIGHT",
    "ROLE",
    "ROLLBACK",
    "ROUND_CEILING",
    "ROUND_DOWN",
    "ROUND_FLOOR",
    "ROUND_HALF_DOWN",
    "ROUND_HALF_EVEN",
    "ROUND_HALF_UP",
    "ROUND_UP",
    "ROW",
    "ROWSET",
    "RUN",
    "SAVEPOINT",
    "SCHEMA",
    "SCRATCHPAD",
    "SECOND",
    "SECONDS",
    "SECQTY",
    "SECURITY",
    "SELECT",
    "SENSITIVE",
    "SEQUENCE",
    "SESSION_USER",
    "SET",
    "SIGNAL",
    "SIMPLE",
    "SOME",
    "SOURCE",
    "SPECIFIC",
    "STANDARD",
    "STATEMENT",
    "STATIC",
    "STAY",
    "STOGROUP",
    "STORES",
    "STYLE",
    "SUMMARY",
    "SYNONYM",
    "SYSDATE",
    "SYSTEM",
    "SYSTIMESTAMP",
    "TABLE",
    "TABLESPACE",
    "THEN",
    "TO",
    "TRIGGER",
    "TRUNCATE",
    "TYPE",
    "UNDO",
    "UNION",
    "UNIQUE",
    "UNTIL",
    "UPDATE",
    "USER",
    "USING",
    "VALIDPROC",
    "VALUE",
    "VALUES",
    "VARIABLE",
    "VARIANT",
    "VCAT",
    "VERSION",
    "VIEW",
    "VOLATILE",
    "VOLUMES",
    "WHEN",
    "WHENEVER",
    "WHERE",
    "WHILE",
    "WITH",
    "WLM",
    "XMLCAST",
    "XMLEXISTS",
    "XMLNAMESPACES",
    "YEAR",
    "YEARS",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_words_are_sorted() {
        assert!(RESERVED.windows(2).all(|w| w[0] < w[1]), "{RESERVED:?}");
    }

    #[test]
    fn names_quoted_where_needed() {
        assert_eq!(name("STATIONS", Quote::Needed), "STATIONS");
        assert_eq!(name("stations", Quote::Needed), "\"stations\"");
        assert_eq!(name("ORDER", Quote::Needed), "\"ORDER\"");
        assert_eq!(qualified("HYDRO", "A B", Quote::Needed), "HYDRO.\"A B\"");
    }

    #[test]
    fn compound_statements_keep_their_semicolons() {
        let batch = "\
select 1 from sysibm.sysdummy1;
create procedure hydro.p (in n int)
begin
  declare x int default 0;
  if n > 0 then
    set x = case when n > 9 then 9 else n end;
  end if;
  while x > 0 do
    set x = x - 1;
  end while;
end;
-- the end; of it
values 'a;b';";
        assert_eq!(
            statements(batch),
            [
                "select 1 from sysibm.sysdummy1",
                "create procedure hydro.p (in n int)\nbegin\n  declare x int default 0;\n  if n > 0 then\n    set x = case when n > 9 then 9 else n end;\n  end if;\n  while x > 0 do\n    set x = x - 1;\n  end while;\nend",
                "-- the end; of it\nvalues 'a;b'",
            ]
        );
        assert_eq!(
            statements(
                "create trigger t after insert on x for each row begin atomic\n  set a = 1;\nend@\nvalues 1@"
            ),
            [
                "create trigger t after insert on x for each row begin atomic\n  set a = 1;\nend",
                "values 1"
            ]
        );
    }
}
