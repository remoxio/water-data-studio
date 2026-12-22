//! A query put together from tables, the joins between their columns and
//! its clauses, as Query Builder draws it, written as SQL for a dialect.

use std::collections::HashSet;

use crate::{Dialect, Quote};

/// A table or view in the query, under a name of its own there.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub schema: String,
    pub name: String,
    /// Unique in the query: the name, or the name and a number.
    pub alias: String,
    pub view: bool,
    /// (name, type)
    pub columns: Vec<(String, String)>,
}

/// A column of a source, by the source's alias.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ColumnRef {
    pub table: String,
    pub column: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Column(ColumnRef),
    /// `table.*`
    All(String),
    /// Written as given.
    Sql(String),
}

impl Expr {
    /// Whether it stands on `table`.
    fn uses(&self, table: &str) -> bool {
        match self {
            Expr::Column(column) => column.table == table,
            Expr::All(all) => all == table,
            Expr::Sql(_) => false,
        }
    }

    /// As a chip shows it.
    pub fn label(&self) -> String {
        match self {
            Expr::Column(column) => format!("{}.{}", column.table, column.column),
            Expr::All(table) => format!("{table}.*"),
            Expr::Sql(sql) => sql.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Func {
    Avg,
    Count,
    Max,
    Min,
    Sum,
}

impl Func {
    pub const ALL: [Func; 5] = [Func::Avg, Func::Count, Func::Max, Func::Min, Func::Sum];

    pub fn name(self) -> &'static str {
        match self {
            Func::Avg => "AVG",
            Func::Count => "COUNT",
            Func::Max => "MAX",
            Func::Min => "MIN",
            Func::Sum => "SUM",
        }
    }
}

/// A column of the result.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub expr: Expr,
    pub func: Option<Func>,
    pub alias: String,
}

impl Output {
    pub fn label(&self) -> String {
        let expr = match self.func {
            Some(func) => format!("{}({})", func.name(), self.expr.label()),
            None => self.expr.label(),
        };
        match self.alias.as_str() {
            "" => expr,
            alias => format!("{expr} AS {alias}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl JoinOp {
    pub const ALL: [JoinOp; 6] = [
        JoinOp::Eq,
        JoinOp::Ne,
        JoinOp::Lt,
        JoinOp::Le,
        JoinOp::Gt,
        JoinOp::Ge,
    ];

    pub fn sql(self) -> &'static str {
        match self {
            JoinOp::Eq => "=",
            JoinOp::Ne => "<>",
            JoinOp::Lt => "<",
            JoinOp::Le => "<=",
            JoinOp::Gt => ">",
            JoinOp::Ge => ">=",
        }
    }
}

/// A column of one table matched with a column of another.
#[derive(Debug, Clone, PartialEq)]
pub struct Join {
    pub left: ColumnRef,
    pub right: ColumnRef,
    pub op: JoinOp,
    /// The left table's rows that match none are kept.
    pub all_left: bool,
    pub all_right: bool,
}

impl Join {
    pub fn kind(&self) -> &'static str {
        match (self.all_left, self.all_right) {
            (false, false) => "Inner Join",
            (true, false) => "Left Outer Join",
            (false, true) => "Right Outer Join",
            (true, true) => "Full Outer Join",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Like,
    NotLike,
    Between,
    NotBetween,
    In,
    NotIn,
    IsNull,
    IsNotNull,
}

impl CondOp {
    pub const ALL: [CondOp; 14] = [
        CondOp::Eq,
        CondOp::Ne,
        CondOp::Lt,
        CondOp::Le,
        CondOp::Gt,
        CondOp::Ge,
        CondOp::Like,
        CondOp::NotLike,
        CondOp::Between,
        CondOp::NotBetween,
        CondOp::In,
        CondOp::NotIn,
        CondOp::IsNull,
        CondOp::IsNotNull,
    ];

    pub fn sql(self) -> &'static str {
        match self {
            CondOp::Eq => "=",
            CondOp::Ne => "<>",
            CondOp::Lt => "<",
            CondOp::Le => "<=",
            CondOp::Gt => ">",
            CondOp::Ge => ">=",
            CondOp::Like => "LIKE",
            CondOp::NotLike => "NOT LIKE",
            CondOp::Between => "BETWEEN",
            CondOp::NotBetween => "NOT BETWEEN",
            CondOp::In => "IN",
            CondOp::NotIn => "NOT IN",
            CondOp::IsNull => "IS NULL",
            CondOp::IsNotNull => "IS NOT NULL",
        }
    }

    pub fn takes_value(self) -> bool {
        !matches!(self, CondOp::IsNull | CondOp::IsNotNull)
    }
}

/// A condition of WHERE, or of HAVING with a function.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub expr: Expr,
    pub func: Option<Func>,
    pub op: CondOp,
    /// BETWEEN's two values with AND between; IN's separated by commas.
    pub value: String,
    /// The values go in quotes.
    pub quote: bool,
}

impl Condition {
    pub fn label(&self) -> String {
        let expr = match self.func {
            Some(func) => format!("{}({})", func.name(), self.expr.label()),
            None => self.expr.label(),
        };
        match self.op.takes_value() {
            true => format!("{expr} {} {}", self.op.sql(), self.values(None)),
            false => format!("{expr} {}", self.op.sql()),
        }
    }

    /// The value as it goes in SQL; as `dialect` quotes text, if given.
    fn values(&self, dialect: Option<Dialect>) -> String {
        let one = |value: &str| match (self.quote, dialect) {
            (true, Some(dialect)) => crate::data_compare::literal(
                Some(value.trim()),
                crate::data_compare::ValueKind::Text,
                dialect,
            ),
            (true, None) => format!("'{}'", value.trim().replace('\'', "''")),
            (false, _) => value.trim().to_owned(),
        };
        match self.op {
            CondOp::Between | CondOp::NotBetween => {
                let lower = self.value.to_ascii_lowercase();
                match lower.find(" and ") {
                    Some(at) => format!(
                        "{} AND {}",
                        one(&self.value[..at]),
                        one(&self.value[at + 5..])
                    ),
                    None => one(&self.value),
                }
            }
            CondOp::In | CondOp::NotIn => {
                let values: Vec<String> = self.value.split(',').map(one).collect();
                format!("({})", values.join(", "))
            }
            _ => one(&self.value),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sort {
    pub expr: Expr,
    pub desc: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub tables: Vec<Source>,
    pub joins: Vec<Join>,
    pub distinct: bool,
    /// None: every column.
    pub columns: Vec<Output>,
    pub filters: Vec<Condition>,
    /// The conditions by number, as `1 AND (2 OR 3)`; empty ANDs them all.
    pub filter_logic: String,
    pub group_by: Vec<Expr>,
    pub having: Vec<Condition>,
    pub having_logic: String,
    pub order_by: Vec<Sort>,
}

/// How names are written.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    pub quote: Quote,
    /// Tables with their schema.
    pub qualify: bool,
}

impl Query {
    /// The alias a new copy of `name` gets.
    pub fn alias_for(&self, name: &str) -> String {
        let taken = |alias: &str| {
            self.tables
                .iter()
                .any(|t| t.alias.eq_ignore_ascii_case(alias))
        };
        if !taken(name) {
            return name.to_owned();
        }
        (2..)
            .map(|n| format!("{name}_{n}"))
            .find(|alias| !taken(alias))
            .expect("some number is free")
    }

    pub fn source(&self, alias: &str) -> Option<&Source> {
        self.tables.iter().find(|t| t.alias == alias)
    }

    /// Takes the table out, and all that stands on it.
    pub fn remove_table(&mut self, alias: &str) {
        self.tables.retain(|t| t.alias != alias);
        self.joins
            .retain(|j| j.left.table != alias && j.right.table != alias);
        self.columns.retain(|c| !c.expr.uses(alias));
        let before = self.filters.len();
        self.filters.retain(|c| !c.expr.uses(alias));
        if self.filters.len() != before {
            self.filter_logic.clear();
        }
        self.group_by.retain(|e| !e.uses(alias));
        let before = self.having.len();
        self.having.retain(|c| !c.expr.uses(alias));
        if self.having.len() != before {
            self.having_logic.clear();
        }
        self.order_by.retain(|s| !s.expr.uses(alias));
    }

    pub fn sql(&self, dialect: Dialect, style: Style) -> Result<String, String> {
        if self.tables.is_empty() {
            return Ok(String::new());
        }
        let name = |name: &str| dialect.name(name, style.quote);
        let expr = |expr: &Expr| match expr {
            Expr::Column(c) => format!("{}.{}", name(&c.table), name(&c.column)),
            Expr::All(table) => format!("{}.*", name(table)),
            Expr::Sql(sql) => sql.clone(),
        };
        let with = |func: Option<Func>, e: &Expr| match func {
            Some(func) => format!("{}({})", func.name(), expr(e)),
            None => expr(e),
        };
        let condition = |c: &Condition| match c.op.takes_value() {
            true => format!(
                "{} {} {}",
                with(c.func, &c.expr),
                c.op.sql(),
                c.values(Some(dialect))
            ),
            false => format!("{} {}", with(c.func, &c.expr), c.op.sql()),
        };
        let list = |items: Vec<String>| items.join(",\n    ");
        let mut sql = String::from("SELECT");
        if self.distinct {
            sql.push_str(" DISTINCT");
        }
        let columns: Vec<String> = match self.columns.is_empty() {
            true => vec!["*".to_owned()],
            false => self
                .columns
                .iter()
                .map(|c| match c.alias.trim() {
                    "" => with(c.func, &c.expr),
                    alias => format!("{} AS {}", with(c.func, &c.expr), name(alias)),
                })
                .collect(),
        };
        sql.push_str(&format!(
            "\n    {}\nFROM\n    {}",
            list(columns),
            self.from(dialect, style)
        ));
        if !self.filters.is_empty() {
            let conditions: Vec<String> = self.filters.iter().map(condition).collect();
            sql.push_str(&format!(
                "\nWHERE\n    {}",
                logic(&self.filter_logic, &conditions)
                    .map_err(|err| format!("Filter logic: {err}"))?
            ));
        }
        if !self.group_by.is_empty() {
            sql.push_str(&format!(
                "\nGROUP BY\n    {}",
                list(self.group_by.iter().map(expr).collect())
            ));
        }
        if !self.having.is_empty() {
            let conditions: Vec<String> = self.having.iter().map(condition).collect();
            sql.push_str(&format!(
                "\nHAVING\n    {}",
                logic(&self.having_logic, &conditions)
                    .map_err(|err| format!("Having logic: {err}"))?
            ));
        }
        if !self.order_by.is_empty() {
            let sorts = self
                .order_by
                .iter()
                .map(|s| format!("{} {}", expr(&s.expr), if s.desc { "DESC" } else { "ASC" }))
                .collect();
            sql.push_str(&format!("\nORDER BY\n    {}", list(sorts)));
        }
        Ok(sql)
    }

    /// The first table, then each joined to those before it; one with no
    /// join to them is a CROSS JOIN.
    fn from(&self, dialect: Dialect, style: Style) -> String {
        let name = |name: &str| dialect.name(name, style.quote);
        let table = |source: &Source| {
            let table = match (style.qualify, source.schema.is_empty()) {
                (true, false) => format!("{}.{}", name(&source.schema), name(&source.name)),
                _ => name(&source.name),
            };
            match source.alias == source.name {
                true => table,
                false => format!("{table} {}", name(&source.alias)),
            }
        };
        let column = |c: &ColumnRef| format!("{}.{}", name(&c.table), name(&c.column));
        let mut placed: HashSet<&str> = HashSet::new();
        let first = &self.tables[0];
        placed.insert(&first.alias);
        let mut from = table(first);
        let mut left: Vec<&Source> = self.tables[1..].iter().collect();
        while !left.is_empty() {
            // A table joined to one placed, else the next in order.
            let next = left
                .iter()
                .position(|t| {
                    self.joins.iter().any(|j| {
                        (j.left.table == t.alias && placed.contains(j.right.table.as_str()))
                            || (j.right.table == t.alias && placed.contains(j.left.table.as_str()))
                    })
                })
                .unwrap_or(0);
            let source = left.remove(next);
            let joins: Vec<&Join> = self
                .joins
                .iter()
                .filter(|j| {
                    (j.left.table == source.alias && placed.contains(j.right.table.as_str()))
                        || (j.right.table == source.alias && placed.contains(j.left.table.as_str()))
                })
                .collect();
            match joins.first() {
                None => from.push_str(&format!("\n    CROSS JOIN {}", table(source))),
                Some(first) => {
                    // Rows kept of the tables placed, and of the new one.
                    let (placed_all, new_all) = match first.right.table == source.alias {
                        true => (first.all_left, first.all_right),
                        false => (first.all_right, first.all_left),
                    };
                    let kind = match (placed_all, new_all) {
                        (false, false) => "INNER JOIN",
                        (true, false) => "LEFT OUTER JOIN",
                        (false, true) => "RIGHT OUTER JOIN",
                        (true, true) => "FULL OUTER JOIN",
                    };
                    let on: Vec<String> = joins
                        .iter()
                        .map(|j| format!("{} {} {}", column(&j.left), j.op.sql(), column(&j.right)))
                        .collect();
                    from.push_str(&format!(
                        "\n    {kind} {}\n    ON {}",
                        table(source),
                        on.join(" AND ")
                    ));
                }
            }
            placed.insert(&source.alias);
        }
        from
    }
}

/// The conditions put together as `logic` says, by their numbers; no logic
/// ANDs them all.
pub fn logic(logic: &str, conditions: &[String]) -> Result<String, String> {
    let all = || {
        conditions
            .iter()
            .map(|c| format!("({c})"))
            .collect::<Vec<_>>()
            .join(" AND\n    ")
    };
    if logic.trim().is_empty() {
        return Ok(all());
    }
    let mut out = String::new();
    let mut depth = 0i32;
    let mut used = HashSet::new();
    let chars: Vec<char> = logic.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let number: usize = chars[start..i]
                .iter()
                .collect::<String>()
                .parse()
                .unwrap_or(0);
            let condition = number
                .checked_sub(1)
                .and_then(|ix| conditions.get(ix))
                .ok_or_else(|| format!("there is no condition {number}"))?;
            used.insert(number);
            out.push_str(&format!("({condition})"));
            continue;
        }
        if c.is_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_alphabetic() {
                i += 1;
            }
            let word = chars[start..i].iter().collect::<String>().to_uppercase();
            if !matches!(word.as_str(), "AND" | "OR" | "NOT") {
                return Err(format!("\"{word}\" is not AND, OR or NOT"));
            }
            out.push_str(&format!(" {word} "));
            continue;
        }
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c.is_whitespace() => {
                i += 1;
                continue;
            }
            c => return Err(format!("\"{c}\" does not belong here")),
        }
        if depth < 0 {
            return Err("a parenthesis is closed that was not opened".into());
        }
        out.push(c);
        i += 1;
    }
    if depth != 0 {
        return Err("a parenthesis is not closed".into());
    }
    if let Some(missing) = (1..=conditions.len()).find(|n| !used.contains(n)) {
        return Err(format!("condition {missing} is not in it"));
    }
    Ok(out
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("( ", "(")
        .replace(" )", ")"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(name: &str, columns: &[&str]) -> Source {
        Source {
            schema: "hydro".into(),
            name: name.into(),
            alias: name.into(),
            view: false,
            columns: columns
                .iter()
                .map(|c| (c.to_string(), String::new()))
                .collect(),
        }
    }

    fn column(table: &str, column: &str) -> ColumnRef {
        ColumnRef {
            table: table.into(),
            column: column.into(),
        }
    }

    const QUOTED: Style = Style {
        quote: Quote::Always,
        qualify: true,
    };

    #[test]
    fn one_table_selects_everything() {
        let query = Query {
            tables: vec![source("stations", &["station_id", "name"])],
            ..Query::default()
        };
        assert_eq!(
            query.sql(Dialect::Postgres, QUOTED).unwrap(),
            "SELECT\n    *\nFROM\n    \"hydro\".\"stations\""
        );
    }

    #[test]
    fn joins_follow_the_columns_and_their_rows() {
        let mut query = Query {
            tables: vec![
                source("stations", &["station_id", "river_id", "name"]),
                source("rivers", &["river_id", "name"]),
                source("alerts", &["station_id"]),
            ],
            ..Query::default()
        };
        query.joins.push(Join {
            left: column("stations", "river_id"),
            right: column("rivers", "river_id"),
            op: JoinOp::Eq,
            all_left: true,
            all_right: false,
        });
        query.columns = vec![
            Output {
                expr: Expr::Column(column("rivers", "name")),
                func: None,
                alias: "river".into(),
            },
            Output {
                expr: Expr::Column(column("stations", "name")),
                func: Some(Func::Count),
                alias: String::new(),
            },
        ];
        query.group_by.push(Expr::Column(column("rivers", "name")));
        query.order_by.push(Sort {
            expr: Expr::Column(column("rivers", "name")),
            desc: true,
        });
        let style = Style {
            quote: Quote::Needed,
            qualify: false,
        };
        assert_eq!(
            query.sql(Dialect::Postgres, style).unwrap(),
            "SELECT\n    rivers.name AS river,\n    COUNT(stations.name)\nFROM\n    stations\n    \
             LEFT OUTER JOIN rivers\n    ON stations.river_id = rivers.river_id\n    \
             CROSS JOIN alerts\nGROUP BY\n    rivers.name\nORDER BY\n    rivers.name DESC"
        );
    }

    #[test]
    fn a_join_from_the_new_table_keeps_the_right_rows() {
        let query = Query {
            tables: vec![
                source("rivers", &["river_id"]),
                source("stations", &["river_id"]),
            ],
            joins: vec![Join {
                left: column("stations", "river_id"),
                right: column("rivers", "river_id"),
                op: JoinOp::Eq,
                all_left: true,
                all_right: false,
            }],
            ..Query::default()
        };
        let sql = query
            .sql(
                Dialect::SqlServer,
                Style {
                    quote: Quote::Always,
                    qualify: true,
                },
            )
            .unwrap();
        assert!(sql.contains("RIGHT OUTER JOIN [hydro].[stations]"), "{sql}");
    }

    #[test]
    fn conditions_take_their_logic_and_values() {
        let condition = |column_name: &str, op, value: &str, quote| Condition {
            expr: Expr::Column(column("stations", column_name)),
            func: None,
            op,
            value: value.into(),
            quote,
        };
        let mut query = Query {
            tables: vec![source("stations", &["river_id", "status", "code"])],
            filters: vec![
                condition("river_id", CondOp::Between, "1 and 5", false),
                condition("status", CondOp::In, "active, it's off", true),
                condition("code", CondOp::IsNull, "", false),
            ],
            filter_logic: "1 and (2 or 3)".into(),
            ..Query::default()
        };
        let style = Style {
            quote: Quote::Needed,
            qualify: false,
        };
        let sql = query.sql(Dialect::Postgres, style).unwrap();
        assert!(
            sql.ends_with(
                "WHERE\n    (stations.river_id BETWEEN 1 AND 5) AND ((stations.status IN ('active', 'it''s off')) OR (stations.code IS NULL))"
            ),
            "{sql}"
        );
        query.filter_logic = "1 OR 2".into();
        assert_eq!(
            query.sql(Dialect::Postgres, style).unwrap_err(),
            "Filter logic: condition 3 is not in it"
        );
        query.filter_logic = "1 AND 2 AND 3 XOR".into();
        assert!(query.sql(Dialect::Postgres, style).is_err());
    }

    #[test]
    fn a_table_goes_with_all_that_stands_on_it() {
        let mut query = Query {
            tables: vec![
                source("stations", &["river_id"]),
                source("rivers", &["river_id"]),
            ],
            joins: vec![Join {
                left: column("stations", "river_id"),
                right: column("rivers", "river_id"),
                op: JoinOp::Eq,
                all_left: false,
                all_right: false,
            }],
            columns: vec![Output {
                expr: Expr::All("rivers".into()),
                func: None,
                alias: String::new(),
            }],
            ..Query::default()
        };
        assert_eq!(query.alias_for("rivers"), "rivers_2");
        query.remove_table("rivers");
        assert!(query.joins.is_empty() && query.columns.is_empty());
        assert_eq!(query.tables.len(), 1);
    }
}
