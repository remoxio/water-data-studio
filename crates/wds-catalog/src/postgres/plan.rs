//! PostgreSQL's plans: EXPLAIN (VERBOSE, FORMAT JSON), which does not run
//! the statement; with ANALYZE it runs it, in a transaction rolled back,
//! and tells what each step did. PostgreSQL suggests no indexes; WDS
//! suggests one for each table read whole to keep only the rows a
//! condition picks.

use serde_json::{Map, Value};

use crate::plan::{self, Actual, Explain, MissingIndex, Operator, OperatorKind, Statement};
use crate::sql_edit::{self, Syntax};
use crate::{Dialect, Row};

pub const EXPLAIN: Explain = Explain {
    wrap: |sql| vec![format!("EXPLAIN (VERBOSE, FORMAT JSON) {sql}")],
    parse,
    ..Explain::ESTIMATED
};

pub const ANALYZE: Explain = Explain {
    wrap: |sql| {
        vec![format!(
            "EXPLAIN (ANALYZE, BUFFERS, VERBOSE, FORMAT JSON) {sql}"
        )]
    },
    transaction: true,
    parse,
    ..Explain::ESTIMATED
};

fn parse(sql: &str, rows: &[Vec<Row>]) -> Result<Vec<Statement>, String> {
    let json = plan::plan_text(rows)?;
    let value: Value =
        serde_json::from_str(json).map_err(|err| format!("The plan is not readable: {err}"))?;
    let time_ms = value
        .get(0)
        .and_then(|v| v.get("Execution Time"))
        .and_then(Value::as_f64);
    let plan = value
        .get(0)
        .and_then(|v| v.get("Plan"))
        .and_then(Value::as_object)
        .ok_or("The server returned no plan.")?;
    let top = operator(plan);
    // Its first word, past any comments.
    let syntax = Syntax::of(Some(Dialect::Postgres));
    let verb = sql_edit::words(sql, syntax)
        .first()
        .map_or("STATEMENT".to_owned(), |word| {
            sql[word.clone()].to_uppercase()
        });
    let root = Operator {
        name: verb,
        kind: OperatorKind::Result,
        total_cost: top.total_cost,
        rows: top.rows,
        actual: top.actual,
        children: vec![top],
        ..Operator::default()
    };
    let mut missing = Vec::new();
    suggest(plan, &mut missing);
    Ok(vec![Statement {
        text: sql.trim().to_owned(),
        cost: root.total_cost,
        root: Some(root),
        missing,
        time_ms,
    }])
}

fn operator(node: &Map<String, Value>) -> Operator {
    let text = |key: &str| node.get(key).and_then(Value::as_str).unwrap_or_default();
    let number = |key: &str| node.get(key).and_then(Value::as_f64).unwrap_or(0.);
    let node_type = text("Node Type");
    let detail = match node_type {
        "Nested Loop" | "Hash Join" | "Merge Join" => format!("{} Join", text("Join Type")),
        "Aggregate" => text("Strategy").to_owned(),
        "ModifyTable" => text("Operation").to_owned(),
        "SetOp" => text("Command").to_owned(),
        _ => match text("Index Name") {
            "" => String::new(),
            index => format!("using {index}"),
        },
    };
    let relation = match (text("Schema"), text("Relation Name")) {
        (_, "") => ["Function Name", "CTE Name", "Subplan Name"]
            .iter()
            .map(|key| text(key))
            .find(|name| !name.is_empty())
            .unwrap_or_default()
            .to_owned(),
        ("", relation) => relation.to_owned(),
        (schema, relation) => format!("{schema}.{relation}"),
    };
    let object = match text("Alias") {
        alias if alias.is_empty() || alias == text("Relation Name") => relation,
        alias => format!("{relation} {alias}"),
    };
    let kind = match node_type {
        "Seq Scan" => OperatorKind::Scan,
        "Index Scan" | "Index Only Scan" if node.contains_key("Index Cond") => OperatorKind::Seek,
        "Index Scan" | "Index Only Scan" | "Bitmap Index Scan" | "Bitmap Heap Scan" => {
            OperatorKind::IndexScan
        }
        "Nested Loop" | "Hash Join" | "Merge Join" => OperatorKind::Join,
        "Hash" => OperatorKind::Hash,
        "Sort" | "Incremental Sort" => OperatorKind::Sort,
        "Aggregate" | "WindowAgg" | "Unique" => OperatorKind::Aggregate,
        "ModifyTable" => OperatorKind::Modify,
        "Result" | "ProjectSet" | "Values Scan" => OperatorKind::Compute,
        "Limit" => OperatorKind::Filter,
        _ => OperatorKind::Other,
    };
    let properties = node
        .iter()
        .filter(|(key, _)| *key != "Plans")
        .map(|(key, value)| (key.clone(), shown(value)))
        .collect();
    Operator {
        name: match node_type {
            "ModifyTable" => text("Operation").to_owned(),
            name => name.to_owned(),
        },
        detail: match node_type {
            "ModifyTable" => String::new(),
            _ => detail,
        },
        object,
        kind,
        total_cost: number("Total Cost"),
        rows: number("Plan Rows"),
        // Per loop, as the estimates are.
        actual: node.get("Actual Loops").map(|_| {
            let loops = number("Actual Loops");
            Actual {
                rows: number("Actual Rows") * loops,
                loops,
                time_ms: node
                    .get("Actual Total Time")
                    .and_then(Value::as_f64)
                    .map(|time| time * loops),
            }
        }),
        properties,
        children: node
            .get("Plans")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .map(operator)
            .collect(),
    }
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(shown).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// An index for each table read whole to keep only the rows its filter
/// picks: the columns compared with `=` first, then the others.
fn suggest(node: &Map<String, Value>, out: &mut Vec<MissingIndex>) {
    let text = |key: &str| node.get(key).and_then(Value::as_str).unwrap_or_default();
    if text("Node Type") == "Seq Scan" && !text("Filter").is_empty() {
        let alias = text("Alias");
        let owned = |q: &[String]| q.is_empty() || q.last().is_some_and(|l| l == alias);
        let (equality, inequality) = plan::compared(text("Filter"), owned);
        let index = MissingIndex {
            impact: None,
            schema: text("Schema").to_owned(),
            table: text("Relation Name").to_owned(),
            equality,
            inequality,
            include: Vec::new(),
        };
        let columns = index.equality.len() + index.inequality.len();
        if columns > 0 && !index.table.is_empty() && !out.contains(&index) {
            out.push(index);
        }
    }
    for child in node
        .get("Plans")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        suggest(child, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"[{"Plan": {"Node Type": "Sort", "Startup Cost": 30.1, "Total Cost": 30.2,
      "Plan Rows": 4, "Plan Width": 40, "Sort Key": ["s.code"],
      "Plans": [{"Node Type": "Seq Scan", "Parent Relationship": "Outer", "Relation Name": "stations",
        "Schema": "hydro", "Alias": "s", "Startup Cost": 0.0, "Total Cost": 25.5, "Plan Rows": 4,
        "Plan Width": 40, "Output": ["s.code", "s.name"],
        "Filter": "((s.status = 'active'::hydro.station_status) AND (s.warning_level_cm > 150) AND ((s.code)::text = 'x'::text))"}]}}]"#;

    #[test]
    fn a_run_read() {
        let json = r#"[{"Plan": {"Node Type": "Seq Scan", "Relation Name": "rivers", "Alias": "rivers",
          "Total Cost": 20.0, "Plan Rows": 10, "Actual Total Time": 0.5, "Actual Rows": 4,
          "Actual Loops": 2}, "Execution Time": 1.25}]"#;
        let rows = [vec![], vec![vec![Some(json.to_owned())]]];
        let statements = parse("select * from rivers", &rows).unwrap();
        assert_eq!(statements[0].time_ms, Some(1.25));
        let scan = &statements[0].root.as_ref().unwrap().children[0];
        assert_eq!(
            scan.actual,
            Some(Actual {
                rows: 8.,
                loops: 2.,
                time_ms: Some(1.)
            })
        );
    }

    #[test]
    fn a_plan_read() {
        let rows = [vec![vec![Some(PLAN.to_owned())]]];
        let statements = parse("-- codes\nselect code from hydro.stations s", &rows).unwrap();
        let root = statements[0].root.as_ref().unwrap();
        assert_eq!((root.name.as_str(), root.total_cost), ("SELECT", 30.2));
        let sort = &root.children[0];
        assert_eq!(
            (sort.name.as_str(), sort.kind),
            ("Sort", OperatorKind::Sort)
        );
        assert!(
            sort.properties
                .contains(&("Sort Key".into(), "s.code".into()))
        );
        let scan = &sort.children[0];
        assert_eq!(scan.object, "hydro.stations s");
        assert_eq!(scan.kind, OperatorKind::Scan);
        assert_eq!(
            statements[0].missing,
            [MissingIndex {
                impact: None,
                schema: "hydro".into(),
                table: "stations".into(),
                equality: vec!["status".into(), "code".into()],
                inequality: vec!["warning_level_cm".into()],
                include: vec![],
            }]
        );
    }
}
