//! SQLite's plans: EXPLAIN QUERY PLAN tells one line per step, with its
//! parent's id. The steps of one level are loops, each inside the one
//! before; temporary B-trees sort and group what they make. SQLite tells no
//! costs and no conditions, so WDS reads the statement's WHERE to suggest an
//! index for a table it scans whole.

use crate::completion::{TableRef, table_refs};
use crate::plan::{self, Explain, MissingIndex, Operator, OperatorKind, Statement};
use crate::sql_edit::{self, Syntax};
use crate::{Dialect, Row};

pub const EXPLAIN: Explain = Explain {
    wrap: |sql| vec![format!("EXPLAIN QUERY PLAN {sql}")],
    parse: |sql, rows| parse(sql, &rows.concat()),
    ..Explain::ESTIMATED
};

struct Step {
    id: String,
    parent: String,
    detail: String,
}

fn parse(sql: &str, rows: &[Row]) -> Result<Vec<Statement>, String> {
    let text = |row: &Row, ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
    let steps: Vec<Step> = rows
        .iter()
        .map(|row| Step {
            id: text(row, 0),
            parent: text(row, 1),
            detail: text(row, 3),
        })
        .collect();
    let syntax = Syntax::of(Some(Dialect::Sqlite));
    let words = sql_edit::words(sql, syntax);
    let verb = words.first().map_or("STATEMENT".to_owned(), |word| {
        sql[word.clone()].to_uppercase()
    });
    let reader = Reader {
        refs: table_refs(sql, 0),
        steps: &steps,
    };
    let root = Operator {
        name: verb,
        kind: OperatorKind::Result,
        children: reader.level("0"),
        ..Operator::default()
    };
    let missing = reader.suggest(sql, &root);
    Ok(vec![Statement {
        text: sql.trim().to_owned(),
        cost: 0.,
        root: Some(root),
        missing,
        time_ms: None,
    }])
}

struct Reader<'a> {
    refs: Vec<TableRef>,
    steps: &'a [Step],
}

impl Reader<'_> {
    /// The steps under `parent`: its loops joined two by two, inside the
    /// sorting and grouping that follow them; others beside.
    fn level(&self, parent: &str) -> Vec<Operator> {
        let mut loops: Option<Operator> = None;
        let mut after = Vec::new();
        let mut others = Vec::new();
        for step in self.steps.iter().filter(|s| s.parent == parent) {
            let detail = step.detail.as_str();
            if detail.starts_with("SCAN ") || detail.starts_with("SEARCH ") {
                let mut op = self.table(detail);
                op.children = self.level(&step.id);
                loops = Some(match loops {
                    None => op,
                    Some(outer) => Operator {
                        name: "Nested Loop".into(),
                        kind: OperatorKind::Join,
                        children: vec![outer, op],
                        ..Operator::default()
                    },
                });
            } else if let Some(purpose) = detail.strip_prefix("USE TEMP B-TREE FOR ") {
                after.push(purpose.to_owned());
            } else {
                others.push(Operator {
                    name: detail.to_owned(),
                    kind: OperatorKind::Other,
                    properties: vec![("Detail".into(), detail.to_owned())],
                    children: self.level(&step.id),
                    ..Operator::default()
                });
            }
        }
        for purpose in after {
            let (name, kind) = match purpose.as_str() {
                "ORDER BY" | "RIGHT PART OF ORDER BY" | "LAST TERM OF ORDER BY" => {
                    ("Sort", OperatorKind::Sort)
                }
                "GROUP BY" => ("Group", OperatorKind::Aggregate),
                "DISTINCT" | "UNION" => ("Distinct", OperatorKind::Aggregate),
                _ => ("Temporary B-Tree", OperatorKind::Other),
            };
            loops = Some(Operator {
                name: name.into(),
                detail: format!("temporary B-tree for {}", purpose.to_lowercase()),
                kind,
                properties: vec![("Detail".into(), format!("USE TEMP B-TREE FOR {purpose}"))],
                children: loops.into_iter().collect(),
                ..Operator::default()
            });
        }
        loops.into_iter().chain(others).collect()
    }

    /// `SCAN a USING INDEX i`, `SEARCH r USING INTEGER PRIMARY KEY (rowid=?)`.
    fn table(&self, detail: &str) -> Operator {
        let (verb, rest) = detail.split_once(' ').unwrap_or((detail, ""));
        let (alias, using) = match rest.split_once(" USING ") {
            Some((alias, using)) => (alias, using),
            None => (rest, ""),
        };
        let alias = alias.trim_end_matches(" VIRTUAL TABLE INDEX").trim();
        let (name, kind) = match (verb, using.is_empty()) {
            ("SCAN", true) if alias == "CONSTANT ROW" => ("Constant Row", OperatorKind::Compute),
            ("SCAN", true) => ("Table Scan", OperatorKind::Scan),
            ("SCAN", false) => ("Full Index Scan", OperatorKind::IndexScan),
            _ => ("Index Lookup", OperatorKind::Seek),
        };
        let object = match self.named(alias) {
            Some(r) if r.name.last().is_some_and(|n| n != alias) => {
                format!("{} {alias}", r.name.join("."))
            }
            Some(r) => r.name.join("."),
            None => alias.to_owned(),
        };
        Operator {
            name: name.into(),
            detail: match using {
                "" => String::new(),
                using => format!("using {}", using.to_lowercase()),
            },
            object,
            kind,
            properties: vec![("Detail".into(), detail.to_owned())],
            ..Operator::default()
        }
    }

    fn named(&self, alias: &str) -> Option<&TableRef> {
        let same = |a: &str| a.eq_ignore_ascii_case(alias);
        self.refs
            .iter()
            .find(|r| r.alias.as_deref().is_some_and(same))
            .or_else(|| {
                self.refs
                    .iter()
                    .find(|r| r.alias.is_none() && r.name.last().is_some_and(|n| same(n)))
            })
    }

    /// An index for each table scanned whole that the statement's WHERE
    /// compares columns of.
    fn suggest(&self, sql: &str, root: &Operator) -> Vec<MissingIndex> {
        let condition = where_clause(sql);
        if condition.is_empty() {
            return Vec::new();
        }
        let mut scans = Vec::new();
        scanned(root, &mut scans);
        let one_table = self.refs.len() == 1;
        let mut out = Vec::new();
        for object in scans {
            let alias = object.rsplit(' ').next().unwrap_or(object);
            let Some(table) = self.named(alias) else {
                continue;
            };
            let owned = |q: &[String]| match q.last() {
                Some(last) => last.eq_ignore_ascii_case(alias),
                None => one_table,
            };
            let (equality, inequality) = plan::compared(condition, owned);
            let index = MissingIndex {
                impact: None,
                schema: String::new(),
                table: table.name.last().cloned().unwrap_or_default(),
                equality,
                inequality,
                include: Vec::new(),
            };
            if index.equality.len() + index.inequality.len() > 0 && !out.contains(&index) {
                out.push(index);
            }
        }
        out
    }
}

/// The objects of the tables `op` and its inputs scan whole.
fn scanned<'a>(op: &'a Operator, out: &mut Vec<&'a str>) {
    if op.kind == OperatorKind::Scan {
        out.push(&op.object);
    }
    for child in &op.children {
        scanned(child, out);
    }
}

/// What follows the statement's first WHERE, up to the clause after it.
fn where_clause(sql: &str) -> &str {
    let words = sql_edit::words(sql, Syntax::of(Some(Dialect::Sqlite)));
    let is = |ix: usize, word: &str| sql[words[ix].clone()].eq_ignore_ascii_case(word);
    let Some(at) = (0..words.len()).find(|&ix| is(ix, "where")) else {
        return "";
    };
    let end = (at + 1..words.len())
        .find(|&ix| {
            [
                "group",
                "order",
                "limit",
                "having",
                "window",
                "union",
                "except",
                "intersect",
            ]
            .iter()
            .any(|w| is(ix, w))
        })
        .map_or(sql.len(), |ix| words[ix].start);
    &sql[words[at].end..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(lines: &[(&str, &str, &str)]) -> Vec<Row> {
        lines
            .iter()
            .map(|(id, parent, detail)| {
                vec![
                    Some(id.to_string()),
                    Some(parent.to_string()),
                    Some("0".into()),
                    Some(detail.to_string()),
                ]
            })
            .collect()
    }

    #[test]
    fn loops_join_inside_their_sorting() {
        let sql = "select a.level, r.name from alerts a join rivers r on r.river_id = a.station_id \
            where a.water_level > 100 and a.acknowledged = 0 order by a.raised_at";
        let plan = rows(&[
            ("5", "0", "SCAN a"),
            ("13", "0", "SEARCH r USING INTEGER PRIMARY KEY (rowid=?)"),
            ("20", "0", "USE TEMP B-TREE FOR ORDER BY"),
        ]);
        let statements = parse(sql, &plan).unwrap();
        let root = statements[0].root.as_ref().unwrap();
        let sort = &root.children[0];
        assert_eq!(sort.kind, OperatorKind::Sort);
        let join = &sort.children[0];
        assert_eq!(join.kind, OperatorKind::Join);
        assert_eq!(join.children[0].object, "alerts a");
        assert_eq!(
            join.children[1].detail,
            "using integer primary key (rowid=?)"
        );
        assert_eq!(
            statements[0].missing,
            [MissingIndex {
                impact: None,
                schema: String::new(),
                table: "alerts".into(),
                equality: vec!["acknowledged".into()],
                inequality: vec!["water_level".into()],
                include: vec![],
            }]
        );
    }

    #[test]
    fn subqueries_beside() {
        let plan = rows(&[
            ("1", "0", "COMPOUND QUERY"),
            ("2", "1", "LEFT-MOST SUBQUERY"),
            ("4", "2", "SCAN rivers"),
            ("33", "1", "UNION ALL"),
            (
                "35",
                "33",
                "SEARCH rivers USING INTEGER PRIMARY KEY (rowid=?)",
            ),
        ]);
        let statements =
            parse("select * from rivers union all select * from rivers", &plan).unwrap();
        let compound = &statements[0].root.as_ref().unwrap().children[0];
        assert_eq!(compound.name, "COMPOUND QUERY");
        assert_eq!(compound.children.len(), 2);
        assert_eq!(compound.children[0].children[0].kind, OperatorKind::Scan);
        assert!(where_clause("select 1 from t where a = 1 group by b").trim() == "a = 1");
    }
}
