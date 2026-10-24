//! MySQL's and MariaDB's plans: EXPLAIN FORMAT=JSON tells each query
//! block's tables in the order they are joined, inside their sorting,
//! grouping and the like. Run, in a transaction rolled back, MariaDB's
//! ANALYZE FORMAT=JSON adds what each did; MySQL's EXPLAIN ANALYZE tells its
//! steps as an indented tree of lines. Neither server suggests indexes; WDS
//! suggests one for each table read whole to keep only the rows its
//! condition picks.

use serde_json::{Map, Value};

use crate::completion::{TableRef, table_refs};
use crate::plan::{self, Actual, Explain, MissingIndex, Operator, OperatorKind, Statement};
use crate::sql_edit::{self, Syntax};
use crate::{Dialect, Row};

pub const EXPLAIN: Explain = Explain {
    wrap: |sql| vec![format!("EXPLAIN FORMAT=JSON {sql}")],
    parse,
    ..Explain::ESTIMATED
};

pub const MARIADB_ANALYZE: Explain = Explain {
    wrap: |sql| vec![format!("ANALYZE FORMAT=JSON {sql}")],
    transaction: true,
    parse,
    ..Explain::ESTIMATED
};

pub const MYSQL_ANALYZE: Explain = Explain {
    wrap: |sql| vec![format!("EXPLAIN ANALYZE {sql}")],
    transaction: true,
    parse: parse_tree,
    ..Explain::ESTIMATED
};

fn verb(sql: &str) -> String {
    let syntax = Syntax::of(Some(Dialect::MySql));
    sql_edit::words(sql, syntax)
        .first()
        .map_or("STATEMENT".to_owned(), |word| {
            sql[word.clone()].to_uppercase()
        })
}

fn parse(sql: &str, rows: &[Vec<Row>]) -> Result<Vec<Statement>, String> {
    let json = plan::plan_text(rows)?;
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
    let cost = block_cost(block).unwrap_or_else(|| inputs.iter().map(|i| i.total_cost).sum());
    // What the server tells of no operator (MariaDB's sorting, its testing of
    // rows) is the top one's.
    if let [top] = inputs.as_mut_slice() {
        top.total_cost = top.total_cost.max(cost);
    }
    let root = Operator {
        name: verb(sql),
        kind: OperatorKind::Result,
        total_cost: cost,
        rows: inputs.first().map_or(0., |i| i.rows),
        actual: inputs.first().and_then(|i| i.actual),
        children: inputs,
        ..Operator::default()
    };
    Ok(vec![Statement {
        text: sql.trim().to_owned(),
        cost,
        root: Some(root),
        missing: reader.missing,
        time_ms: block.get("r_total_time_ms").and_then(number),
    }])
}

/// What MariaDB's ANALYZE tells an object did: a table's rows per run,
/// those its condition kept, and its time; a sort's rows and time.
fn run_of(object: &Map<String, Value>) -> Option<Actual> {
    let get = |key: &str| object.get(key).and_then(number);
    // An UPDATE's or DELETE's table tells no runs: it ran once.
    let ran = get("r_rows").or(get("r_total_time_ms")).is_some();
    let loops = get("r_loops").or(ran.then_some(1.))?;
    let rows = get("r_output_rows")
        .or_else(|| Some(get("r_rows")? * get("r_filtered").unwrap_or(100.) / 100. * loops))
        .unwrap_or(0.);
    let time_ms = get("r_total_time_ms").or_else(|| {
        let table = get("r_table_time_ms")?;
        Some(table + get("r_other_time_ms").unwrap_or(0.))
    });
    Some(Actual {
        rows,
        loops,
        time_ms,
    })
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
            let actual = next.actual.map(|run| Actual {
                rows: run.rows,
                loops: 1.,
                time_ms: match (joined.actual.and_then(|a| a.time_ms), run.time_ms) {
                    (Some(outer), Some(inner)) => Some(outer + inner),
                    _ => None,
                },
            });
            // MySQL tells the rows the join makes; MariaDB the rows of each
            // lookup into the next table.
            let made = next
                .properties
                .iter()
                .any(|(k, _)| k == "Rows produced per join");
            let rows = match made {
                true => next.rows,
                false => joined.rows * next.rows,
            };
            joined = Operator {
                name: name.into(),
                kind: OperatorKind::Join,
                total_cost: cost,
                rows,
                actual,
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
            actual: run_of(table),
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
        actual: run_of(object).or_else(|| children.first().and_then(|c| c.actual)),
        properties,
        children,
        ..Operator::default()
    }
}

/// MySQL's EXPLAIN ANALYZE: a line per step, `-> Filter: (…)  (cost=1
/// rows=2) (actual time=0.1..0.3 rows=2 loops=1)`, its inputs indented
/// below it.
fn parse_tree(sql: &str, rows: &[Vec<Row>]) -> Result<Vec<Statement>, String> {
    let text = plan::plan_text(rows)?;
    if text.contains("not executable by iterator executor") {
        return Err(
            "MySQL tells what it did only for queries, and for UPDATE or DELETE \
            of several tables; Execute Explain shows this statement's plan."
                .into(),
        );
    }
    let refs = table_refs(sql, 0);
    let lines: Vec<(usize, Operator)> = text
        .lines()
        .filter_map(|line| {
            let rest = line.trim_start();
            let depth = line.len() - rest.len();
            Some((depth, step(rest.strip_prefix("-> ")?, &refs)))
        })
        .collect();
    if lines.is_empty() {
        return Err("The server returned no plan.".into());
    }
    let mut at = 0;
    let top = nest(&lines, &mut at);
    let mut missing = Vec::new();
    suggest_from_filters(&top, &refs, &mut missing);
    let root = Operator {
        name: verb(sql),
        kind: OperatorKind::Result,
        total_cost: top.total_cost,
        rows: top.rows,
        actual: top.actual,
        children: vec![top],
        ..Operator::default()
    };
    Ok(vec![Statement {
        text: sql.trim().to_owned(),
        cost: root.total_cost,
        time_ms: root.actual.and_then(|a| a.time_ms),
        root: Some(root),
        missing,
    }])
}

/// The step at `at` with the deeper lines after it as its inputs.
fn nest(lines: &[(usize, Operator)], at: &mut usize) -> Operator {
    let (depth, mut op) = lines[*at].clone();
    *at += 1;
    while *at < lines.len() && lines[*at].0 > depth {
        op.children.push(nest(lines, at));
    }
    op
}

fn step(line: &str, refs: &[TableRef]) -> Operator {
    let (description, figures) = match line.find("  (") {
        Some(at) => (&line[..at], &line[at..]),
        None => (line, ""),
    };
    let figure = |group: &str, name: &str| -> Option<f64> {
        let group = &figures[figures.find(group)?..];
        let group = &group[..group.find(')')?];
        let value = group
            .split_whitespace()
            .find_map(|p| p.trim_start_matches('(').strip_prefix(name))?;
        value.split("..").last()?.parse().ok()
    };
    let actual = match figures.contains("(never executed)") {
        true => Some(Actual::default()),
        false => figure("(actual", "loops=").map(|loops| Actual {
            rows: figure("(actual", "rows=").unwrap_or(0.) * loops,
            loops,
            time_ms: figure("(actual", "time=").map(|time| time * loops),
        }),
    };
    let (name, rest) = match (description.split_once(": "), description.split_once(" on ")) {
        (Some((name, detail)), _) => (name, detail.to_owned()),
        (None, Some((name, rest))) => (name, rest.to_owned()),
        _ => match description.split_once(" (") {
            Some((name, detail)) => (name, format!("({detail}")),
            None => (description, String::new()),
        },
    };
    // `a using alerts_open (acknowledged=0)`: the table, then how.
    let (object, detail) = match description.contains(" on ") && !description.contains(": ") {
        true => {
            let (alias, how) = rest.split_once(' ').unwrap_or((rest.as_str(), ""));
            let table = refs
                .iter()
                .find(|r| r.alias.as_deref() == Some(alias))
                .or_else(|| {
                    refs.iter()
                        .find(|r| r.name.last().is_some_and(|n| n == alias))
                });
            let object = match table {
                Some(r) if r.name.last().is_some_and(|n| n != alias) => {
                    format!("{} {alias}", r.name.join("."))
                }
                Some(r) => r.name.join("."),
                None => alias.to_owned(),
            };
            (object, how.to_owned())
        }
        false => (String::new(), rest),
    };
    let lower = description.to_lowercase();
    let kind = match () {
        _ if lower.starts_with("table scan") => OperatorKind::Scan,
        _ if lower.contains("index scan") => OperatorKind::IndexScan,
        _ if lower.contains("lookup") || lower.contains("range scan") => OperatorKind::Seek,
        _ if lower.contains("join") || lower.contains("nested loop") => OperatorKind::Join,
        _ if lower.starts_with("sort") => OperatorKind::Sort,
        _ if ["aggregate", "group", "window", "deduplicate"]
            .iter()
            .any(|w| lower.contains(w)) =>
        {
            OperatorKind::Aggregate
        }
        _ if lower.starts_with("filter") || lower.starts_with("limit") => OperatorKind::Filter,
        _ if lower.starts_with("hash") => OperatorKind::Hash,
        _ => OperatorKind::Other,
    };
    let mut properties = vec![("Step".to_owned(), description.to_owned())];
    if !figures.trim().is_empty() {
        properties.push(("Figures".to_owned(), figures.trim().to_owned()));
    }
    Operator {
        name: name.to_owned(),
        detail,
        object,
        kind,
        total_cost: figure("(cost", "cost=").unwrap_or(0.),
        rows: figure("(cost", "rows=").unwrap_or(0.),
        actual,
        properties,
        children: Vec::new(),
    }
}

/// An index for each table scanned whole under a filter of its columns.
fn suggest_from_filters(op: &Operator, refs: &[TableRef], out: &mut Vec<MissingIndex>) {
    if op.kind == OperatorKind::Filter && op.name == "Filter" {
        for scan in op.children.iter().filter(|c| c.kind == OperatorKind::Scan) {
            let alias = scan.object.rsplit(' ').next().unwrap_or_default();
            let owned = |q: &[String]| q.is_empty() || q.last().is_some_and(|l| l == alias);
            let (equality, inequality) = plan::compared(&op.detail, owned);
            let named = scan.object.split(' ').next().unwrap_or_default();
            let (schema, table) = match named.split_once('.') {
                Some((schema, table)) => (schema.to_owned(), table.to_owned()),
                None => (String::new(), named.to_owned()),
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
            if columns > 0 && !refs.is_empty() && !out.contains(&index) {
                out.push(index);
            }
        }
    }
    for child in &op.children {
        suggest_from_filters(child, refs, out);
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
        let statements = parse(SQL, &[vec![vec![Some(MYSQL.to_owned())]]]).unwrap();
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
    fn mysql_runs_read() {
        let tree = "-> Nested loop inner join  (cost=150 rows=679) (actual time=0.361..0.651 rows=679 loops=1)
    -> Sort: a.raised_at  (cost=25.6 rows=679) (actual time=0.356..0.376 rows=679 loops=1)
        -> Filter: ((a.water_level > 100.0) and (a.acknowledged = 0))  (cost=25.6 rows=679) (actual time=0.08..0.3 rows=679 loops=1)
            -> Table scan on a  (cost=25.6 rows=743) (actual time=0.08..0.25 rows=743 loops=1)
    -> Single-row index lookup on s using PRIMARY (station_id=a.station_id)  (cost=0.25 rows=1) (actual time=286e-6..305e-6 rows=1 loops=679)
";
        let rows = [vec![], vec![vec![Some(tree.to_owned())]]];
        let statements = parse_tree(SQL, &rows).unwrap();
        let join = &statements[0].root.as_ref().unwrap().children[0];
        assert_eq!((join.kind, join.total_cost), (OperatorKind::Join, 150.));
        assert_eq!(statements[0].time_ms, Some(0.651));
        let sort = &join.children[0];
        assert_eq!(
            (sort.name.as_str(), sort.detail.as_str()),
            ("Sort", "a.raised_at")
        );
        let scan = &sort.children[0].children[0];
        assert_eq!(
            (scan.kind, scan.object.as_str()),
            (OperatorKind::Scan, "waterdata.alerts a")
        );
        let lookup = &join.children[1];
        assert_eq!(lookup.detail, "using PRIMARY (station_id=a.station_id)");
        let run = lookup.actual.unwrap();
        assert_eq!((run.rows, run.loops), (679., 679.));
        assert!((run.time_ms.unwrap() - 0.207095).abs() < 1e-9);
        assert_eq!(statements[0].missing[0].equality, ["acknowledged"]);
        assert_eq!(statements[0].missing[0].table, "alerts");
    }

    #[test]
    fn mariadb_read() {
        let statements = parse(SQL, &[vec![vec![Some(MARIADB.to_owned())]]]).unwrap();
        let root = statements[0].root.as_ref().unwrap();
        assert_eq!(root.total_cost, 1.186);
        let join = &root.children[0];
        assert_eq!(
            (join.name.as_str(), join.kind),
            ("Nested Loop", OperatorKind::Join)
        );
        assert_eq!(join.rows, 371.5);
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
