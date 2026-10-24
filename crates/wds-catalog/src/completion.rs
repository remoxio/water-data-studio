//! SQL text around the caret, for auto completion: the word being typed with
//! the dotted names before it, and the tables the statement names.

/// What auto completion reads from a server of a dialect.
pub struct Queries {
    /// SQL keywords, upper case. No parameters.
    pub keywords: &'static str,
    pub schemas: &'static str,
    /// A schema's objects: (name, kind). Takes the schema `objects_params`
    /// times.
    pub objects: &'static str,
    pub objects_params: usize,
    /// A table's or view's columns: (name, type). Takes the schema and name.
    pub columns: &'static str,
    /// Objects of this schema need no schema, besides the window's own.
    pub default_schema: &'static str,
    /// One row: the session's schema, which names without one are of where
    /// the window has none (Oracle's and Db2's login's schema).
    pub current_schema: Option<&'static str>,
}

/// `hydro.alerts.le|` has the qualifiers `hydro` and `alerts` and the word `le`.
#[derive(Debug, PartialEq)]
pub struct Context {
    pub qualifiers: Vec<String>,
    pub word: String,
    /// Byte offset where the word starts.
    pub start: usize,
}

/// A table the statement names, with its alias when it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct TableRef {
    /// The name, optionally with its schema first.
    pub name: Vec<String>,
    pub alias: Option<String>,
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn ident_suffix(text: &str) -> usize {
    text.chars()
        .rev()
        .take_while(|c| is_ident(*c))
        .map(char::len_utf8)
        .sum()
}

pub fn context_at(text: &str, offset: usize) -> Context {
    let before = &text[..offset];
    let start = offset - ident_suffix(before);
    let mut qualifiers = Vec::new();
    let mut rest = &before[..start];
    while let Some(head) = rest.strip_suffix('.') {
        if let Some((inner, quote)) = head
            .strip_suffix('"')
            .map(|inner| (inner, '"'))
            .or_else(|| head.strip_suffix('`').map(|inner| (inner, '`')))
        {
            let Some(open) = inner.rfind(quote) else {
                break;
            };
            qualifiers.push(inner[open + 1..].to_owned());
            rest = &inner[..open];
        } else {
            let len = ident_suffix(head);
            if len == 0 {
                break;
            }
            qualifiers.push(head[head.len() - len..].to_owned());
            rest = &head[..head.len() - len];
        }
    }
    qualifiers.reverse();
    Context {
        qualifiers,
        word: before[start..].to_owned(),
        start,
    }
}

/// Whether `offset` is in a string literal or a `--` comment of its line.
pub fn in_literal_or_comment(text: &str, offset: usize) -> bool {
    let line = &text[text[..offset].rfind('\n').map_or(0, |ix| ix + 1)..offset];
    let mut literal = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => literal = !literal,
            '-' if !literal && chars.peek() == Some(&'-') => return true,
            _ => {}
        }
    }
    literal
}

#[derive(Debug, PartialEq)]
enum Token {
    /// A name or keyword; quoted names keep their case.
    Ident {
        text: String,
        quoted: bool,
    },
    Dot,
    Comma,
    Semicolon,
    Open,
    Close,
    Other,
}

/// Tokens with their byte offsets; comments, strings and spaces are left out.
fn tokens(text: &str) -> Vec<(usize, Token)> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((ix, c)) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '-' if chars.peek().is_some_and(|(_, c)| *c == '-') => {
                for (_, c) in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek().is_some_and(|(_, c)| *c == '*') => {
                chars.next();
                let mut star = false;
                for (_, c) in chars.by_ref() {
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
            }
            '\'' => {
                for (_, c) in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                }
            }
            '"' | '`' => {
                let quote = c;
                let mut name = String::new();
                for (_, c) in chars.by_ref() {
                    if c == quote {
                        break;
                    }
                    name.push(c);
                }
                tokens.push((
                    ix,
                    Token::Ident {
                        text: name,
                        quoted: true,
                    },
                ));
            }
            '.' => tokens.push((ix, Token::Dot)),
            ',' => tokens.push((ix, Token::Comma)),
            ';' => tokens.push((ix, Token::Semicolon)),
            '(' => tokens.push((ix, Token::Open)),
            ')' => tokens.push((ix, Token::Close)),
            c if is_ident(c) => {
                let mut name = c.to_string();
                while let Some(&(_, c)) = chars.peek() {
                    if !is_ident(c) {
                        break;
                    }
                    name.push(c);
                    chars.next();
                }
                tokens.push((
                    ix,
                    Token::Ident {
                        text: name,
                        quoted: false,
                    },
                ));
            }
            _ => tokens.push((ix, Token::Other)),
        }
    }
    tokens
}

/// Words that follow a table name but are not its alias.
const NOT_ALIASES: &[&str] = &[
    "as",
    "on",
    "using",
    "where",
    "join",
    "inner",
    "left",
    "right",
    "full",
    "cross",
    "outer",
    "natural",
    "lateral",
    "group",
    "order",
    "having",
    "limit",
    "offset",
    "fetch",
    "for",
    "union",
    "intersect",
    "except",
    "window",
    "set",
    "values",
    "select",
    "returning",
    "default",
    "go",
];

/// The tokens of the statement at `offset`; statements end at semicolons.
fn statement_at(tokens: &[(usize, Token)], offset: usize) -> &[(usize, Token)] {
    let begin = tokens
        .iter()
        .rposition(|(ix, token)| *ix < offset && *token == Token::Semicolon)
        .map_or(0, |ix| ix + 1);
    let end = tokens[begin..]
        .iter()
        .position(|(ix, token)| *ix >= offset && *token == Token::Semicolon)
        .map_or(tokens.len(), |ix| begin + ix);
    &tokens[begin..end]
}

/// The tables named after FROM, JOIN, UPDATE and INTO in the statement at
/// `offset`.
pub fn table_refs(text: &str, offset: usize) -> Vec<TableRef> {
    let tokens = tokens(text);
    let statement: Vec<&Token> = statement_at(&tokens, offset)
        .iter()
        .map(|(_, token)| token)
        .collect();
    let word = |ix: usize| match statement.get(ix) {
        Some(Token::Ident { text, quoted }) => Some((text.clone(), *quoted)),
        _ => None,
    };
    let keyword = |ix: usize, keywords: &[&str]| {
        word(ix).is_some_and(|(text, quoted)| {
            !quoted && keywords.iter().any(|k| text.eq_ignore_ascii_case(k))
        })
    };

    let mut refs = Vec::new();
    let mut ix = 0;
    while ix < statement.len() {
        if !keyword(ix, &["from", "join", "update", "into"]) {
            ix += 1;
            continue;
        }
        let list = keyword(ix, &["from"]);
        ix += 1;
        loop {
            let mut name = Vec::new();
            while let Some((part, _)) = word(ix) {
                name.push(part);
                ix += 1;
                if statement.get(ix) != Some(&&Token::Dot) {
                    break;
                }
                ix += 1;
            }
            if name.is_empty() {
                break;
            }
            if keyword(ix, &["as"]) {
                ix += 1;
            }
            let alias = word(ix)
                .filter(|(text, quoted)| {
                    *quoted || !NOT_ALIASES.iter().any(|k| text.eq_ignore_ascii_case(k))
                })
                .map(|(text, _)| text);
            if alias.is_some() {
                ix += 1;
            }
            refs.push(TableRef { name, alias });
            if !list || statement.get(ix) != Some(&&Token::Comma) {
                break;
            }
            ix += 1;
        }
    }
    refs
}

/// The INSERT of the statement at `offset`.
#[derive(Debug, PartialEq)]
pub struct Insert {
    pub table: Vec<String>,
    pub columns: Vec<String>,
    /// The caret is in the column list.
    pub in_columns: bool,
}

pub fn insert_at(text: &str, offset: usize) -> Option<Insert> {
    let tokens = tokens(text);
    let statement = statement_at(&tokens, offset);
    let word = |ix: usize| match statement.get(ix) {
        Some((_, Token::Ident { text, quoted })) => Some((text.clone(), *quoted)),
        _ => None,
    };
    let keyword = |ix: usize, words: &[&str]| {
        word(ix)
            .is_some_and(|(w, quoted)| !quoted && words.iter().any(|k| w.eq_ignore_ascii_case(k)))
    };
    let mut ix = (0..statement.len()).find(|ix| keyword(*ix, &["insert"]))? + 1;
    while keyword(
        ix,
        &["into", "ignore", "low_priority", "high_priority", "delayed"],
    ) {
        ix += 1;
    }
    let mut table = Vec::new();
    while let Some((part, _)) = word(ix) {
        table.push(part);
        ix += 1;
        if !matches!(statement.get(ix), Some((_, Token::Dot))) {
            break;
        }
        ix += 1;
    }
    if table.is_empty() {
        return None;
    }
    let mut columns = Vec::new();
    let mut in_columns = false;
    if let Some((open, Token::Open)) = statement.get(ix) {
        let mut depth = 0;
        let mut close = None;
        for (at, token) in &statement[ix..] {
            match token {
                Token::Open => depth += 1,
                Token::Close => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(*at);
                        break;
                    }
                }
                Token::Ident { text, .. } if depth == 1 => columns.push(text.clone()),
                _ => {}
            }
        }
        // INSERT INTO t (SELECT …) has a query there.
        if columns
            .first()
            .is_some_and(|c| c.eq_ignore_ascii_case("select"))
        {
            columns.clear();
        } else {
            in_columns = *open < offset && close.is_none_or(|close| offset <= close);
        }
    }
    Some(Insert {
        table,
        columns,
        in_columns,
    })
}

/// The word at `offset` follows FROM, JOIN, INTO, UPDATE or TABLE.
pub fn expects_table(text: &str, offset: usize) -> bool {
    let context = context_at(text, offset);
    if !context.qualifiers.is_empty() {
        return false;
    }
    let before = text[..context.start].trim_end();
    let word = &before[before.len() - ident_suffix(before)..];
    ["from", "join", "into", "update", "table"]
        .iter()
        .any(|k| word.eq_ignore_ascii_case(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn reads_the_word_and_its_qualifiers() {
        let text = "select * from hydro.alerts.le";
        assert_eq!(
            context_at(text, text.len()),
            Context {
                qualifiers: strings(&["hydro", "alerts"]),
                word: "le".into(),
                start: text.len() - 2,
            }
        );
        let text = "select \"My Schema\".";
        assert_eq!(
            context_at(text, text.len()).qualifiers,
            strings(&["My Schema"])
        );
        assert_eq!(
            context_at("sel", 3),
            Context {
                qualifiers: vec![],
                word: "sel".into(),
                start: 0,
            }
        );
        let text = "a + .b";
        assert!(context_at(text, text.len()).qualifiers.is_empty());
    }

    #[test]
    fn literals_and_comments() {
        let text = "select 'it''s', x -- note\nfrom t where a = 'b";
        let at = |needle: &str| text.find(needle).unwrap();
        assert!(!in_literal_or_comment(text, at(", x")));
        assert!(in_literal_or_comment(text, at("s',")));
        assert!(in_literal_or_comment(text, at("note")));
        assert!(!in_literal_or_comment(text, at("from") + 2));
        assert!(in_literal_or_comment(text, text.len()));
    }

    #[test]
    fn finds_tables_and_aliases_of_the_statement() {
        let text = "select 1 from other o;\n\
                    SELECT a.x FROM hydro.alerts AS a, stations s\n\
                    -- from comments\n\
                    INNER JOIN \"Gauges\" g ON g.id = s.id JOIN rivers WHERE x = 'from y';\n\
                    update hydro.stations set name = 'x'";
        let offset = text.find("a.x").unwrap();
        let refs = table_refs(text, offset);
        assert_eq!(
            refs,
            [
                TableRef {
                    name: strings(&["hydro", "alerts"]),
                    alias: Some("a".into()),
                },
                TableRef {
                    name: strings(&["stations"]),
                    alias: Some("s".into()),
                },
                TableRef {
                    name: strings(&["Gauges"]),
                    alias: Some("g".into()),
                },
                TableRef {
                    name: strings(&["rivers"]),
                    alias: None,
                },
            ]
        );
        let last = table_refs(text, text.len());
        assert_eq!(last[0].name, strings(&["hydro", "stations"]));
        assert_eq!(last[0].alias, None);
    }

    #[test]
    fn finds_the_insert_and_its_columns() {
        let text = "select 1;\ninsert into hydro.rivers (river_id, \"Name\") values (1, 'x')";
        let at = |needle: &str| text.find(needle).unwrap();
        let insert = insert_at(text, at("river_id")).unwrap();
        assert_eq!(insert.table, strings(&["hydro", "rivers"]));
        assert_eq!(insert.columns, strings(&["river_id", "Name"]));
        assert!(insert.in_columns);
        assert!(!insert_at(text, at("1, ")).unwrap().in_columns);
        assert_eq!(insert_at(text, 3), None);
        let empty = "INSERT INTO t () VALUES ()";
        assert!(insert_at(empty, 15).unwrap().in_columns);
        let bare = insert_at("insert t values (1)", 5).unwrap();
        assert_eq!((bare.table, bare.columns), (strings(&["t"]), vec![]));
    }

    #[test]
    fn tables_follow_from_join_into_and_update() {
        assert!(expects_table("SELECT * FROM ", 14));
        assert!(expects_table("select * from riv", 17));
        assert!(expects_table("update ", 7));
        assert!(!expects_table("select ", 7));
        assert!(!expects_table("select * from hydro.", 20));
    }
}
