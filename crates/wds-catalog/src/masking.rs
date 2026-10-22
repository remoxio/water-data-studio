//! Data masking: which columns of a query's results come from table columns
//! a rule masks. A driver that tells a result column's table and column is
//! taken at its word; for one that does not, the query's SELECT list and
//! FROM clause tell, an unqualified column standing for every table of the
//! FROM clause, so a doubt masks rather than shows.

/// A masked table column; empty parts match any.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub database: &'a str,
    pub schema: &'a str,
    pub table: &'a str,
    pub column: &'a str,
}

/// A result column: its label, and the table column its driver says it
/// comes from, the parts it does not say empty.
#[derive(Debug, Clone, Default)]
pub struct Told {
    pub label: String,
    pub catalog: String,
    pub schema: String,
    pub table: String,
    pub column: String,
}

/// For each result of `sql` run in `database`, each column's masking
/// target, by its index in `targets`.
pub fn masked(
    sql: &str,
    database: &str,
    results: &[Vec<Told>],
    targets: &[Target],
) -> Vec<Vec<Option<usize>>> {
    let selects: Vec<Select> = batches(sql)
        .into_iter()
        .flat_map(|batch| {
            let tokens = tokens(batch);
            statements(&tokens)
                .into_iter()
                .filter_map(select)
                .collect::<Vec<_>>()
        })
        .collect();
    let mut next = 0;
    results
        .iter()
        .map(|columns| {
            let found = (next..selects.len()).find(|ix| selects[*ix].fits(columns));
            if let Some(ix) = found {
                next = ix + 1;
            }
            let sources = found.map(|ix| selects[ix].sources(columns.len()));
            columns
                .iter()
                .enumerate()
                .map(|(position, told)| {
                    let candidates = match told.table.is_empty() || told.column.is_empty() {
                        false => vec![Source {
                            qualifier: vec![
                                if told.catalog.is_empty() {
                                    database.to_owned()
                                } else {
                                    told.catalog.clone()
                                },
                                told.schema.clone(),
                            ],
                            table: told.table.clone(),
                            column: told.column.clone(),
                        }],
                        true => sources
                            .as_ref()
                            .map(|sources| sources[position].clone())
                            .unwrap_or_default()
                            .into_iter()
                            .map(|mut source| {
                                // A star's columns are known by their labels.
                                if source.column.is_empty() {
                                    source.column = told.label.clone();
                                }
                                source
                            })
                            .collect(),
                    };
                    targets.iter().position(|target| {
                        candidates
                            .iter()
                            .any(|source| source.hits(target, database))
                    })
                })
                .collect()
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    /// A quoted name, its quotes taken off.
    Quoted(String),
    Text,
    Number,
    Punct(char),
}

impl Token {
    fn is(&self, keyword: &str) -> bool {
        matches!(self, Token::Word(word) if word.eq_ignore_ascii_case(keyword))
    }

    fn name(&self) -> Option<&str> {
        match self {
            Token::Word(name) | Token::Quoted(name) => Some(name),
            _ => None,
        }
    }
}

fn tokens(sql: &str) -> Vec<Token> {
    let chars: Vec<char> = sql.chars().collect();
    let mut tokens = Vec::new();
    let mut at = 0;
    let until = |from: usize, end: char| {
        (from..chars.len())
            .find(|ix| chars[*ix] == end)
            .unwrap_or(chars.len())
    };
    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied();
        match c {
            _ if c.is_whitespace() => at += 1,
            '-' if next == Some('-') => at = until(at, '\n'),
            '/' if next == Some('*') => {
                at = (at + 2..chars.len())
                    .find(|ix| chars[*ix] == '*' && chars.get(ix + 1) == Some(&'/'))
                    .map_or(chars.len(), |ix| ix + 2)
            }
            '\'' => {
                // Doubled quotes stay inside.
                let mut end = at + 1;
                loop {
                    end = until(end, '\'');
                    if chars.get(end + 1) == Some(&'\'') {
                        end += 2;
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Text);
                at = end + 1;
            }
            '"' | '`' | '[' => {
                let close = match c {
                    '[' => ']',
                    _ => c,
                };
                let end = until(at + 1, close);
                tokens.push(Token::Quoted(
                    chars[at + 1..end.min(chars.len())].iter().collect(),
                ));
                at = end + 1;
            }
            _ if c.is_ascii_digit() => {
                let end = (at..chars.len())
                    .find(|ix| !(chars[*ix].is_ascii_alphanumeric() || chars[*ix] == '.'))
                    .unwrap_or(chars.len());
                tokens.push(Token::Number);
                at = end;
            }
            _ if c.is_alphanumeric() || c == '_' || c == '@' || c == '#' || c == '$' => {
                let end = (at..chars.len())
                    .find(|ix| {
                        let c = chars[*ix];
                        !(c.is_alphanumeric() || c == '_' || c == '@' || c == '#' || c == '$')
                    })
                    .unwrap_or(chars.len());
                tokens.push(Token::Word(chars[at..end].iter().collect()));
                at = end;
            }
            _ => {
                tokens.push(Token::Punct(c));
                at += 1;
            }
        }
    }
    tokens
}

/// The batches between lines of GO alone, with a count or not.
fn batches(sql: &str) -> Vec<&str> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut at = 0;
    for line in sql.split_inclusive('\n') {
        let mut words = line.split_whitespace();
        let go = words.next().is_some_and(|w| w.eq_ignore_ascii_case("go"))
            && words
                .next()
                .is_none_or(|count| count.parse::<u32>().is_ok())
            && words.next().is_none();
        if go {
            batches.push(&sql[start..at]);
            start = at + line.len();
        }
        at += line.len();
    }
    batches.push(&sql[start..]);
    batches
}

/// The statements of a batch: split at semicolons, and, as SQL Server's
/// need none, where a second top-level SELECT or another statement starts.
fn statements(tokens: &[Token]) -> Vec<&[Token]> {
    const JOINING: [&str; 6] = ["union", "all", "intersect", "except", "minus", "distinct"];
    // FOR UPDATE, ON DELETE: not statements.
    const NOT_STARTING: [&str; 2] = ["for", "on"];
    let depths = depths(tokens);
    let mut statements = Vec::new();
    let (mut start, mut selects) = (0, false);
    for (ix, token) in tokens.iter().enumerate() {
        let before = ix.checked_sub(1).map(|before| &tokens[before]);
        let after = |keywords: &[&str]| before.is_some_and(|t| keywords.iter().any(|k| t.is(k)));
        if *token == Token::Punct(';') {
            statements.push(&tokens[start..ix]);
            (start, selects) = (ix + 1, false);
        } else if depths[ix] == 0 && token.is("select") {
            if selects && !after(&JOINING) {
                statements.push(&tokens[start..ix]);
                start = ix;
            }
            selects = true;
        } else if depths[ix] == 0
            && ix > start
            && STARTING.iter().any(|k| token.is(k))
            && !after(&NOT_STARTING)
        {
            statements.push(&tokens[start..ix]);
            (start, selects) = (ix, false);
        }
    }
    statements.push(&tokens[start..]);
    statements.retain(|statement| !statement.is_empty());
    statements
}

/// A column of a SELECT list.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    /// A table's column, as written: its qualifier parts, its name and its
    /// label.
    Column {
        qualifier: Vec<String>,
        column: String,
        label: String,
    },
    /// Every column of a table, or of every table.
    Star(Option<String>),
    /// Anything else, under its label when it has one.
    Expression(Option<String>),
}

/// A table of a FROM clause: its name parts and alias; no name for a
/// subquery or a function.
#[derive(Debug, Clone, PartialEq)]
struct TableRef {
    name: Vec<String>,
    alias: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Select {
    items: Vec<Item>,
    tables: Vec<TableRef>,
}

/// A table column a result column may come from; its table's qualifier
/// parts, the nearest last, and no column for a star's.
#[derive(Debug, Clone, PartialEq)]
struct Source {
    qualifier: Vec<String>,
    table: String,
    column: String,
}

impl Source {
    fn hits(&self, target: &Target, database: &str) -> bool {
        let same = |a: &str, b: &str| a.is_empty() || b.is_empty() || a.eq_ignore_ascii_case(b);
        if !(self.table.eq_ignore_ascii_case(target.table)
            && self.column.eq_ignore_ascii_case(target.column))
        {
            return false;
        }
        // schema.table, database.schema.table, or a MySQL database.table.
        match self.qualifier.as_slice() {
            [] => same(database, target.database),
            [one] => {
                (same(one, target.schema) && same(database, target.database))
                    || one.eq_ignore_ascii_case(target.database)
            }
            [.., db, schema] => same(db, target.database) && same(schema, target.schema),
        }
    }
}

/// What starts a statement other than a query.
const STARTING: [&str; 12] = [
    "insert", "update", "delete", "merge", "exec", "execute", "declare", "print", "create",
    "alter", "drop", "truncate",
];
const SELECT_END: [&str; 2] = ["from", "into"];
const FROM_END: [&str; 16] = [
    "where",
    "group",
    "order",
    "having",
    "union",
    "intersect",
    "except",
    "minus",
    "limit",
    "offset",
    "fetch",
    "for",
    "window",
    "qualify",
    "connect",
    "start",
];
const NOT_ALIAS: [&str; 16] = [
    "on",
    "using",
    "join",
    "inner",
    "left",
    "right",
    "full",
    "outer",
    "cross",
    "natural",
    "where",
    "with",
    "apply",
    "pivot",
    "unpivot",
    "tablesample",
];

/// The top-level SELECT of a statement, after any WITH; none for one that
/// returns no rows, as INSERT ... SELECT.
fn select(tokens: &[Token]) -> Option<Select> {
    if tokens
        .first()
        .is_some_and(|t| STARTING.iter().any(|k| t.is(k)))
    {
        return None;
    }
    let depths = depths(tokens);
    let at = (0..tokens.len()).find(|ix| depths[*ix] == 0 && tokens[*ix].is("select"))?;
    let mut start = at + 1;
    // DISTINCT, ALL, TOP n [PERCENT] [WITH TIES], DISTINCT ON (...).
    loop {
        match tokens.get(start) {
            Some(token) if token.is("distinct") || token.is("all") => start += 1,
            Some(token) if token.is("on") && tokens.get(start + 1) == Some(&Token::Punct('(')) => {
                start = close(tokens, start + 1) + 1;
            }
            Some(token) if token.is("top") => {
                start += 1;
                start = match tokens.get(start) {
                    Some(Token::Punct('(')) => close(tokens, start) + 1,
                    _ => start + 1,
                };
                if tokens.get(start).is_some_and(|t| t.is("percent")) {
                    start += 1;
                }
                if tokens.get(start).is_some_and(|t| t.is("with"))
                    && tokens.get(start + 1).is_some_and(|t| t.is("ties"))
                {
                    start += 2;
                }
            }
            _ => break,
        }
    }
    let end = (start..tokens.len())
        .find(|ix| depths[*ix] == 0 && SELECT_END.iter().any(|k| tokens[*ix].is(k)))
        .unwrap_or(tokens.len());
    if tokens.get(end).is_some_and(|t| t.is("into")) {
        return None;
    }
    let items = split(&tokens[start..end], &depths[start..end])
        .into_iter()
        .map(item)
        .collect();
    let from_end = (end..tokens.len())
        .find(|ix| depths[*ix] == 0 && FROM_END.iter().any(|k| tokens[*ix].is(k)))
        .unwrap_or(tokens.len());
    let tables = match end < tokens.len() {
        true => table_refs(&tokens[end + 1..from_end]),
        false => Vec::new(),
    };
    Some(Select { items, tables })
}

/// Each token's depth in parentheses.
fn depths(tokens: &[Token]) -> Vec<usize> {
    let mut depth = 0usize;
    tokens
        .iter()
        .map(|token| match token {
            Token::Punct('(') => {
                depth += 1;
                depth - 1
            }
            Token::Punct(')') => {
                depth = depth.saturating_sub(1);
                depth
            }
            _ => depth,
        })
        .collect()
}

/// The closing parenthesis of the one at `open`.
fn close(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for (ix, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Punct('(') => depth += 1,
            Token::Punct(')') => {
                depth -= 1;
                if depth == 0 {
                    return ix;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// Split at the commas not in parentheses.
fn split<'a>(tokens: &'a [Token], depths: &[usize]) -> Vec<&'a [Token]> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (ix, token) in tokens.iter().enumerate() {
        if *token == Token::Punct(',') && depths[ix] == depths.first().copied().unwrap_or(0) {
            parts.push(&tokens[start..ix]);
            start = ix + 1;
        }
    }
    parts.push(&tokens[start..]);
    parts.retain(|part| !part.is_empty());
    parts
}

/// Names joined by dots from the start of `tokens`, and how many tokens
/// they take.
fn dotted(tokens: &[Token]) -> (Vec<String>, usize) {
    let mut parts = Vec::new();
    let mut at = 0;
    while let Some(name) = tokens.get(at).and_then(Token::name) {
        parts.push(name.to_owned());
        at += 1;
        if tokens.get(at) == Some(&Token::Punct('.'))
            && tokens.get(at + 1).and_then(Token::name).is_some()
        {
            at += 1;
        } else {
            break;
        }
    }
    (parts, at)
}

fn item(tokens: &[Token]) -> Item {
    if tokens == [Token::Punct('*')] {
        return Item::Star(None);
    }
    if let [.., Token::Punct('.'), Token::Punct('*')] = tokens {
        let (parts, taken) = dotted(tokens);
        if taken + 2 == tokens.len() {
            return Item::Star(parts.last().cloned());
        }
    }
    // SQL Server's label = expression.
    if let [label, Token::Punct('='), rest @ ..] = tokens
        && let Some(label) = label.name()
    {
        return match item(rest) {
            Item::Column {
                qualifier, column, ..
            } => Item::Column {
                qualifier,
                column,
                label: label.to_owned(),
            },
            _ => Item::Expression(Some(label.to_owned())),
        };
    }
    let (parts, taken) = dotted(tokens);
    let rest = &tokens[taken..];
    let label = match rest {
        [] => None,
        [as_, label] if as_.is("as") => label.name(),
        [label] => label.name(),
        _ => {
            return Item::Expression(match tokens {
                [.., as_, label] if as_.is("as") => label.name().map(str::to_owned),
                _ => None,
            });
        }
    };
    match parts.split_last() {
        // A name followed by "(" is a function, which `rest` does not let by.
        Some((column, qualifier)) if !column.is_empty() => Item::Column {
            qualifier: qualifier.to_vec(),
            column: column.clone(),
            label: label.unwrap_or(column).to_owned(),
        },
        _ => Item::Expression(label.map(str::to_owned)),
    }
}

fn table_refs(tokens: &[Token]) -> Vec<TableRef> {
    let depths = depths(tokens);
    let mut tables = Vec::new();
    let mut at = 0;
    let mut expect = true;
    while at < tokens.len() {
        let token = &tokens[at];
        if depths[at] > 0 {
            at += 1;
            continue;
        }
        if *token == Token::Punct(',') || token.is("join") || token.is("apply") {
            expect = true;
            at += 1;
            continue;
        }
        if !expect {
            at += 1;
            continue;
        }
        expect = false;
        let (name, taken) = match token {
            Token::Punct('(') => {
                at = close(tokens, at) + 1;
                (Vec::new(), 0)
            }
            _ => dotted(&tokens[at..]),
        };
        at += taken;
        // A function's arguments.
        let name = match tokens.get(at) {
            Some(Token::Punct('(')) if taken > 0 => {
                at = close(tokens, at) + 1;
                Vec::new()
            }
            _ => name,
        };
        if tokens.get(at).is_some_and(|t| t.is("as")) {
            at += 1;
        }
        let alias = tokens
            .get(at)
            .filter(|t| !NOT_ALIAS.iter().any(|k| t.is(k)))
            .and_then(Token::name)
            .map(str::to_owned);
        if alias.is_some() {
            at += 1;
        }
        tables.push(TableRef { name, alias });
    }
    tables
}

impl Select {
    /// Whether a result of `columns` can be this SELECT's.
    fn fits(&self, columns: &[Told]) -> bool {
        let stars = self
            .items
            .iter()
            .filter(|item| matches!(item, Item::Star(_)))
            .count();
        let named = self.items.len() - stars;
        if (stars == 0 && named != columns.len()) || (stars > 0 && columns.len() < named) {
            return false;
        }
        if stars > 0 {
            return true;
        }
        self.items
            .iter()
            .zip(columns)
            .all(|(item, told)| match item {
                Item::Column { label, .. } | Item::Expression(Some(label)) => {
                    label.eq_ignore_ascii_case(&told.label)
                }
                _ => true,
            })
    }

    /// Where each of `width` result columns may come from.
    fn sources(&self, width: usize) -> Vec<Vec<Source>> {
        let named: Vec<&TableRef> = self.tables.iter().filter(|t| !t.name.is_empty()).collect();
        let of_table = |table: &TableRef, column: &str| {
            let (name, qualifier) = table.name.split_last().expect("named");
            Source {
                qualifier: qualifier.to_vec(),
                table: name.clone(),
                column: column.to_owned(),
            }
        };
        // The tables a qualifier names: by alias, else by name.
        let named_by = |qualifier: &str| -> Vec<&TableRef> {
            let by_alias: Vec<&TableRef> = self
                .tables
                .iter()
                .filter(|t| {
                    t.alias
                        .as_deref()
                        .is_some_and(|a| a.eq_ignore_ascii_case(qualifier))
                })
                .collect();
            match by_alias.is_empty() {
                false => by_alias
                    .into_iter()
                    .filter(|t| !t.name.is_empty())
                    .collect(),
                true => named
                    .iter()
                    .copied()
                    .filter(|t| t.alias.is_none())
                    .filter(|t| {
                        t.name
                            .last()
                            .is_some_and(|n| n.eq_ignore_ascii_case(qualifier))
                    })
                    .collect(),
            }
        };
        let stars = self
            .items
            .iter()
            .filter(|item| matches!(item, Item::Star(_)))
            .count();
        let star_width = match stars {
            0 => 0,
            _ => (width + stars - self.items.len()) / stars,
        };
        let mut sources = Vec::with_capacity(width);
        for item in &self.items {
            match item {
                Item::Column {
                    qualifier, column, ..
                } => sources.push(match qualifier.split_last() {
                    None => named.iter().map(|t| of_table(t, column)).collect(),
                    Some((table, before)) => {
                        let found = named_by(table);
                        match found.is_empty() {
                            false => found.iter().map(|t| of_table(t, column)).collect(),
                            // Named in full, not in the FROM clause.
                            true => vec![Source {
                                qualifier: before.to_vec(),
                                table: table.clone(),
                                column: column.clone(),
                            }],
                        }
                    }
                }),
                Item::Star(qualifier) => {
                    let tables = match qualifier {
                        Some(qualifier) => named_by(qualifier),
                        None => named.clone(),
                    };
                    let star: Vec<Source> = tables.iter().map(|t| of_table(t, "")).collect();
                    sources.extend(std::iter::repeat_n(star, star_width));
                }
                Item::Expression(_) => sources.push(Vec::new()),
            }
        }
        // Stars of uneven widths: the rest as the last star's.
        sources.resize(width, sources.last().cloned().unwrap_or_default());
        sources
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(labels: &[&str]) -> Vec<Told> {
        labels
            .iter()
            .map(|label| Told {
                label: (*label).into(),
                ..Told::default()
            })
            .collect()
    }

    const NAME: Target = Target {
        database: "waterdata",
        schema: "hydro",
        table: "stations",
        column: "name",
    };

    fn masks(sql: &str, labels: &[&str]) -> Vec<bool> {
        masked(sql, "waterdata", &[told(labels)], &[NAME])[0]
            .iter()
            .map(Option::is_some)
            .collect()
    }

    #[test]
    fn aliases_and_joins_mask_their_tables_columns() {
        assert_eq!(
            masks("select name as n, code from hydro.stations", &["n", "code"]),
            [true, false]
        );
        assert_eq!(masks("select name from hydro.rivers", &["name"]), [false]);
        assert_eq!(
            masks(
                "select top 2 s.name, r.name from hydro.stations s join hydro.rivers r on r.river_id = s.river_id",
                &["name", "name"]
            ),
            [true, false]
        );
        assert_eq!(
            masks("select upper(name) from hydro.stations", &["upper"]),
            [false]
        );
        // Unqualified in a join: either table's, so masked.
        assert_eq!(
            masks(
                "SELECT NAME FROM HYDRO.STATIONS S, HYDRO.RIVERS R",
                &["NAME"]
            ),
            [true]
        );
        assert_eq!(
            masks("select n = s.[name] from [hydro].[stations] as s", &["n"]),
            [true]
        );
        // Another schema's table of the name.
        assert_eq!(masks("select name from audit.stations", &["name"]), [false]);
    }

    #[test]
    fn stars_mask_by_label() {
        assert_eq!(
            masks(
                "select * from stations where code = 'a;b'",
                &["code", "name"]
            ),
            [false, true]
        );
        assert_eq!(
            masks(
                "select r.*, s.code from rivers r join stations s using (river_id)",
                &["river_id", "name", "code"]
            ),
            [false, false, false]
        );
    }

    #[test]
    fn statements_need_no_semicolons() {
        let sql = "select top 2 name from hydro.rivers\ninsert into t select name from hydro.rivers\nselect s.name from hydro.stations s union select name from hydro.rivers";
        let results = [told(&["name"]), told(&["name"])];
        let found = masked(sql, "waterdata", &results, &[NAME]);
        assert_eq!(found, [vec![None], vec![Some(0)]]);
        let tokens = tokens(sql);
        assert_eq!(statements(&tokens).len(), 3);
    }

    #[test]
    fn results_follow_their_statements() {
        let sql = "-- first\nselect name from hydro.rivers;\nupdate x set y = 1\ngo\nselect s.name from hydro.stations s";
        let results = [told(&["name"]), told(&["name"])];
        let found = masked(sql, "waterdata", &results, &[NAME]);
        assert_eq!(found, [vec![None], vec![Some(0)]]);
    }

    #[test]
    fn drivers_that_tell_are_taken_at_their_word() {
        let result = vec![Told {
            label: "x".into(),
            catalog: "waterdata".into(),
            table: "stations".into(),
            column: "name".into(),
            ..Told::default()
        }];
        let target = Target { schema: "", ..NAME };
        let found = masked("call some_procedure()", "waterdata", &[result], &[target]);
        assert_eq!(found, [vec![Some(0)]]);
    }
}
