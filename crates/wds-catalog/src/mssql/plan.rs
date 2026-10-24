//! SQL Server's plans: SET SHOWPLAN_XML ON makes each batch return its
//! plan as XML instead of running; SET STATISTICS XML ON runs it, in a
//! transaction rolled back, and returns the plan with what each step did.

use roxmltree::{Document, Node};

use crate::Row;
use crate::plan::{Actual, Explain, MissingIndex, Operator, OperatorKind, Statement};

pub const EXPLAIN: Explain = Explain {
    before: &["SET SHOWPLAN_XML ON"],
    after: &["SET SHOWPLAN_XML OFF"],
    statements: false,
    parse,
    ..Explain::ESTIMATED
};

pub const ANALYZE: Explain = Explain {
    before: &["SET STATISTICS XML ON"],
    after: &["SET STATISTICS XML OFF"],
    statements: false,
    transaction: true,
    parse,
    ..Explain::ESTIMATED
};

/// Rows that hold a plan document; run, the batch's own results come too.
fn parse(_: &str, rows: &[Vec<Row>]) -> Result<Vec<Statement>, String> {
    let mut statements = Vec::new();
    let documents = rows
        .iter()
        .flatten()
        .filter_map(|row| row.first().cloned().flatten())
        .filter(|cell| cell.trim_start().starts_with("<ShowPlanXML"));
    for xml in documents {
        let doc =
            Document::parse(&xml).map_err(|err| format!("The plan is not readable: {err}"))?;
        statements.extend(
            doc.descendants()
                .filter(|n| n.is_element() && n.has_attribute("StatementText"))
                .map(statement),
        );
    }
    Ok(statements)
}

fn statement(node: Node) -> Statement {
    let text = node.attribute("StatementText").unwrap_or_default().trim();
    let cost = number(node, "StatementSubTreeCost");
    let plan = node.children().find(|n| n.has_tag_name("QueryPlan"));
    let root = plan.map(|plan| {
        let top = plan
            .children()
            .find(|n| n.has_tag_name("RelOp"))
            .map(operator);
        let mut properties = attributes(node);
        properties.retain(|(name, _)| name != "Statement Text");
        properties.extend(attributes(plan));
        Operator {
            name: node
                .attribute("StatementType")
                .unwrap_or("Statement")
                .to_owned(),
            kind: OperatorKind::Result,
            total_cost: cost,
            rows: number(node, "StatementEstRows"),
            actual: top.as_ref().and_then(|top| top.actual),
            properties,
            children: top.into_iter().collect(),
            ..Operator::default()
        }
    });
    let time_ms = plan
        .and_then(|plan| plan.children().find(|n| n.has_tag_name("QueryTimeStats")))
        .and_then(|stats| stats.attribute("ElapsedTime"))
        .and_then(|time| time.parse().ok());
    let missing = plan
        .into_iter()
        .flat_map(|plan| {
            plan.descendants()
                .filter(|n| n.has_tag_name("MissingIndexGroup"))
        })
        .flat_map(|group| {
            let impact = group.attribute("Impact").and_then(|i| i.parse().ok());
            group
                .children()
                .filter(|n| n.has_tag_name("MissingIndex"))
                .map(move |index| missing_index(index, impact))
        })
        .collect();
    Statement {
        text: text.to_owned(),
        cost,
        root,
        missing,
        time_ms,
    }
}

fn missing_index(index: Node, impact: Option<f64>) -> MissingIndex {
    let columns = |usage: &str| -> Vec<String> {
        index
            .children()
            .filter(|g| g.has_tag_name("ColumnGroup") && g.attribute("Usage") == Some(usage))
            .flat_map(|g| g.children().filter(|c| c.has_tag_name("Column")))
            .filter_map(|c| c.attribute("Name").map(unbracket))
            .collect()
    };
    MissingIndex {
        impact,
        schema: unbracket(index.attribute("Schema").unwrap_or_default()),
        table: unbracket(index.attribute("Table").unwrap_or_default()),
        equality: columns("EQUALITY"),
        inequality: columns("INEQUALITY"),
        include: columns("INCLUDE"),
    }
}

fn operator(node: Node) -> Operator {
    let physical = node.attribute("PhysicalOp").unwrap_or_default();
    let logical = node.attribute("LogicalOp").unwrap_or_default();
    let owned: Vec<Node> = owned(node).collect();
    let object = owned.iter().find(|n| n.has_tag_name("Object"));
    let mut properties = attributes(node);
    if let Some(object) = object {
        let name = ["Database", "Schema", "Table", "Index"]
            .iter()
            .filter_map(|part| object.attribute(*part))
            .map(unbracket)
            .collect::<Vec<_>>()
            .join(".");
        properties.push(("Object".into(), name));
    }
    let scalars = |tag: &str| -> Vec<String> {
        owned
            .iter()
            .filter(|n| n.has_tag_name(tag))
            .flat_map(|n| {
                n.descendants()
                    .filter(|s| s.has_tag_name("ScalarOperator"))
                    .take(1)
            })
            .filter_map(|s| s.attribute("ScalarString").map(str::to_owned))
            .collect()
    };
    for predicate in scalars("Predicate") {
        properties.push(("Predicate".into(), predicate));
    }
    let seeks = seek_keys(&owned);
    if !seeks.is_empty() {
        properties.push(("Seek Keys".into(), seeks.join(" AND ")));
    }
    for (tag, label) in [("OutputList", "Output List"), ("OrderBy", "Order By")] {
        let columns: Vec<String> = owned
            .iter()
            .filter(|n| n.has_tag_name(tag))
            .flat_map(|n| {
                n.descendants()
                    .filter(|c| c.has_tag_name("ColumnReference"))
            })
            .map(column)
            .collect();
        if !columns.is_empty() {
            properties.push((label.into(), columns.join(", ")));
        }
    }
    for warnings in owned.iter().filter(|n| n.has_tag_name("Warnings")) {
        let told: Vec<String> = warnings
            .children()
            .filter(|n| n.is_element())
            .map(|n| spaced(n.tag_name().name()))
            .chain(warnings.attributes().map(|a| spaced(a.name())))
            .collect();
        properties.push(("Warnings".into(), told.join(", ")));
    }
    Operator {
        name: physical.to_owned(),
        detail: match logical == physical {
            true => String::new(),
            false => logical.to_owned(),
        },
        object: object.map(object_label).unwrap_or_default(),
        kind: kind(physical, logical),
        total_cost: number(node, "EstimatedTotalSubtreeCost"),
        rows: number(node, "EstimateRows"),
        actual: actual(&owned),
        properties,
        children: owned
            .iter()
            .filter(|n| n.has_tag_name("RelOp"))
            .map(|n| operator(*n))
            .collect(),
    }
}

/// What the threads that ran it did: their rows and runs added up, the
/// longest time.
fn actual(owned: &[Node]) -> Option<Actual> {
    let counters: Vec<&Node> = owned
        .iter()
        .filter(|n| n.has_tag_name("RunTimeCountersPerThread"))
        .collect();
    if counters.is_empty() {
        return None;
    }
    let sum = |name: &str| counters.iter().map(|c| number(**c, name)).sum::<f64>();
    let time_ms = counters
        .iter()
        .filter_map(|c| c.attribute("ActualElapsedms")?.parse::<f64>().ok())
        .reduce(f64::max);
    Some(Actual {
        rows: sum("ActualRows"),
        loops: sum("ActualExecutions"),
        time_ms,
    })
}

/// The elements below `op` that are its own, not its inputs'.
fn owned<'a, 'i>(op: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    op.descendants().skip(1).filter(move |n| {
        n.is_element() && n.ancestors().skip(1).find(|a| a.has_tag_name("RelOp")) == Some(op)
    })
}

/// "alerts.alerts_pk a": the table, its index and the alias.
fn object_label(object: &Node) -> String {
    let mut label = ["Table", "Index"]
        .iter()
        .filter_map(|part| object.attribute(*part))
        .map(unbracket)
        .collect::<Vec<_>>()
        .join(".");
    if let Some(alias) = object.attribute("Alias") {
        label.push(' ');
        label.push_str(&unbracket(alias));
    }
    label
}

/// `column = value` of each key an index seek starts, ends or matches at.
fn seek_keys(owned: &[Node]) -> Vec<String> {
    let mut keys = Vec::new();
    for range in owned
        .iter()
        .filter(|n| matches!(n.tag_name().name(), "Prefix" | "StartRange" | "EndRange"))
    {
        let op = match range.attribute("ScanType").unwrap_or("EQ") {
            "EQ" => "=",
            "GT" => ">",
            "GE" => ">=",
            "LT" => "<",
            "LE" => "<=",
            other => other,
        };
        let columns = range
            .descendants()
            .filter(|n| n.has_tag_name("RangeColumns"))
            .flat_map(|n| {
                n.descendants()
                    .filter(|c| c.has_tag_name("ColumnReference"))
            })
            .map(column);
        let values = range
            .descendants()
            .filter(|n| n.has_tag_name("RangeExpressions"))
            .flat_map(|n| n.children().filter(|s| s.has_tag_name("ScalarOperator")))
            .map(|s| s.attribute("ScalarString").unwrap_or_default().to_owned());
        keys.extend(columns.zip(values).map(|(c, v)| format!("{c} {op} {v}")));
    }
    keys
}

/// "a.level", with the alias or table it is qualified by.
fn column(reference: Node) -> String {
    let name = unbracket(reference.attribute("Column").unwrap_or_default());
    match reference
        .attribute("Alias")
        .or(reference.attribute("Table"))
    {
        Some(qualifier) => format!("{}.{name}", unbracket(qualifier)),
        None => name,
    }
}

fn kind(physical: &str, logical: &str) -> OperatorKind {
    use OperatorKind::*;
    match physical {
        "Table Scan" => Scan,
        "Clustered Index Scan" | "Index Scan" | "Columnstore Index Scan" => IndexScan,
        "Clustered Index Seek" | "Index Seek" | "Key Lookup" | "RID Lookup" => Seek,
        "Nested Loops" | "Merge Join" | "Adaptive Join" => Join,
        "Hash Match" if logical.contains("Join") || logical.contains("Semi") => Join,
        "Hash Match" | "Stream Aggregate" | "Window Aggregate" => Aggregate,
        "Sort" | "Top N Sort" => Sort,
        "Filter" => Filter,
        "Compute Scalar" | "Constant Scan" => Compute,
        _ if ["Insert", "Update", "Delete"]
            .iter()
            .any(|verb| physical.ends_with(verb)) =>
        {
            Modify
        }
        _ => Other,
    }
}

/// Every attribute, its name spaced: "Estimate Rows".
fn attributes(node: Node) -> Vec<(String, String)> {
    node.attributes()
        .map(|a| (spaced(a.name()), a.value().to_owned()))
        .collect()
}

/// "EstimatedTotalSubtreeCost" as "Estimated Total Subtree Cost".
fn spaced(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (ix, c) in chars.iter().enumerate() {
        let next_lower = chars.get(ix + 1).is_some_and(|n| n.is_lowercase());
        let prev_lower = ix > 0 && chars[ix - 1].is_lowercase();
        if ix > 0 && c.is_uppercase() && (prev_lower || next_lower) {
            out.push(' ');
        }
        out.push(*c);
    }
    out
}

fn number(node: Node, attribute: &str) -> f64 {
    node.attribute(attribute)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.)
}

fn unbracket(name: &str) -> String {
    name.trim_start_matches('[')
        .trim_end_matches(']')
        .replace("]]", "]")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"<ShowPlanXML xmlns="http://schemas.microsoft.com/sqlserver/2004/07/showplan" Version="1.6">
<BatchSequence><Batch><Statements>
<StmtSimple StatementText="select * from hydro.alerts a where acknowledged = 0 order by raised_at" StatementId="1" StatementType="SELECT" StatementSubTreeCost="0.5" StatementEstRows="12">
<QueryPlan CachedPlanSize="24">
<MissingIndexes><MissingIndexGroup Impact="72.5"><MissingIndex Database="[waterdata]" Schema="[hydro]" Table="[alerts]">
<ColumnGroup Usage="EQUALITY"><Column Name="[acknowledged]" ColumnId="6"/></ColumnGroup>
<ColumnGroup Usage="INCLUDE"><Column Name="[level]" ColumnId="4"/></ColumnGroup>
</MissingIndex></MissingIndexGroup></MissingIndexes>
<RelOp NodeId="0" PhysicalOp="Sort" LogicalOp="Sort" EstimateRows="12" EstimatedTotalSubtreeCost="0.5">
<OutputList><ColumnReference Schema="[hydro]" Table="[alerts]" Alias="[a]" Column="[level]"/></OutputList>
<Sort Distinct="0"><OrderBy><OrderByColumn Ascending="1"><ColumnReference Alias="[a]" Column="[raised_at]"/></OrderByColumn></OrderBy>
<RelOp NodeId="1" PhysicalOp="Clustered Index Scan" LogicalOp="Clustered Index Scan" EstimateRows="12" EstimatedTotalSubtreeCost="0.2">
<RunTimeInformation><RunTimeCountersPerThread Thread="0" ActualRows="7" ActualExecutions="1" ActualElapsedms="3"/></RunTimeInformation>
<IndexScan Ordered="0"><Object Database="[waterdata]" Schema="[hydro]" Table="[alerts]" Index="[alerts_pk]" Alias="[a]"/>
<Predicate><ScalarOperator ScalarString="[a].[acknowledged]=(0)"/></Predicate></IndexScan>
</RelOp></Sort></RelOp>
</QueryPlan></StmtSimple>
<StmtSimple StatementText="set nocount on" StatementType="SET ON/OFF"/>
</Statements></Batch></BatchSequence></ShowPlanXML>"#;

    #[test]
    fn a_plan_read() {
        let rows = [vec![
            vec![Some("not a plan".to_owned())],
            vec![Some(PLAN.to_owned())],
        ]];
        let statements = parse("", &rows).unwrap();
        assert_eq!(statements.len(), 2);
        let first = &statements[0];
        assert_eq!(first.cost, 0.5);
        let root = first.root.as_ref().unwrap();
        assert_eq!(
            (root.name.as_str(), root.kind),
            ("SELECT", OperatorKind::Result)
        );
        let sort = &root.children[0];
        assert_eq!(sort.kind, OperatorKind::Sort);
        assert!(
            sort.properties
                .contains(&("Order By".into(), "a.raised_at".into()))
        );
        assert!(
            sort.properties
                .contains(&("Output List".into(), "a.level".into()))
        );
        let scan = &sort.children[0];
        assert_eq!(scan.object, "alerts.alerts_pk a");
        assert_eq!(
            scan.actual,
            Some(Actual {
                rows: 7.,
                loops: 1.,
                time_ms: Some(3.)
            })
        );
        assert_eq!(sort.actual, None);
        assert!(
            scan.properties
                .contains(&("Predicate".into(), "[a].[acknowledged]=(0)".into()))
        );
        assert!((sort.own_cost() - 0.3).abs() < 1e-9);
        assert_eq!(
            first.missing,
            [MissingIndex {
                impact: Some(72.5),
                schema: "hydro".into(),
                table: "alerts".into(),
                equality: vec!["acknowledged".into()],
                inequality: vec![],
                include: vec!["level".into()],
            }]
        );
        assert_eq!(statements[1].root, None);
    }

    #[test]
    fn names_spaced() {
        assert_eq!(
            spaced("EstimatedTotalSubtreeCost"),
            "Estimated Total Subtree Cost"
        );
        assert_eq!(spaced("EstimateIO"), "Estimate IO");
        assert_eq!(spaced("CPU"), "CPU");
    }
}
