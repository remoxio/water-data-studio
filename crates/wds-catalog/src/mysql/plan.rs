//! MySQL's and MariaDB's estimated plans: EXPLAIN FORMAT=JSON tells each
//! query block's tables in the order they are joined, inside their sorting,
//! grouping and the like. Neither server suggests indexes; WDS suggests one
//! for each table read whole to keep only the rows its condition picks.

use serde_json::{Map, Value};

use crate::completion::{TableRef, table_refs};
use crate::plan::{self, Explain, MissingIndex, Operator, OperatorKind, Statement};
use crate::sql_edit::{self, Syntax};
use crate::{Dialect, Row};

pub const EXPLAIN: Explain = Explain {
    before: &[],
    after: &[],
    statements: true,
    wrap: |sql| vec![format!("EXPLAIN FORMAT=JSON {sql}")],
    parse,
};

fn parse(sql: &str, rows: &[Row]) -> Result<Vec<Statement>, String> {
    let json = plan::first_text(rows)?;
    let value: Value =
        serde_json::from_str(json).map_err(|err| format!("The plan is not readable: {err}"))?;
    let block = value
        .get("query_block")
        .and_then(Value::as_object)
        .ok_or("The server returned no plan.")?;
    let mut reader = Reader {
        refs: table_refs(sql, 0),
        missing: Vec::new(),
    };
    let mut inputs = reader.inputs(block);
    let syntax = Syntax::of(Some(Dialect::MySql));
    let verb = sql_edit::words(sql, syntax)
        .first()
        .map_or("STATEMENT".to_owned(), |word| {
            sql[word.clone()].to_uppercase()
        });
    let cost = block_cost(block).unwrap_or_else(|| inputs.iter().map(|i| i.total_cost).sum());
    // What the server tells of no operator (MariaDB's sorting, its testing of
    // rows) is the top one's.
    if let [top] = inputs.as_mut_slice() {
        top.total_cost = top.total_cost.max(cost);
    }
    let root = Operator {
        name: verb,
        kind: OperatorKind::Result,
        total_cost: cost,
        rows: inputs.first().map_or(0., |i| i.rows),
        children: inputs,
        ..Operator::default()
    };
    Ok(vec![Statement {
        text: sql.trim().to_owned(),
        cost,
        root: Some(root),
        missing: reader.missing,
    }])
}

/// MySQL's `query_cost`, a text, or MariaDB's `cost`.
fn block_cost(block: &Map<String, Value>) -> Option<f64> {
    block
        .get("cost_info")
        .and_then(|c| c.get("query_cost"))
        .and_then(number)
        .or_else(|| block.get("cost").and_then(number))
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

struct Reader {
    /// The tables the statement names, to tell an alias's table.
    refs: Vec<TableRef>,
    missing: Vec<MissingIndex>,
}

impl Reader {
    /// The operators an object of the plan holds, in its order.
    fn inputs(&mut self, object: &Map<String, Value>) -> Vec<Operator> {
        let mut out = Vec::new();
        for (key, value) in object {
            let inner = value.as_object();
            match (key.as_str(), value) {
                ("table", Value::Object(table)) => out.push(self.table(table)),
                ("nested_loop", Value::Array(items)) => out.extend(self.join(items)),
                ("ordering_operation", Value::Object(o)) => {
                    let inputs = self.inputs(o);
                    match o.get("using_filesort") == Some(&Value::Bool(true)) {
                        true => out.push(wrap("Sort", "", OperatorKind::Sort, o, inputs)),
                        false => out.extend(inputs),
                    }
                }
                ("filesort", Value::Object(o)) => {
                    let key = o
                        .get("sort_key")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let inputs = self.inputs(o);
                    out.push(wrap("Sort", key, OperatorKind::Sort, o, inputs));
                }
                ("grouping_operation", Value::Object(o)) => {
                    let inputs = self.inputs(o);
                    out.push(wrap("Group", "", OperatorKind::Aggregate, o, inputs));
                }
                ("duplicates_removal", Value::Object(o)) => {
                    let inputs = self.inputs(o);
                    out.push(wrap("Distinct", "", OperatorKind::Aggregate, o, inputs));
                }
                ("windowing", Value::Object(o)) => {
                    let inputs = self.inputs(o);
                    out.push(wrap("Window", "", OperatorKind::Aggregate, o, inputs));
                }
                ("temporary_table", Value::Object(o)) => {
                    let inputs = self.inputs(o);
                    out.push(wrap("Temporary Table", "", OperatorKind::Other, o, inputs));
                }
                ("union_result", Value::Object(o)) => {
                    let inputs = self.inputs(o);
                    out.push(wrap("Union", "", OperatorKind::Other, o, inputs));
                }
                ("query_block", Value::Object(o)) => {
                    let inputs = self.inputs(o);
                    let mut block = wrap("Subquery", "", OperatorKind::Other, o, inputs);
                    if let Some(cost) = block_cost(o) {
                        block.total_cost = cost;
                    }
                    out.push(block);
                }
                ("read_sorted_file" | "block-nl-join" | "materialized_from_subquery", _)
                    if inner.is_some() =>
                {
                    out.extend(self.inputs(inner.expect("checked")));
                }
                (
                    "query_specifications"
                    | "subqueries"
                    | "attached_subqueries"
                    | "optimized_away_subqueries"
                    | "select_list_subqueries"
                    | "having_subqueries"
                    | "order_by_subqueries"
                    | "group_by_subqueries",
                    Value::Array(items),
                ) => {
                    for item in items.iter().filter_map(Value::as_object) {
                        out.extend(self.inputs(item));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The tables in their join order, joined two by two: each join takes
    /// the rows so far and the next table.
    fn join(&mut self, items: &[Value]) -> Vec<Operator> {
        let mut inputs: Vec<Operator> = Vec::new();
        for item in items.iter().filter_map(Value::as_object) {
            inputs.extend(self.inputs(item));
        }
        let mut inputs = inputs.into_iter();
        let Some(mut joined) = inputs.next() else {
            return Vec::new();
        };
        for next in inputs {
            let property = |name: &str| {
                next.properties
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.to_lowercase())
                    .unwrap_or_default()
            };
            let hash = property("Using join buffer").contains("hash")
                || property("Join type").contains("bnlh")
                || property("Access type").starts_with("hash");
            let name = match hash {
                true => "Hash Join",
                false => "Nested Loop",
            };
            let cost = next
                .properties
                .iter()
                .find(|(key, _)| key == "Prefix cost")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap_or(joined.total_cost + next.total_cost);
            joined = Operator {
                name: name.into(),
                kind: OperatorKind::Join,
                total_cost: cost,
                rows: next.rows,
                children: vec![joined, next],
                ..Operator::default()
            };
        }
        vec![joined]
    }

    fn table(&mut self, table: &Map<String, Value>) -> Operator {
        let text = |key: &str| table.get(key).and_then(Value::as_str).unwrap_or_default();
        let get = |key: &str| table.get(key).and_then(number);
        let alias = text("table_name");
        let access = text("access_type");
        let (name, kind) = match access {
            "ALL" | "hash_ALL" => ("Table Scan", OperatorKind::Scan),
            "index" | "hash_index" => ("Full Index Scan", OperatorKind::IndexScan),
            "range" | "hash_range" => ("Index Range Scan", OperatorKind::Seek),
            "eq_ref" => ("Unique Index Lookup", OperatorKind::Seek),
            "ref" | "ref_or_null" | "unique_subquery" | "index_subquery" => {
                ("Index Lookup", OperatorKind::Seek)
            }
            "const" | "system" => ("Constant Row", OperatorKind::Seek),
            "index_merge" => ("Index Merge", OperatorKind::IndexScan),
            "fulltext" => ("Fulltext Index", OperatorKind::Seek),
            "" => ("Table", OperatorKind::Other),
            other => (other, OperatorKind::Other),
        };
        let named = self.named(alias);
        let object = match &named {
            Some(r) if r.name.last().is_some_and(|n| n != alias) => {
                format!("{} {alias}", r.name.join("."))
            }
            Some(r) => r.name.join("."),
            None => alias.to_owned(),
        };
        let mut properties = Vec::new();
        flatten(table, &mut properties);
        // MySQL's cost to read it and to test its rows; MariaDB's cost.
        let own = match (
            table
                .get("cost_info")
                .and_then(|c| c.get("read_cost"))
                .and_then(number),
            table
                .get("cost_info")
                .and_then(|c| c.get("eval_cost"))
                .and_then(number),
        ) {
            (Some(read), Some(eval)) => read + eval,
            _ => get("cost").unwrap_or(0.),
        };
        let rows = get("rows_produced_per_join")
            .or_else(|| Some(get("rows")? * get("filtered").unwrap_or(100.) / 100.))
            .unwrap_or(0.);
        let condition = text("attached_condition");
        if matches!(access, "ALL" | "hash_ALL") && !condition.is_empty() && !alias.starts_with('<')
        {
            let owned = |q: &[String]| q.is_empty() || q.last().is_some_and(|l| l == alias);
            let (equality, inequality) = plan::compared(condition, owned);
            let (schema, table) = match named.as_ref().map(|r| r.name.as_slice()) {
                Some([schema, table]) => (schema.clone(), table.clone()),
                Some([.., table]) => (String::new(), table.clone()),
                _ => (String::new(), alias.to_owned()),
            };
            let index = MissingIndex {
                impact: None,
                schema,
                table,
                equality,
                inequality,
                include: Vec::new(),
            };
            let columns = index.equality.len() + index.inequality.len();
            if columns > 0 && !self.missing.contains(&index) {
                self.missing.push(index);
            }
        }
        let mut children = Vec::new();
        for key in ["materialized_from_subquery", "attached_subqueries"] {
            match table.get(key) {
                Some(Value::Object(o)) => children.extend(self.inputs(o)),
                Some(Value::Array(items)) => {
                    for item in items.iter().filter_map(Value::as_object) {
                        children.extend(self.inputs(item));
                    }
                }
                _ => {}
            }
        }
        let inputs: f64 = children.iter().map(|c| c.total_cost).sum();
        Operator {
            name: name.to_owned(),
            detail: match text("key") {
                "" => String::new(),
                key => format!("using {key}"),
            },
            object,
            kind,
            total_cost: own + inputs,
            rows,
            properties,
            children,
        }
    }

    /// The table the statement names as `alias`, or by that name.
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
}

/// A sort, grouping and the like over its inputs, with its own cost where
/// the server tells it.
fn wrap(
    name: &str,
    detail: &str,
    kind: OperatorKind,
    object: &Map<String, Value>,
    children: Vec<Operator>,
) -> Operator {
    let own = object
        .get("cost_info")
        .and_then(Value::as_object)
        .and_then(|c| c.get("sort_cost").or(c.get("query_cost")))
        .and_then(number)
        .unwrap_or(0.);
    let mut properties = Vec::new();
    flatten(object, &mut properties);
    Operator {
        name: name.to_owned(),
        detail: detail.to_owned(),
        kind,
        total_cost: own + children.iter().map(|c| c.total_cost).sum::<f64>(),
        rows: children.first().map_or(0., |c| c.rows),
        properties,
        children,
        ..Operator::default()
    }
}

/// The object's own values, those of objects in it too, as properties:
/// `rows_examined_per_scan` as "Rows examined per scan".
fn flatten(object: &Map<String, Value>, out: &mut Vec<(String, String)>) {
    for (key, value) in object {
        let shown = match value {
            Value::String(text) => text.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(on) => on.to_string(),
            Value::Array(items) if items.iter().all(|i| !i.is_object()) => items
                .iter()
                .map(|i| i.as_str().map_or(i.to_string(), str::to_owned))
                .collect::<Vec<_>>()
                .join(", "),
            Value::Object(inner) if key == "cost_info" => {
                flatten(inner, out);
                continue;
            }
            _ => continue,
        };
        let mut label = key.replace(['_', '-'], " ");
        if let Some(first) = label.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        out.push((label, shown));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MYSQL: &str = r#"{"query_block": {"select_id": 1, "cost_info": {"query_cost": "150.11"},
      "ordering_operation": {"using_filesort": true, "nested_loop": [
        {"table": {"table_name": "a", "access_type": "ALL", "rows_examined_per_scan": 679,
          "rows_produced_per_join": 226, "filtered": "33.33",
          "cost_info": {"read_cost": "3.00", "eval_cost": "22.63", "prefix_cost": "70.90"},
          "attached_condition": "((`waterdata`.`a`.`acknowledged` = 0) and (`waterdata`.`a`.`water_level` > 100.0))"}},
        {"table": {"table_name": "s", "access_type": "eq_ref", "key": "PRIMARY",
          "rows_produced_per_join": 226, "using_join_buffer": "hash join",
          "cost_info": {"read_cost": "56.58", "eval_cost": "22.63", "prefix_cost": "150.11"}}}]}}}"#;

    const MARIADB: &str = r#"{"query_block": {"select_id": 1, "cost": 1.186,
      "nested_loop": [
        {"read_sorted_file": {"filesort": {"sort_key": "a.raised_at",
          "table": {"table_name": "a", "access_type": "ALL", "loops": 1, "rows": 743, "cost": 0.13,
            "filtered": 50, "attached_condition": "a.acknowledged = 0 and a.water_level > 100"}}}},
        {"table": {"table_name": "s", "access_type": "eq_ref", "key": "PRIMARY", "loops": 679,
          "rows": 1, "cost": 0.6, "filtered": 100}}]}}"#;

    const SQL: &str = "select a.level, s.name from waterdata.alerts a join stations s \
        on s.station_id = a.station_id where a.water_level > 100 and a.acknowledged = 0";

    #[test]
    fn mysql_read() {
        let statements = parse(SQL, &[vec![Some(MYSQL.to_owned())]]).unwrap();
        let root = statements[0].root.as_ref().unwrap();
        assert_eq!((root.name.as_str(), root.total_cost), ("SELECT", 150.11));
        let sort = &root.children[0];
        assert_eq!(sort.kind, OperatorKind::Sort);
        let join = &sort.children[0];
        assert_eq!((join.name.as_str(), join.total_cost), ("Hash Join", 150.11));
        let scan = &join.children[0];
        assert_eq!(
            (scan.name.as_str(), scan.object.as_str()),
            ("Table Scan", "waterdata.alerts a")
        );
        assert!((scan.total_cost - 25.63).abs() < 1e-9);
        let lookup = &join.children[1];
        assert_eq!(
            (lookup.kind, lookup.detail.as_str()),
            (OperatorKind::Seek, "using PRIMARY")
        );
        assert_eq!(
            statements[0].missing,
            [MissingIndex {
                impact: None,
                schema: "waterdata".into(),
                table: "alerts".into(),
                equality: vec!["acknowledged".into()],
                inequality: vec!["water_level".into()],
                include: vec![],
            }]
        );
    }

    #[test]
    fn mariadb_read() {
        let statements = parse(SQL, &[vec![Some(MARIADB.to_owned())]]).unwrap();
        let root = statements[0].root.as_ref().unwrap();
        assert_eq!(root.total_cost, 1.186);
        let join = &root.children[0];
        assert_eq!(
            (join.name.as_str(), join.kind),
            ("Nested Loop", OperatorKind::Join)
        );
        let sort = &join.children[0];
        assert_eq!(
            (sort.name.as_str(), sort.detail.as_str()),
            ("Sort", "a.raised_at")
        );
        let scan = &sort.children[0];
        assert_eq!((scan.rows, scan.total_cost), (371.5, 0.13));
        assert_eq!(statements[0].missing[0].equality, ["acknowledged"]);
    }
}
