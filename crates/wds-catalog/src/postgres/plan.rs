//! PostgreSQL's estimated plans: EXPLAIN (VERBOSE, FORMAT JSON), which does
//! not run the statement. PostgreSQL suggests no indexes; WDS suggests one
//! for each table read whole to keep only the rows a condition picks.

use serde_json::{Map, Value};

use crate::Dialect;
use crate::plan::{Explain, MissingIndex, Operator, OperatorKind, Statement};
use crate::sql_edit::{self, Syntax};

pub const EXPLAIN: Explain = Explain {
    before: &[],
    after: &[],
    statements: true,
    wrap: |sql| format!("EXPLAIN (VERBOSE, FORMAT JSON) {sql}"),
    parse,
};

fn parse(sql: &str, json: &str) -> Result<Vec<Statement>, String> {
    let value: Value =
        serde_json::from_str(json).map_err(|err| format!("The plan is not readable: {err}"))?;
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
        let (equality, inequality) = compared(text("Filter"), alias);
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

/// The columns of `alias` a filter compares with `=` (or `= ANY`), and
/// with `<`, `>`, `<=` or `>=`; each once.
fn compared(filter: &str, alias: &str) -> (Vec<String>, Vec<String>) {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '"';
    let (mut equality, mut inequality) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < filter.len() {
        let rest = &filter[at..];
        let Some(start) = rest.find(ident) else {
            break;
        };
        let name_len = rest[start..]
            .find(|c: char| !(ident(c) || c == '.'))
            .unwrap_or(rest.len() - start);
        let name = &rest[start..start + name_len];
        let before = filter[..at + start].trim_end_matches('(').trim_end();
        at += start + name_len;
        // A function's name, a type cast to, or a word of SQL's.
        let keyword = ["ANY", "ALL", "SOME", "ARRAY", "NULL", "TRUE", "FALSE"].contains(&name);
        let cast = filter[..at - name_len].ends_with("::");
        if keyword || cast || filter[at..].starts_with('(') {
            continue;
        }
        // `(s.code)::text = …` compares the column too.
        let mut after = filter[at..].trim_start_matches(')');
        while let Some(cast) = after.strip_prefix("::") {
            let end = cast
                .find(|c: char| !(ident(c) || c == '.' || c == '[' || c == ']' || c == ' '))
                .unwrap_or(cast.len());
            after = cast[end..].trim_start_matches(')');
        }
        let after = after.trim_start();
        let equal = match (comparison(after, true), comparison(before, false)) {
            (Some(op), _) | (None, Some(op)) => op == "=",
            (None, None) => continue,
        };
        let column = match name.split_once('.') {
            Some((qualifier, column)) if qualifier == alias => column,
            Some(_) => continue,
            None => name,
        };
        if column.starts_with(|c: char| c.is_ascii_digit()) || column.starts_with('\'') {
            continue;
        }
        let column = column.trim_matches('"').to_owned();
        let list = if equal {
            &mut equality
        } else {
            &mut inequality
        };
        if !list.contains(&column) {
            list.push(column);
        }
    }
    inequality.retain(|c| !equality.contains(c));
    (equality, inequality)
}

/// The comparison `text` starts with (`first`) or ends with: `=`, `<`,
/// `>`, `<=` or `>=`.
fn comparison(text: &str, first: bool) -> Option<&'static str> {
    ["<=", ">=", "<>", "!=", "=", "<", ">"]
        .into_iter()
        .find(|op| match first {
            true => text.starts_with(op),
            false => text.ends_with(op),
        })
        .filter(|op| !matches!(*op, "<>" | "!="))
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
    fn a_plan_read() {
        let statements = parse("-- codes\nselect code from hydro.stations s", PLAN).unwrap();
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

    #[test]
    fn only_the_tables_own_columns() {
        let (equality, inequality) = compared("(r.river_id = s.river_id)", "s");
        assert_eq!(
            (equality, inequality),
            (vec!["river_id".to_owned()], vec![])
        );
        let (equality, _) = compared("(status = ANY ('{a,b}'::text[]))", "s");
        assert_eq!(equality, ["status"]);
        let (equality, inequality) = compared("(level <> 0)", "s");
        assert!(equality.is_empty() && inequality.is_empty());
    }
}
