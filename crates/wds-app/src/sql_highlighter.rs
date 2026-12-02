//! SQL highlighting that copes with separator lines (GO) and `<name>`
//! placeholders: the grammar gets them masked to the same length. Keywords
//! in what the grammar cannot parse, such as GRANT, are colored too. Each
//! edit reparses incrementally. Folds are WDS's own, read from the text,
//! and those made of a selection.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::highlighter::{SyntaxHighlighter, input_highlighter_factory};
use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    Point as TextPoint, Rope,
};
use gpui_kit::*;
use tree_sitter::{Parser, Tree, TreeCursor};

use wds_catalog::Dialect;
use wds_catalog::sql_edit::Syntax;

use crate::options::Options;

/// Has `editor` highlight the dialect's statement separator and reserved
/// words; without a dialect, PostgreSQL's words and the general separator.
pub fn install(
    editor: &mut EditorState,
    dialect: Option<Dialect>,
    cx: &mut Context<EditorState>,
) -> Rc<RefCell<Folds>> {
    let separator = cx.global::<Options>().separator_for(dialect);
    let reserved = reserved(dialect);
    let stock = input_highlighter_factory();
    let folds = Rc::new(RefCell::new(Folds::default()));
    let shared = folds.clone();
    editor.set_highlighter_factory(
        Rc::new(move |language| {
            let inner = stock(language)?;
            Some(Box::new(BatchHighlighter {
                inner,
                separator: separator.clone(),
                syntax: Syntax::of(dialect),
                view: None,
                extras: Extras::new(reserved)?,
                keywords: Vec::new(),
                folds: shared.clone(),
            }) as Box<dyn InputHighlighter>)
        }),
        cx,
    );
    folds
}

/// An editor's folds, by their lines as the editor takes them: the first
/// and the `end` line show, those between are hidden.
#[derive(Default)]
pub struct Folds {
    /// Read from the text.
    auto: Vec<Range<usize>>,
    /// Made of selections; one goes with its first line.
    manual: Vec<Range<usize>>,
}

impl Folds {
    /// One per first line, a selection's before one read from the text.
    pub fn candidates(&self) -> Vec<FoldRange> {
        let mut all: Vec<Range<usize>> = self.manual.iter().chain(&self.auto).cloned().collect();
        all.sort_by_key(|fold| fold.start);
        all.dedup_by_key(|fold| fold.start);
        all.into_iter()
            .map(|fold| FoldRange::new(fold.start, fold.end))
            .collect()
    }

    /// The first lines of the folds that hide `line` or start on it,
    /// innermost first.
    pub fn around(&self, line: usize) -> Vec<usize> {
        let mut around: Vec<FoldRange> = self
            .candidates()
            .into_iter()
            .filter(|fold| fold.start_line <= line && line < fold.end_line.max(fold.start_line + 1))
            .collect();
        around.sort_by_key(|fold| std::cmp::Reverse(fold.start_line));
        around.into_iter().map(|fold| fold.start_line).collect()
    }

    /// Makes `lines`, the first and last of a selection, a fold.
    pub fn add(&mut self, lines: Range<usize>) {
        self.manual.retain(|fold| fold.start != lines.start);
        self.manual.push(lines.start..lines.end + 1);
    }

    /// Takes away the selection's fold starting at `line`, if there is one.
    pub fn remove(&mut self, line: usize) -> bool {
        let before = self.manual.len();
        self.manual.retain(|fold| fold.start != line);
        self.manual.len() < before
    }

    /// Moves the folds made of selections with the lines `edit` adds or
    /// takes away; one whose first line goes goes too.
    fn shift(&mut self, edit: &InputEdit) {
        let start = edit.start_position.row;
        let (old_end, new_end) = (edit.old_end_position.row, edit.new_end_position.row);
        let delta = new_end as isize - old_end as isize;
        let moved = |line: usize| (line as isize + delta).max(0) as usize;
        self.manual.retain_mut(|fold| {
            if old_end < fold.start {
                *fold = moved(fold.start)..moved(fold.end);
            } else if start > fold.start && start < fold.end {
                fold.end = moved(fold.end).max(start + 1);
            } else if start <= fold.start && old_end > fold.start {
                return false;
            }
            fold.end > fold.start + 1
        });
    }
}

fn reserved(dialect: Option<Dialect>) -> &'static [&'static str] {
    match dialect {
        Some(Dialect::SqlServer) => wds_catalog::mssql::ddl::RESERVED,
        Some(Dialect::MySql | Dialect::MariaDb | Dialect::MySql4) => {
            wds_catalog::mysql::ddl::RESERVED
        }
        Some(Dialect::Oracle) => wds_catalog::oracle::ddl::RESERVED,
        Some(Dialect::Sqlite) => wds_catalog::sqlite::ddl::RESERVED,
        Some(Dialect::Db2) => wds_catalog::db2::ddl::RESERVED,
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
            &EVERYWHERE,
            &mut keywords,
        );
        numbers_in(&mut tree.walk(), source, &EVERYWHERE, &mut numbers);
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
fn numbers_in(
    cursor: &mut TreeCursor,
    text: &str,
    within: &Range<usize>,
    found: &mut Vec<Range<usize>>,
) {
    let node = cursor.node();
    if !touches(&node.byte_range(), within) {
        return;
    }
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
            numbers_in(cursor, text, within, found);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
    }
}

const EVERYWHERE: Range<usize> = 0..usize::MAX;

fn touches(node: &Range<usize>, within: &Range<usize>) -> bool {
    node.start < within.end && within.start < node.end
        || (node.is_empty() && within.contains(&node.start))
}

struct BatchHighlighter {
    inner: Box<dyn InputHighlighter>,
    separator: String,
    syntax: Syntax,
    /// The text as the grammar saw it last.
    view: Option<String>,
    extras: Extras,
    /// Separators and the keywords the grammar missed, sorted.
    keywords: Vec<Range<usize>>,
    folds: Rc<RefCell<Folds>>,
}

/// What the grammar's query misses, kept up to date edit by edit: keywords
/// it took for names or could not parse, and number literals.
struct Extras {
    parser: Parser,
    tree: Option<Tree>,
    reserved: &'static [&'static str],
    keywords: Vec<Range<usize>>,
    numbers: Vec<Range<usize>>,
}

impl Extras {
    fn new(reserved: &'static [&'static str]) -> Option<Self> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_sequel::LANGUAGE.into())
            .ok()?;
        Some(Self {
            parser,
            tree: None,
            reserved,
            keywords: Vec::new(),
            numbers: Vec::new(),
        })
    }

    /// `text` after `edit`; without one, read anew.
    fn update(&mut self, text: &str, edit: Option<InputEdit>) {
        let changed = match (self.tree.take(), edit) {
            (Some(mut old), Some(edit)) => {
                old.edit(&tree_sitter::InputEdit {
                    start_byte: edit.start_byte,
                    old_end_byte: edit.old_end_byte,
                    new_end_byte: edit.new_end_byte,
                    start_position: ts_point(edit.start_position),
                    old_end_position: ts_point(edit.old_end_position),
                    new_end_position: ts_point(edit.new_end_position),
                });
                self.tree = self.parser.parse(text, Some(&old));
                self.tree.as_ref().map(|new| {
                    let shift = edit.new_end_byte as isize - edit.old_end_byte as isize;
                    for found in [&mut self.keywords, &mut self.numbers] {
                        found.retain(|r| r.end <= edit.start_byte || r.start >= edit.old_end_byte);
                        for r in found.iter_mut().filter(|r| r.start >= edit.old_end_byte) {
                            *r = (r.start as isize + shift) as usize
                                ..(r.end as isize + shift) as usize;
                        }
                    }
                    let mut ranges: Vec<Range<usize>> = old
                        .changed_ranges(new)
                        .map(|r| r.start_byte..r.end_byte)
                        .collect();
                    // A word next to the edit may have grown into it.
                    ranges.push(edit.start_byte.saturating_sub(1)..edit.new_end_byte + 1);
                    merged(ranges)
                })
            }
            _ => {
                self.tree = self.parser.parse(text, None);
                None
            }
        };
        let Some(tree) = &self.tree else {
            self.keywords.clear();
            self.numbers.clear();
            return;
        };
        let ranges = match changed {
            Some(ranges) => ranges,
            None => {
                self.keywords.clear();
                self.numbers.clear();
                vec![EVERYWHERE]
            }
        };
        for within in &ranges {
            let (mut keywords, mut numbers) = (Vec::new(), Vec::new());
            visit(
                &mut tree.walk(),
                text,
                false,
                self.reserved,
                within,
                &mut keywords,
            );
            numbers_in(&mut tree.walk(), text, within, &mut numbers);
            for (kept, found) in [(&mut self.keywords, keywords), (&mut self.numbers, numbers)] {
                kept.retain(|r| !touches(r, within));
                kept.extend(found.into_iter().filter(|r| touches(r, within)));
            }
        }
        for found in [&mut self.keywords, &mut self.numbers] {
            found.sort_by_key(|r| (r.start, r.end));
            found.dedup();
        }
    }
}

fn ts_point(point: TextPoint) -> tree_sitter::Point {
    tree_sitter::Point::new(point.row, point.column)
}

/// Sorted, with overlapping ranges joined.
fn merged(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => out.push(range),
        }
    }
    out
}

/// The edit that turns `old` into `new`: what lies between their common
/// start and end.
fn edit_between(old: &str, new: &str) -> InputEdit {
    let mut start = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !new.is_char_boundary(start) {
        start -= 1;
    }
    let mut same_end = old[start..]
        .bytes()
        .rev()
        .zip(new[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !new.is_char_boundary(new.len() - same_end) || !old.is_char_boundary(old.len() - same_end)
    {
        same_end -= 1;
    }
    let point = |text: &str, at: usize| {
        let before = &text[..at];
        let row = before.bytes().filter(|b| *b == b'\n').count();
        TextPoint::new(row, at - before.rfind('\n').map_or(0, |ix| ix + 1))
    };
    let (old_end, new_end) = (old.len() - same_end, new.len() - same_end);
    InputEdit {
        start_byte: start,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: point(new, start),
        old_end_position: point(old, old_end),
        new_end_position: point(new, new_end),
    }
}

/// Separator lines as `;`, or as spaces after a statement's own `;` (an
/// empty statement is an error, and errors everywhere stop the parser from
/// reusing its tree); placeholders as ` name `; and where the separators
/// are. `None` when there is nothing to mask.
fn masked(source: &str, separator: &str) -> Option<(String, Vec<Range<usize>>)> {
    let mut masked = String::with_capacity(source.len());
    let mut separators = Vec::new();
    let mut found = false;
    let mut ended = true;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        if !separator.is_empty() && trimmed.eq_ignore_ascii_case(separator) {
            let start = line.len() - line.trim_start().len();
            let end = start + trimmed.len();
            separators.push(masked.len() + start..masked.len() + end);
            masked.push_str(&line[..start]);
            masked.push(if ended { ' ' } else { ';' });
            masked.push_str(&" ".repeat(end - start - 1));
            masked.push_str(&line[end..]);
            found = true;
            ended = true;
            continue;
        }
        let start = masked.len();
        match without_placeholders(line) {
            Some(line) => {
                masked.push_str(&line);
                found = true;
            }
            None => masked.push_str(line),
        }
        let code = masked[start..]
            .split("--")
            .next()
            .unwrap_or_default()
            .trim();
        if !code.is_empty() {
            ended = code.ends_with(';');
        }
    }
    found.then_some((masked, separators))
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
            &EVERYWHERE,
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
    within: &Range<usize>,
    found: &mut Vec<Range<usize>>,
) {
    let node = cursor.node();
    if !touches(&node.byte_range(), within) {
        return;
    }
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
            visit(cursor, text, in_error, reserved, within, found);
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
        given: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some(given) = &given {
            self.folds.borrow_mut().shift(given);
        }
        // The grammar sees the text masked, and the edit as it changed that.
        let source = text.to_string();
        let folds =
            folding.then(|| wds_catalog::folding::folds(&source, self.syntax, &self.separator));
        let (parsed, separators) = match masked(&source, &self.separator) {
            Some((masked, separators)) => (Some(masked), separators),
            None => (None, Vec::new()),
        };
        let is_masked = parsed.is_some();
        let view = parsed.unwrap_or(source);
        let edit = self.view.as_deref().map(|old| edit_between(old, &view));
        // The grammar's folds would be its nodes, not the statements.
        match is_masked {
            true => self
                .inner
                .update(edit, &Rope::from(view.as_str()), false, window, cx),
            false => self.inner.update(edit, text, false, window, cx),
        }
        if let Some(folds) = folds {
            self.folds.borrow_mut().auto = folds;
            // After the editor's own merge of the edit's folds.
            let candidates = self.folds.borrow().candidates();
            cx.defer_in(window, move |editor, _, cx| {
                editor.apply_highlighter_fold_candidates(candidates, cx)
            });
        }
        self.extras.update(&view, edit);
        let mut keywords = separators;
        keywords.extend(self.extras.keywords.iter().cloned());
        keywords.sort_by_key(|range| range.start);
        self.keywords = keywords;
        self.view = Some(view);
    }

    /// Typing fast hands over several edits at once; the last text is all
    /// it takes, as the edit is found by comparing.
    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        let Some(((last, text), before)) = edits.split_last() else {
            return;
        };
        for (edit, _) in before {
            self.folds.borrow_mut().shift(edit);
        }
        self.update(Some(*last), text, folding, window, cx);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let resolver = SqlStyles(resolver);
        let runs = self.inner.styles(range, &resolver);
        with_overlays(runs, &self.keywords, &self.extras.numbers, &resolver)
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        let mut folds = self.folds.borrow_mut();
        folds.auto = wds_catalog::folding::folds(&text.to_string(), self.syntax, &self.separator);
        folds.candidates()
    }

    /// Those of the whole text: [`Self::update`] has read them.
    fn fold_ranges_for_edit(&self, _: Range<usize>, _: &Rope) -> Vec<FoldRange> {
        self.folds.borrow().candidates()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EVERYWHERE, Extras, InputEdit, KEYWORDS, RESERVED, TextPoint, edit_between, keyword_ranges,
        keywords_in, numbers_in, overlay, without_placeholders,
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
        super::visit(
            &mut tree.walk(),
            text,
            false,
            RESERVED,
            &EVERYWHERE,
            &mut found,
        );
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
        numbers_in(&mut tree.walk(), text, &EVERYWHERE, &mut found);
        let numbers: Vec<&str> = found.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(numbers, ["1", "-2.5", "150", "1000"]);
    }

    /// `text` with `start..old_end` replaced, and the edit as the editor tells it.
    fn edit(text: &mut String, start: usize, old_end: usize, insert: &str) -> InputEdit {
        let point = |t: &str, at: usize| {
            let row = t[..at].matches('\n').count();
            TextPoint::new(row, at - t[..at].rfind('\n').map_or(0, |ix| ix + 1))
        };
        let (start_position, old_end_position) = (point(text, start), point(text, old_end));
        text.replace_range(start..old_end, insert);
        let new_end = start + insert.len();
        InputEdit {
            start_byte: start,
            old_end_byte: old_end,
            new_end_byte: new_end,
            start_position,
            old_end_position,
            new_end_position: point(text, new_end),
        }
    }

    #[test]
    fn edits_find_what_a_new_parse_finds() {
        let mut text = String::from(
            "select 1 from t;\nGRANT SELECT ON a.b TO c;\nselect 'x', 22 from u where a > 3;\n",
        );
        let mut extras = Extras::new(RESERVED).unwrap();
        extras.update(&text, None);
        let at = |text: &str, needle: &str| text.find(needle).unwrap();
        type Step<'a> = dyn Fn(&String) -> (usize, usize, &'static str) + 'a;
        let steps: [&Step; 6] = [
            &|t| (at(t, "1 ") + 1, at(t, "1 ") + 1, "0"),
            &|t| (t.len(), t.len(), "DROP MATERIALIZED VIEW v;\n"),
            &|t| (at(t, "GRANT"), at(t, "select 'x'"), ""),
            &|_| (0, 0, "select data from t where 5 < x;\n"),
            &|t| (at(t, "22"), at(t, "22") + 2, "'22'"),
            &|t| (at(t, "where a"), at(t, "where a"), "GRANT ALL ON a TO b; "),
        ];
        for step in steps {
            let (start, old_end, insert) = step(&text);
            let old = text.clone();
            edit(&mut text, start, old_end, insert);
            extras.update(&text, Some(edit_between(&old, &text)));
            let mut fresh = Extras::new(RESERVED).unwrap();
            fresh.update(&text, None);
            assert_eq!(extras.keywords, fresh.keywords, "keywords of {text:?}");
            assert_eq!(extras.numbers, fresh.numbers, "numbers of {text:?}");
        }
        assert!(!extras.numbers.is_empty() && !extras.keywords.is_empty());
    }

    #[test]
    fn separators_end_statements_without_errors() {
        let (masked, separators) =
            super::masked("select 1;\nGO\nselect 2 -- x\n  go\nGO", "GO").unwrap();
        assert_eq!(masked, "select 1;\n  \nselect 2 -- x\n  ; \n  ");
        assert_eq!(separators, [10..12, 29..31, 32..34]);
        let edit = edit_between("ab\ncd", "ab\ncXd");
        assert_eq!(
            (edit.start_byte, edit.old_end_byte, edit.new_end_byte),
            (4, 4, 5)
        );
        assert_eq!(
            (edit.start_position.row, edit.start_position.column),
            (1, 1)
        );
    }

    #[test]
    fn separators_typed_letter_by_letter() {
        let view = |text: &str| super::masked(text, "GO").map_or(text.to_owned(), |m| m.0);
        let mut text = String::from("select 1 from t\n\nselect 2 from u");
        let mut extras = Extras::new(RESERVED).unwrap();
        extras.update(&view(&text), None);
        for (offset, letter) in [(16, "G"), (17, "O"), (18, "\n"), (17, "")] {
            let end = if letter.is_empty() {
                offset + 1
            } else {
                offset
            };
            let old = view(&text);
            edit(&mut text, offset, end, letter);
            let masked = view(&text);
            extras.update(&masked, Some(edit_between(&old, &masked)));
            let mut fresh = Extras::new(RESERVED).unwrap();
            fresh.update(&masked, None);
            assert_eq!(extras.numbers, fresh.numbers, "numbers of {text:?}");
            assert_eq!(extras.keywords, fresh.keywords, "keywords of {text:?}");
        }
    }
}
