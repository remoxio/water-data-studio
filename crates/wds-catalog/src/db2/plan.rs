//! Db2's plans: EXPLAIN PLAN writes the operators and the streams between
//! them to the explain tables, which WDS makes in SYSTOOLS when there are
//! none, reads, and clears again. Db2 suggests indexes only through its
//! Design Advisor; WDS suggests one for each table scanned whole to keep
//! only the rows its predicates pick.

use crate::Row;
use crate::plan::{self, Explain, MissingIndex, Operator, OperatorKind, Statement};
use crate::tree::text;

/// Makes the explain tables when neither the user nor SYSTOOLS has them.
const TABLES: &str = "\
BEGIN
  IF NOT EXISTS (SELECT 1 FROM SYSCAT.TABLES WHERE TABNAME = 'EXPLAIN_INSTANCE'
      AND TABSCHEMA IN (SESSION_USER, 'SYSTOOLS')) THEN
    CALL SYSPROC.SYSINSTALLOBJECTS('EXPLAIN', 'C', CAST(NULL AS VARCHAR(128)), CAST(NULL AS VARCHAR(128)));
  END IF;
END";

/// Every table of an explanation goes with its instance.
const CLEAR: &str = "\
delete from systools.explain_instance i
where i.explain_requester = session_user and exists (select 1 from systools.explain_statement s
  where s.explain_requester = i.explain_requester and s.explain_time = i.explain_time
    and s.source_name = i.source_name and s.source_schema = i.source_schema
    and s.source_version = i.source_version and s.querytag = 'WDS')";

/// The explained statement.
macro_rules! explained {
    () => {
        "with s(r, t, n, c) as (
  select explain_requester, explain_time, stmtno, sectno from systools.explain_statement
  where querytag = 'WDS' and explain_level = 'P' and explain_requester = session_user
  order by explain_time desc fetch first 1 row only
)"
    };
}

/// Of the plan's rows of a table `x`.
macro_rules! of_plan {
    ($x:literal) => {
        concat!(
            $x,
            ".explain_requester = s.r and ",
            $x,
            ".explain_time = s.t and ",
            $x,
            ".explain_level = 'P' and ",
            $x,
            ".stmtno = s.n and ",
            $x,
            ".sectno = s.c"
        )
    };
}

/// The operators: (id, the one it feeds, type, total cost, I/O cost, CPU
/// cost, first row cost, buffers, rows, its output's stream, the tables
/// and indexes it reads, their columns as `+Q2.LEVEL+Q2.FLOW`).
const OPERATORS: &str = concat!(
    explained!(),
    ",
w as (select x.* from systools.explain_stream x, s where ",
    of_plan!("x"),
    "),
d(id, objects, columns) as (
  select target_id, listagg(rtrim(object_schema) || '.' || object_name, ', '),
    min(varchar(substr(column_names, 1, 2000)))
  from w where source_type = 'D' group by target_id
)
select o.operator_id, w.target_id, rtrim(o.operator_type), o.total_cost, o.io_cost,
  o.cpu_cost, o.first_row_cost, o.buffers, w.stream_count, w.stream_id, d.objects, d.columns
from systools.explain_operator o
join s on ",
    of_plan!("o"),
    "
left join w on w.source_type = 'O' and w.source_id = o.operator_id
left join d on d.id = o.operator_id
order by w.stream_id, o.operator_id"
);

/// What the optimizer says of each operator: (id, name, value).
const ARGUMENTS: &str = concat!(
    explained!(),
    "
select a.operator_id, rtrim(a.argument_type),
  coalesce(rtrim(a.argument_value), varchar(substr(a.long_argument_value, 1, 4000)))
from systools.explain_argument a
join s on ",
    of_plan!("a"),
    "
order by a.operator_id"
);

/// The predicates each operator applies: (id, how, text).
const PREDICATES: &str = concat!(
    explained!(),
    "
select p.operator_id, rtrim(p.how_applied), varchar(substr(p.predicate_text, 1, 4000))
from systools.explain_predicate p
join s on ",
    of_plan!("p"),
    "
order by p.operator_id, p.predicate_id"
);

pub const EXPLAIN: Explain = Explain {
    before: &[TABLES],
    wrap: |sql| {
        vec![
            CLEAR.to_owned(),
            format!("EXPLAIN PLAN SET QUERYTAG = 'WDS' FOR {sql}"),
            OPERATORS.to_owned(),
            ARGUMENTS.to_owned(),
            PREDICATES.to_owned(),
            CLEAR.to_owned(),
        ]
    },
    parse: |sql, rows| {
        let read = |ix: usize| rows.get(ix).map_or(&[][..], Vec::as_slice);
        parse(sql, read(2), read(3), read(4))
    },
    ..Explain::ESTIMATED
};

struct Line {
    id: String,
    parent: String,
    op: Operator,
}

fn parse(
    sql: &str,
    operators: &[Row],
    arguments: &[Row],
    predicates: &[Row],
) -> Result<Vec<Statement>, String> {
    let mut missing = Vec::new();
    let lines: Vec<Line> = operators
        .iter()
        .map(|row| line(row, arguments, predicates, &mut missing))
        .collect();
    let root = lines
        .iter()
        .position(|l| l.parent.is_empty())
        .ok_or("The server returned no plan.")?;
    let mut root = tree(&lines, root);
    if root.rows == 0. {
        root.rows = root.children.iter().map(|c| c.rows).sum();
    }
    Ok(vec![Statement {
        text: sql.trim().to_owned(),
        cost: root.total_cost,
        root: Some(root),
        missing,
        time_ms: None,
    }])
}

/// The operator at `at` with its inputs, in the order of their streams.
fn tree(lines: &[Line], at: usize) -> Operator {
    let mut op = lines[at].op.clone();
    op.children = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.parent == lines[at].id)
        .map(|(ix, _)| tree(lines, ix))
        .collect();
    op
}

fn line(row: &Row, arguments: &[Row], predicates: &[Row], missing: &mut Vec<MissingIndex>) -> Line {
    let number = |ix: usize| text(row, ix).parse().unwrap_or(0.);
    let id = text(row, 0);
    let name = text(row, 2);
    let object = text(row, 10);
    // `+Q2.$RID$+Q2.LEVEL`: the table is Q2 in the predicates.
    let alias = text(row, 11)
        .trim_start_matches('+')
        .split('.')
        .next()
        .unwrap_or_default()
        .to_owned();
    let mut properties: Vec<(String, String)> = [
        ("Operator", 2),
        ("Total Cost", 3),
        ("I/O Cost", 4),
        ("CPU Cost", 5),
        ("First Row Cost", 6),
        ("Buffers", 7),
        ("Rows", 8),
        ("Objects", 10),
    ]
    .iter()
    .filter(|(_, ix)| !text(row, *ix).is_empty())
    .map(|(label, ix)| (label.to_string(), text(row, *ix)))
    .collect();
    let mine = |rows: &[Row]| -> Vec<(String, String)> {
        rows.iter()
            .filter(|r| text(r, 0) == id)
            .map(|r| (text(r, 1), text(r, 2)))
            .collect()
    };
    let applied = mine(predicates);
    properties.extend(mine(arguments));
    for (how, predicate) in &applied {
        properties.push((format!("Predicate ({how})"), predicate.clone()));
    }
    let detail = mine(arguments)
        .into_iter()
        .find(|(argument, _)| argument == "JN INPUT")
        .map(|(_, input)| format!("{}{}", &input[..1], input[1..].to_lowercase()))
        .unwrap_or_default();
    let kind = kind(&name);
    if kind == OperatorKind::Scan && !object.is_empty() {
        let filter: Vec<&str> = applied
            .iter()
            .filter(|(how, _)| how == "SARG" || how == "RESID")
            .map(|(_, p)| p.as_str())
            .collect();
        let owned = |q: &[String]| q.last().is_some_and(|q| *q == alias);
        let (equality, inequality) = plan::compared(&filter.join(" AND "), owned);
        let (schema, table) = object.split_once('.').unwrap_or(("", &object));
        let index = MissingIndex {
            impact: None,
            schema: schema.to_owned(),
            table: table.to_owned(),
            equality,
            inequality,
            include: Vec::new(),
        };
        if index.equality.len() + index.inequality.len() > 0 && !missing.contains(&index) {
            missing.push(index);
        }
    }
    Line {
        id,
        parent: text(row, 1),
        op: Operator {
            name,
            detail,
            object,
            kind,
            total_cost: number(3),
            rows: number(8),
            actual: None,
            properties,
            children: Vec::new(),
        },
    }
}

fn kind(operator: &str) -> OperatorKind {
    use OperatorKind::*;
    match operator {
        "RETURN" => Result,
        "TBSCAN" => Scan,
        "IXSCAN" | "EISCAN" | "XISCAN" => IndexScan,
        "FETCH" | "RIDSCN" => Seek,
        "NLJOIN" | "HSJOIN" | "MSJOIN" | "ZZJOIN" => Join,
        "SORT" => Sort,
        "GRPBY" | "UNIQUE" => Aggregate,
        "FILTER" => Filter,
        "INSERT" | "UPDATE" | "DELETE" => Modify,
        _ => Other,
    }
}

#[cfg(test)]
mod tests {
    use super::{OperatorKind, Row, parse};

    fn row(cells: &[&str]) -> Row {
        cells
            .iter()
            .map(|c| (!c.is_empty()).then(|| c.to_string()))
            .collect()
    }

    #[test]
    fn a_plan_read() {
        let operators = [
            row(&["1", "", "RETURN", "224", "", "", "", "", "", "", "", ""]),
            row(&["7", "1", "NLJOIN", "224", "", "", "", "", "2", "7", "", ""]),
            row(&[
                "8",
                "7",
                "TBSCAN",
                "217",
                "",
                "",
                "",
                "",
                "1",
                "2",
                "HYDRO.MEASUREMENTS",
                "+Q2.$RID$+Q2.FLOW_M3S+Q2.LEVEL+Q2.STATION_ID",
            ]),
            row(&[
                "9",
                "7",
                "FETCH",
                "7",
                "",
                "",
                "",
                "",
                "2",
                "6",
                "HYDRO.STATIONS",
                "+Q1.NAME",
            ]),
        ];
        let arguments = [
            row(&["8", "JN INPUT", "OUTER"]),
            row(&["9", "JN INPUT", "INNER"]),
        ];
        let predicates = [
            row(&["7", "JOIN", "(Q2.STATION_ID = Q1.STATION_ID)"]),
            row(&["8", "SARG", "(Q2.FLOW_M3S < 5)"]),
            row(&["8", "SARG", "(Q2.STATION_ID = Q1.STATION_ID)"]),
        ];
        let statements = parse("select …", &operators, &arguments, &predicates).unwrap();
        let root = statements[0].root.as_ref().unwrap();
        assert_eq!((root.kind, root.rows), (OperatorKind::Result, 2.));
        let join = &root.children[0];
        assert_eq!(join.children[0].detail, "Outer");
        assert_eq!(join.children[1].kind, OperatorKind::Seek);
        let missing = &statements[0].missing[0];
        assert_eq!(
            (&missing.equality, &missing.inequality),
            (&vec!["STATION_ID".to_owned()], &vec!["FLOW_M3S".to_owned()])
        );
        assert_eq!(
            missing.script(crate::Dialect::Db2),
            "CREATE INDEX HYDRO.IX_MEASUREMENTS_STATION_ID_FLOW_M3S ON HYDRO.MEASUREMENTS (STATION_ID, FLOW_M3S);"
        );
    }
}
