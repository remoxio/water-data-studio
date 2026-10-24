//! Oracle's plans: EXPLAIN PLAN writes one row per operation, with its
//! parent's id, to PLAN_TABLE, where WDS reads them and clears them again.
//! Run with STATISTICS_LEVEL = ALL, a statement's plan and what each step
//! did are in V$SQL_PLAN_STATISTICS_ALL; its changes are rolled back, so
//! only queries and DML run, as DDL commits on its own. Oracle suggests indexes only through its SQL Tuning Advisor, a
//! paid option; WDS suggests one for each table read whole to keep only the
//! rows its filter picks.

use crate::Row;
use crate::plan::{self, Actual, Explain, MissingIndex, Operator, OperatorKind, Statement};

const READ: &str = "select id, parent_id, operation, options, object_owner, object_name, \
    object_alias, object_type, optimizer, cost, cardinality, bytes, cpu_cost, io_cost, \
    temp_space, access_predicates, filter_predicates, projection, time, qblock_name, \
    partition_start, partition_stop from plan_table where statement_id = 'WDS' order by id";

/// What [`READ`] reads, as the properties call it.
const COLUMNS: [&str; 22] = [
    "Id",
    "Parent Id",
    "Operation",
    "Options",
    "Object Owner",
    "Object Name",
    "Object Alias",
    "Object Type",
    "Optimizer",
    "Cost",
    "Cardinality",
    "Bytes",
    "CPU Cost",
    "IO Cost",
    "Temp Space",
    "Access Predicates",
    "Filter Predicates",
    "Projection",
    "Time",
    "Query Block",
    "Partition Start",
    "Partition Stop",
];

const CLEAR: &str = "delete from plan_table where statement_id = 'WDS'";

pub const EXPLAIN: Explain = Explain {
    wrap: |sql| {
        vec![
            CLEAR.to_owned(),
            format!("EXPLAIN PLAN SET STATEMENT_ID = 'WDS' FOR {sql}"),
            READ.to_owned(),
            CLEAR.to_owned(),
        ]
    },
    parse: |sql, rows| parse(sql, &rows.concat()),
    ..Explain::ESTIMATED
};

/// The session's last statement's plan, as [`READ`] reads, then its last
/// run's starts, rows and time (microseconds).
const READ_RUN: &str = "select id, parent_id, operation, options, object_owner, object_name, \
    object_alias, object_type, optimizer, cost, cardinality, bytes, cpu_cost, io_cost, \
    temp_space, access_predicates, filter_predicates, projection, time, qblock_name, \
    partition_start, partition_stop, last_starts, last_output_rows, last_elapsed_time \
    from v$sql_plan_statistics_all where (sql_id, child_number) = (select prev_sql_id, \
    prev_child_number from v$session where sid = sys_context('userenv', 'sid')) order by id";

pub const ANALYZE: Explain = Explain {
    before: &["ALTER SESSION SET STATISTICS_LEVEL = ALL"],
    after: &["ALTER SESSION SET STATISTICS_LEVEL = TYPICAL"],
    only: &["select", "with", "insert", "update", "delete", "merge"],
    wrap: |sql| vec![sql.to_owned(), READ_RUN.to_owned()],
    transaction: true,
    // The statement's own rows come first.
    parse: |sql, rows| parse(sql, rows.get(1).map_or(&[][..], Vec::as_slice)),
    ..Explain::ESTIMATED
};

struct Line {
    id: String,
    parent: String,
    op: Operator,
}

fn parse(sql: &str, rows: &[Row]) -> Result<Vec<Statement>, String> {
    let mut missing = Vec::new();
    let lines: Vec<Line> = rows.iter().map(|row| line(row, &mut missing)).collect();
    let root = lines
        .iter()
        .position(|l| l.parent.is_empty())
        .ok_or("The server returned no plan.")?;
    let root = tree(&lines, root);
    Ok(vec![Statement {
        text: sql.trim().to_owned(),
        cost: root.total_cost,
        time_ms: root.actual.and_then(|a| a.time_ms),
        root: Some(root),
        missing,
    }])
}

fn tree(lines: &[Line], at: usize) -> Operator {
    let mut op = lines[at].op.clone();
    op.children = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.parent == lines[at].id)
        .map(|(ix, _)| tree(lines, ix))
        .collect();
    // Steps without a cost of their own (UPDATE) cost what their inputs do.
    if op.total_cost == 0. {
        op.total_cost = op.children.iter().map(|c| c.total_cost).sum();
    }
    op
}

fn line(row: &Row, missing: &mut Vec<MissingIndex>) -> Line {
    let text = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
    let number = |ix: usize| text(ix).parse().unwrap_or(0.);
    let (operation, options) = (text(2), text(3));
    let (owner, name) = (text(4), text(5));
    // `"S"@"SEL$1"`: the alias, in its query block.
    let alias = text(6)
        .split('@')
        .next()
        .unwrap_or_default()
        .trim_matches('"')
        .to_owned();
    let mut object = match owner.is_empty() {
        true => name.clone(),
        false => format!("{owner}.{name}"),
    };
    if !alias.is_empty() && alias != name {
        object = format!("{object} {alias}");
    }
    let filter = text(16);
    if operation == "TABLE ACCESS" && options.starts_with("FULL") && !filter.is_empty() {
        let owned = |q: &[String]| q.is_empty() || q.last().is_some_and(|l| *l == alias);
        let (equality, inequality) = plan::compared(&filter, owned);
        let index = MissingIndex {
            impact: None,
            schema: owner.clone(),
            table: name.clone(),
            equality,
            inequality,
            include: Vec::new(),
        };
        let columns = index.equality.len() + index.inequality.len();
        if columns > 0 && !missing.contains(&index) {
            missing.push(index);
        }
    }
    let properties = COLUMNS
        .iter()
        .chain(&["Last Starts", "Last Output Rows", "Last Elapsed Time (µs)"])
        .enumerate()
        .filter_map(|(ix, label)| {
            row.get(ix)
                .cloned()
                .flatten()
                .map(|value| (label.to_string(), value))
        })
        .collect();
    Line {
        id: text(0),
        parent: text(1),
        op: Operator {
            kind: kind(&operation, &options),
            name: operation,
            detail: options,
            object: object.trim().to_owned(),
            total_cost: number(9),
            rows: number(10),
            actual: row.get(22).cloned().flatten().map(|_| {
                let loops = number(22);
                Actual {
                    rows: number(23),
                    loops,
                    time_ms: Some(number(24) / 1000.),
                }
            }),
            properties,
            children: Vec::new(),
        },
    }
}

fn kind(operation: &str, options: &str) -> OperatorKind {
    use OperatorKind::*;
    match (operation, options) {
        (op, _) if op.ends_with(" STATEMENT") => Result,
        ("TABLE ACCESS", o) if o.starts_with("BY") => Seek,
        ("TABLE ACCESS", _) => Scan,
        ("INDEX", o) if o.starts_with("FULL") || o.starts_with("FAST FULL") => IndexScan,
        ("INDEX" | "BITMAP INDEX" | "BITMAP CONVERSION", _) => Seek,
        ("HASH JOIN" | "NESTED LOOPS" | "MERGE JOIN", _) => Join,
        ("SORT" | "HASH", "AGGREGATE" | "GROUP BY" | "GROUP BY NOSORT" | "UNIQUE") => Aggregate,
        ("WINDOW", _) => Aggregate,
        ("SORT", _) => Sort,
        ("FILTER", _) | ("COUNT", "STOPKEY") => Filter,
        ("INSERT" | "UPDATE" | "DELETE" | "MERGE" | "LOAD TABLE", _) => Modify,
        _ => Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[(usize, &str)]) -> Row {
        let mut row = vec![None; COLUMNS.len()];
        for (ix, value) in cells {
            row[*ix] = Some(value.to_string());
        }
        row
    }

    #[test]
    fn a_plan_read() {
        let rows = [
            row(&[(0, "0"), (2, "SELECT STATEMENT"), (9, "7"), (10, "691")]),
            row(&[(0, "1"), (1, "0"), (2, "SORT"), (3, "ORDER BY"), (9, "7")]),
            row(&[(0, "2"), (1, "1"), (2, "MERGE JOIN"), (9, "6")]),
            row(&[
                (0, "3"),
                (1, "2"),
                (2, "TABLE ACCESS"),
                (3, "BY INDEX ROWID"),
                (4, "HYDRO"),
                (5, "STATIONS"),
                (6, r#""S"@"SEL$1""#),
                (9, "2"),
            ]),
            row(&[
                (0, "4"),
                (1, "2"),
                (2, "TABLE ACCESS"),
                (3, "FULL"),
                (4, "HYDRO"),
                (5, "ALERTS"),
                (6, r#""A"@"SEL$1""#),
                (9, "3"),
                (
                    16,
                    r#""A"."ACKNOWLEDGED"=FALSE AND "A"."WATER_LEVEL_CM">100"#,
                ),
            ]),
        ];
        let statements = parse("select …", &rows).unwrap();
        let root = statements[0].root.as_ref().unwrap();
        assert_eq!((root.kind, root.total_cost), (OperatorKind::Result, 7.));
        let join = &root.children[0].children[0];
        assert_eq!((join.kind, join.children.len()), (OperatorKind::Join, 2));
        assert_eq!(join.children[0].object, "HYDRO.STATIONS S");
        assert_eq!(join.children[1].kind, OperatorKind::Scan);
        let missing = &statements[0].missing[0];
        assert_eq!(
            (
                missing.table.as_str(),
                &missing.equality,
                &missing.inequality
            ),
            (
                "ALERTS",
                &vec!["ACKNOWLEDGED".to_owned()],
                &vec!["WATER_LEVEL_CM".to_owned()]
            )
        );
        assert_eq!(
            missing.script(crate::Dialect::Oracle),
            "CREATE INDEX HYDRO.IX_ALERTS_ACKNOWLEDGED_WATER_LEVEL_CM ON HYDRO.ALERTS (ACKNOWLEDGED, WATER_LEVEL_CM);"
        );
    }
}
