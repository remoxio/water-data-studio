//! SQL highlighting that copes with separator lines (GO) and `<name>`
//! placeholders: the grammar gets them masked to the same length. Keywords
//! in what the grammar cannot parse, such as GRANT, are colored too.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::highlighter::{SyntaxHighlighter, input_highlighter_factory};
use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::*;
use tree_sitter::{Parser, TreeCursor};

use wds_catalog::Dialect;

use crate::options::Options;

/// Has `editor` highlight the dialect's statement separator and reserved
/// words; without a dialect, PostgreSQL's words and the general separator.
pub fn install(editor: &mut EditorState, dialect: Option<Dialect>, cx: &mut Context<EditorState>) {
    let separator = cx.global::<Options>().separator_for(dialect);
    let reserved = reserved(dialect);
    let stock = input_highlighter_factory();
    editor.set_highlighter_factory(
        Rc::new(move |language| {
            let inner = stock(language)?;
            let mut parser = Parser::new();
            parser
                .set_language(&tree_sitter_sequel::LANGUAGE.into())
                .ok()?;
            Some(Box::new(BatchHighlighter {
                inner,
                separator: separator.clone(),
                reserved,
                was_masked: false,
                parser,
                keywords: Vec::new(),
                numbers: Vec::new(),
            }) as Box<dyn InputHighlighter>)
        }),
        cx,
    );
}

fn reserved(dialect: Option<Dialect>) -> &'static [&'static str] {
    match dialect {
        Some(Dialect::SqlServer) => wds_catalog::mssql::ddl::RESERVED,
        Some(Dialect::MySql | Dialect::MariaDb) => wds_catalog::mysql::ddl::RESERVED,
        Some(Dialect::Oracle) => wds_catalog::oracle::ddl::RESERVED,
        Some(Dialect::Sqlite) => wds_catalog::sqlite::ddl::RESERVED,
        _ => RESERVED,
    }
}

/// `source` colored as the editor colors it, for SQL shown outside one.
pub fn runs(
    source: &str,
    dialect: Option<Dialect>,
    theme: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut highlighter = SyntaxHighlighter::new("sql");
    highlighter.update(None, &Rope::from(source), None);
    let resolver = SqlStyles(theme);
    let runs = highlighter.styles(&(0..source.len()), &resolver);
    let mut parser = Parser::new();
    let (mut keywords, mut numbers) = (Vec::new(), Vec::new());
    if source.len() <= MAX_REPARSE
        && parser
            .set_language(&tree_sitter_sequel::LANGUAGE.into())
            .is_ok()
        && let Some(tree) = parser.parse(source, None)
    {
        visit(
            &mut tree.walk(),
            source,
            false,
            reserved(dialect),
            &mut keywords,
        );
        numbers_in(&mut tree.walk(), source, &mut numbers);
    }
    keywords.sort_by_key(|range| range.start);
    with_overlays(runs, &keywords, &numbers, &resolver)
}

/// `runs` with keyword and number colours over the ranges found apart.
fn with_overlays(
    runs: Vec<(Range<usize>, HighlightStyle)>,
    keywords: &[Range<usize>],
    numbers: &[Range<usize>],
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let runs = match resolver.style("keyword") {
        Some(keyword) if !keywords.is_empty() => overlay(runs, keywords, keyword),
        _ => runs,
    };
    match resolver.style("number") {
        Some(number) if !numbers.is_empty() => overlay(runs, numbers, number),
        _ => runs,
    }
}

/// Number literals, which the grammar's query colours as strings: its
/// pattern for them is written for Lua, not for Rust's regex.
fn numbers_in(cursor: &mut TreeCursor, text: &str, found: &mut Vec<Range<usize>>) {
    let node = cursor.node();
    if node.kind() == "literal" {
        let literal = &text[node.byte_range()];
        if literal.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
            && literal
                .trim_start_matches(['-', '+'])
                .parse::<f64>()
                .is_ok()
        {
            found.push(node.byte_range());
        }
        return;
    }
    if cursor.goto_first_child() {
        loop {
            numbers_in(cursor, text, found);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
    }
}

struct BatchHighlighter {
    inner: Box<dyn InputHighlighter>,
    separator: String,
    reserved: &'static [&'static str],
    /// The last text the parser saw was masked.
    was_masked: bool,
    parser: Parser,
    /// Separators and unparsed keywords, sorted.
    keywords: Vec<Range<usize>>,
    numbers: Vec<Range<usize>>,
}

/// Separator lines as `;`, placeholders as ` name `, and where the
/// separators are; `None` when there is nothing to mask.
fn masked(source: &str, separator: &str) -> Option<(String, Vec<Range<usize>>)> {
    let mut masked = String::with_capacity(source.len());
    let mut separators = Vec::new();
    let mut found = false;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        if !separator.is_empty() && trimmed.eq_ignore_ascii_case(separator) {
            let start = line.len() - line.trim_start().len();
            let end = start + trimmed.len();
            separators.push(masked.len() + start..masked.len() + end);
            masked.push_str(&line[..start]);
            masked.push(';');
            masked.push_str(&" ".repeat(end - start - 1));
            masked.push_str(&line[end..]);
            found = true;
        } else if let Some(line) = without_placeholders(line) {
            masked.push_str(&line);
            found = true;
        } else {
            masked.push_str(line);
        }
    }
    found.then_some((masked, separators))
}

impl BatchHighlighter {
    /// SQL keywords in `text`, which the grammar saw, that it did not parse
    /// as keywords.
    fn stray_keywords(&mut self, text: &str) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        self.numbers.clear();
        if text.len() <= MAX_REPARSE
            && let Some(tree) = self.parser.parse(text, None)
        {
            visit(&mut tree.walk(), text, false, self.reserved, &mut found);
            numbers_in(&mut tree.walk(), text, &mut self.numbers);
        }
        found
    }
}

/// Where `source` has keywords, as the editor colors them, and separator lines.
pub fn keyword_ranges(
    source: &str,
    dialect: Option<Dialect>,
    separator: &str,
) -> Vec<Range<usize>> {
    let (text, mut found) =
        masked(source, separator).unwrap_or_else(|| (source.to_owned(), vec![]));
    let mut parser = Parser::new();
    if text.len() <= MAX_REPARSE
        && parser
            .set_language(&tree_sitter_sequel::LANGUAGE.into())
            .is_ok()
        && let Some(tree) = parser.parse(&text, None)
    {
        let mut cursor = tree.walk();
        'walk: loop {
            let node = cursor.node();
            if node.child_count() == 0 && node.kind().starts_with("keyword_") {
                found.push(node.byte_range());
            }
            if cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break 'walk;
                }
            }
        }
        visit(
            &mut tree.walk(),
            &text,
            false,
            reserved(dialect),
            &mut found,
        );
    }
    found.sort_by_key(|range| range.start);
    found
}

/// Beyond this size, keywords the grammar misses stay plain.
const MAX_REPARSE: usize = 512 * 1024;

fn visit(
    cursor: &mut TreeCursor,
    text: &str,
    in_error: bool,
    reserved: &[&str],
    found: &mut Vec<Range<usize>>,
) {
    let node = cursor.node();
    let in_error = in_error || node.is_error();
    if node.child_count() == 0 {
        let quoted = text[node.byte_range()].starts_with(['"', '`', '[']);
        if node.is_error() || (node.kind() == "identifier" && !quoted) {
            keywords_in(text, node.byte_range(), in_error, reserved, found);
        }
        return;
    }
    if node.is_error() {
        // Its own text, between its children.
        let mut at = node.start_byte();
        let mut children = node.walk();
        for child in node.children(&mut children) {
            keywords_in(text, at..child.start_byte(), true, reserved, found);
            at = child.end_byte();
        }
        keywords_in(text, at..node.end_byte(), true, reserved, found);
    }
    if cursor.goto_first_child() {
        loop {
            visit(cursor, text, in_error, reserved, found);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
    }
}

/// Reserved words anywhere; other keywords only where parsing failed.
fn keywords_in(
    text: &str,
    range: Range<usize>,
    unparsed: bool,
    reserved: &[&str],
    found: &mut Vec<Range<usize>>,
) {
    let Some(part) = text.get(range.clone()) else {
        return;
    };
    let mut start = None;
    for (at, c) in part.char_indices().chain([(part.len(), ' ')]) {
        match (c.is_alphanumeric() || c == '_', start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                let word = part[from..at].to_uppercase();
                let quote = |c: Option<char>| matches!(c, Some('"' | '`'));
                let quoted =
                    quote(part[..from].chars().next_back()) || quote(part[at..].chars().next());
                if !quoted
                    && (reserved.contains(&word.as_str())
                        || (unparsed && KEYWORDS.contains(&word.as_str())))
                {
                    found.push(range.start + from..range.start + at);
                }
                start = None;
            }
            _ => {}
        }
    }
}

/// Cannot name anything unquoted.
const RESERVED: &[&str] = &[
    "ALL",
    "ANALYSE",
    "ANALYZE",
    "AND",
    "ANY",
    "ARRAY",
    "AS",
    "ASC",
    "ASYMMETRIC",
    "BOTH",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "CONSTRAINT",
    "CREATE",
    "CURRENT_CATALOG",
    "CURRENT_DATE",
    "CURRENT_ROLE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "DEFAULT",
    "DEFERRABLE",
    "DESC",
    "DISTINCT",
    "DO",
    "ELSE",
    "END",
    "EXCEPT",
    "FALSE",
    "FETCH",
    "FOR",
    "FOREIGN",
    "FROM",
    "GRANT",
    "GROUP",
    "HAVING",
    "IN",
    "INITIALLY",
    "INTERSECT",
    "INTO",
    "LATERAL",
    "LEADING",
    "LIMIT",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "ONLY",
    "OR",
    "ORDER",
    "PLACING",
    "PRIMARY",
    "REFERENCES",
    "RETURNING",
    "SELECT",
    "SESSION_USER",
    "SOME",
    "SYMMETRIC",
    "SYSTEM_USER",
    "TABLE",
    "THEN",
    "TO",
    "TRAILING",
    "TRUE",
    "UNION",
    "UNIQUE",
    "USER",
    "USING",
    "VARIADIC",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
];

const KEYWORDS: &[&str] = &[
    "ADD",
    "ALTER",
    "AUTHORIZATION",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CASCADE",
    "COMMENT",
    "COMMIT",
    "CONCURRENTLY",
    "CROSS",
    "DATA",
    "DATABASE",
    "DEFERRED",
    "DELETE",
    "DROP",
    "EXECUTE",
    "EXISTS",
    "FULL",
    "FUNCTION",
    "IF",
    "ILIKE",
    "IMMEDIATE",
    "INDEX",
    "INNER",
    "INSERT",
    "IS",
    "JOIN",
    "KEY",
    "LEFT",
    "LIKE",
    "MATERIALIZED",
    "NATURAL",
    "NO",
    "OF",
    "OPTION",
    "OUTER",
    "OWNER",
    "PRIVILEGES",
    "PROCEDURE",
    "PUBLIC",
    "REFRESH",
    "RENAME",
    "RESTRICT",
    "REVOKE",
    "RIGHT",
    "ROLLBACK",
    "SCHEMA",
    "SEQUENCE",
    "SET",
    "TABLESPACE",
    "TEMPORARY",
    "TRIGGER",
    "TRUNCATE",
    "UPDATE",
    "VALUES",
    "VIEW",
];
fn without_placeholders(line: &str) -> Option<String> {
    let mut bytes = line.as_bytes().to_vec();
    let mut found = false;
    let mut chars = line.char_indices().peekable();
    while let Some((open, c)) = chars.next() {
        if c != '<' {
            continue;
        }
        let mut name = 0;
        while chars
            .peek()
            .is_some_and(|(_, c)| c.is_alphanumeric() || *c == '_')
        {
            chars.next();
            name += 1;
        }
        if name > 0
            && let Some((close, '>')) = chars.peek().copied()
        {
            chars.next();
            bytes[open] = b' ';
            bytes[close] = b' ';
            found = true;
        }
    }
    found.then(|| String::from_utf8(bytes).unwrap_or_else(|_| line.to_owned()))
}

/// Styles the grammar's captures that the theme has none for, or gives
/// a non-keyword one.
struct SqlStyles<'a>(&'a dyn HighlightStyleResolver);

impl HighlightStyleResolver for SqlStyles<'_> {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let name = match name {
            "storageclass" | "conditional" | "type.qualifier" | "attribute" | "type.builtin" => {
                "keyword"
            }
            "float" => "number",
            // As VS Code: `schema.table` names as constants; aliases, columns
            // and parameters plain.
            "type" => "constant",
            "variable" | "parameter" | "field" => return None,
            name => name,
        };
        self.0.style(name)
    }
}

/// `runs` with `style` over `marks`, which are sorted.
fn overlay(
    runs: Vec<(Range<usize>, HighlightStyle)>,
    marks: &[Range<usize>],
    style: HighlightStyle,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut out = Vec::with_capacity(runs.len());
    for (run, run_style) in runs {
        let mut at = run.start;
        for mark in marks
            .iter()
            .filter(|mark| mark.start < run.end && mark.end > run.start)
        {
            let (start, end) = (mark.start.max(run.start), mark.end.min(run.end));
            if at < start {
                out.push((at..start, run_style));
            }
            out.push((start..end, style));
            at = end;
        }
        if at < run.end {
            out.push((at..run.end, run_style));
        }
    }
    out
}

impl InputHighlighter for BatchHighlighter {
    fn language(&self) -> SharedString {
        self.inner.language()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        // A separator changes the text around an edit too, so the parser
        // starts over.
        let source = text.to_string();
        let (parsed, mut keywords) = match masked(&source, &self.separator) {
            Some((masked, separators)) => {
                self.inner
                    .update(None, &Rope::from(masked.as_str()), folding, window, cx);
                self.was_masked = true;
                (masked, separators)
            }
            None => {
                let edit = if self.was_masked { None } else { edit };
                self.inner.update(edit, text, folding, window, cx);
                self.was_masked = false;
                (source, Vec::new())
            }
        };
        keywords.extend(self.stray_keywords(&parsed));
        keywords.sort_by_key(|range| range.start);
        self.keywords = keywords;
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let resolver = SqlStyles(resolver);
        let runs = self.inner.styles(range, &resolver);
        with_overlays(runs, &self.keywords, &self.numbers, &resolver)
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        match masked(&text.to_string(), &self.separator) {
            Some((masked, _)) => self.inner.fold_ranges(&Rope::from(masked.as_str())),
            None => self.inner.fold_ranges(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        KEYWORDS, RESERVED, keyword_ranges, keywords_in, numbers_in, overlay, without_placeholders,
    };
    use gpui_kit::HighlightStyle;
    use tree_sitter::Parser;

    #[test]
    fn finds_unparsed_keywords() {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_sequel::LANGUAGE.into())
            .unwrap();
        let text = "DROP MATERIALIZED VIEW a.b;\nGRANT SELECT ON a.b TO c;\n\
                    SELECT data, \"on\" FROM t;\nREVOKE ALL ON a.b FROM c;\n";
        let tree = parser.parse(text, None).unwrap();
        let mut found = Vec::new();
        super::visit(&mut tree.walk(), text, false, RESERVED, &mut found);
        let words: Vec<&str> = found.iter().map(|range| &text[range.clone()]).collect();
        assert_eq!(words, ["MATERIALIZED", "GRANT", "ON", "REVOKE"]);
    }

    #[test]
    fn keyword_words() {
        let mut found = Vec::new();
        keywords_in(
            "on hydro_on, TO data \"on\"",
            0..25,
            false,
            RESERVED,
            &mut found,
        );
        assert_eq!(found, [0..2, 13..15]);
        let words = RESERVED.iter().chain(KEYWORDS);
        assert!(words.clone().all(|word| word.to_uppercase() == *word));
        assert!(!KEYWORDS.iter().any(|word| RESERVED.contains(word)));
    }

    #[test]
    fn masks_placeholders() {
        assert_eq!(
            without_placeholders("SET a = <a>, b = <b_2>").as_deref(),
            Some("SET a =  a , b =  b_2 ")
        );
        assert_eq!(without_placeholders("WHERE a <> b AND c < d"), None);
    }

    #[test]
    fn overlays_marks() {
        let (plain, mark) = (
            HighlightStyle::default(),
            HighlightStyle {
                fade_out: Some(0.5),
                ..Default::default()
            },
        );
        assert_eq!(
            overlay(vec![(0..10, plain)], &[2..4, 6..8], mark),
            [
                (0..2, plain),
                (2..4, mark),
                (4..6, plain),
                (6..8, mark),
                (8..10, plain)
            ]
        );
    }

    #[test]
    fn keywords_are_the_words_colored_as_keywords() {
        let text = "select s.Code, count(*) from stations s\nwhere s.status = 'active'\nGO\n";
        let words: Vec<&str> = keyword_ranges(text, None, "GO")
            .into_iter()
            .map(|r| &text[r])
            .collect();
        assert_eq!(words, ["select", "from", "where", "GO"]);
    }

    #[test]
    fn numbers_are_found_apart_from_strings() {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_sequel::LANGUAGE.into())
            .unwrap();
        let text = "select 1, 'x', -2.5, '42' from t where a > 150 limit 1000";
        let tree = parser.parse(text, None).unwrap();
        let mut found = Vec::new();
        numbers_in(&mut tree.walk(), text, &mut found);
        let numbers: Vec<&str> = found.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(numbers, ["1", "-2.5", "150", "1000"]);
    }
}
