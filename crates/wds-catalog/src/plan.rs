//! Execution plans: what the server would do to run a statement, as a tree
//! of operators with their estimated costs, and the indexes it misses. Each
//! dialect says how its server tells the plan and reads it.

use crate::index::{IndexColumn, IndexDef};
use crate::{Dialect, Quote};

/// How a dialect's server is asked for plans.
pub struct Explain {
    /// Run alone on the window's session first; [`Self::after`] runs after
    /// the script even when it fails.
    pub before: &'static [&'static str],
    pub after: &'static [&'static str],
    /// The script's statements one by one, else its batches.
    pub statements: bool,
    /// What runs for a statement or batch; the first column of its rows
    /// holds the plan.
    pub wrap: fn(&str) -> String,
    /// The plans of a statement or batch (`sql`) from that text.
    pub parse: fn(sql: &str, plan: &str) -> Result<Vec<Statement>, String>,
}

/// One statement's plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub text: String,
    /// The estimated cost of all of it, in the server's units.
    pub cost: f64,
    /// `None` for a statement without a plan, such as SET.
    pub root: Option<Operator>,
    pub missing: Vec<MissingIndex>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Operator {
    /// "Clustered Index Scan", "Hash Join".
    pub name: String,
    /// What else says what it does: "Left Outer Join", "Hashed".
    pub detail: String,
    /// The table, index or function it reads.
    pub object: String,
    pub kind: OperatorKind,
    /// Its own cost and its inputs'.
    pub total_cost: f64,
    pub rows: f64,
    /// Everything the server tells of it, in its order.
    pub properties: Vec<(String, String)>,
    /// Its inputs.
    pub children: Vec<Operator>,
}

impl Operator {
    /// Its cost without its inputs'.
    pub fn own_cost(&self) -> f64 {
        let inputs: f64 = self.children.iter().map(|c| c.total_cost).sum();
        (self.total_cost - inputs).max(0.)
    }
}

/// What an operator's icon shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OperatorKind {
    /// The statement itself: SELECT, INSERT, …
    Result,
    /// Reads all of a table.
    Scan,
    /// Reads all or a range of an index.
    IndexScan,
    /// Finds rows by an index.
    Seek,
    Join,
    Sort,
    Aggregate,
    Filter,
    Compute,
    Hash,
    /// Writes rows.
    Modify,
    #[default]
    Other,
}

/// An index the server, or WDS, finds the statement would be cheaper with.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MissingIndex {
    /// How much cheaper, in percent; `None` where WDS only guesses.
    pub impact: Option<f64>,
    pub schema: String,
    pub table: String,
    /// Compared with `=`, then otherwise, then only read.
    pub equality: Vec<String>,
    pub inequality: Vec<String>,
    pub include: Vec<String>,
}

impl MissingIndex {
    /// The CREATE INDEX that makes it.
    pub fn script(&self, dialect: Dialect) -> String {
        let columns: Vec<String> = self
            .equality
            .iter()
            .chain(&self.inequality)
            .cloned()
            .collect();
        let mut name = format!("ix_{}_{}", self.table, columns.join("_"));
        name.retain(|c| c.is_alphanumeric() || c == '_');
        name.truncate(60);
        let def = IndexDef {
            schema: self.schema.clone(),
            name,
            table: self.table.clone(),
            columns: columns
                .into_iter()
                .map(|name| IndexColumn {
                    name,
                    expression: false,
                    descending: false,
                })
                .collect(),
            include: self.include.clone(),
            ..IndexDef::default()
        };
        dialect
            .forms()
            .create_index(&def, Quote::Needed)
            .iter()
            .map(|statement| format!("{statement};"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Each statement's share of the cost of them all, in percent.
pub fn shares(statements: &[Statement]) -> Vec<f64> {
    let total: f64 = statements.iter().map(|s| s.cost).sum();
    statements
        .iter()
        .map(|s| match total > 0. {
            true => s.cost / total * 100.,
            false => 0.,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_costs_leave_out_the_inputs() {
        let scan = Operator {
            total_cost: 3.,
            ..Operator::default()
        };
        let sort = Operator {
            total_cost: 5.,
            children: vec![scan],
            ..Operator::default()
        };
        assert_eq!(sort.own_cost(), 2.);
    }

    #[test]
    fn a_missing_index_scripted() {
        let missing = MissingIndex {
            impact: Some(80.),
            schema: "hydro".into(),
            table: "alerts".into(),
            equality: vec!["acknowledged".into()],
            inequality: vec!["raised_at".into()],
            include: vec!["level".into()],
        };
        assert_eq!(
            missing.script(Dialect::Postgres),
            "CREATE INDEX ix_alerts_acknowledged_raised_at\n    ON hydro.alerts USING btree (acknowledged, raised_at)\n    INCLUDE (level);"
        );
    }
}
