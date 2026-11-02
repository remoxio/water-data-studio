//! Data masking as query results get it: a server's rules show a table
//! column's values as a text of their own, or as NULL.

use wds_catalog::masking::{self, Target, Told};
use wds_jdbc::StatementResult;
use wds_servers::Registration;
use wds_servers::masking::MaskRule;

/// What a masked column's header gets.
pub const MASKED: &str = " (masked)";

/// Masks what `sql` gave on the server of `reg`, as its rules say: the
/// columns masked, of each result set.
pub fn apply(reg: &Registration, sql: &str, results: &mut [StatementResult]) -> Vec<Vec<usize>> {
    let masking = &reg.masking;
    let rules: Vec<&MaskRule> = masking.rules.iter().filter(|r| r.enabled).collect();
    if !masking.enabled || rules.is_empty() {
        return Vec::new();
    }
    let targets: Vec<Target> = rules
        .iter()
        .map(|rule| Target {
            database: &rule.database,
            schema: &rule.schema,
            table: &rule.table,
            column: &rule.column,
        })
        .collect();
    let told: Vec<Vec<Told>> = results
        .iter()
        .filter_map(|result| match result {
            StatementResult::Rows(table) => Some(
                table
                    .columns
                    .iter()
                    .map(|column| Told {
                        label: column.name.clone(),
                        catalog: column.source.catalog.clone(),
                        schema: column.source.schema.clone(),
                        table: column.source.table.clone(),
                        column: column.source.column.clone(),
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    let found = masking::masked(sql, &reg.database, &told, &targets);
    let tables = results.iter_mut().filter_map(|result| match result {
        StatementResult::Rows(table) => Some(table),
        _ => None,
    });
    let mut masked = Vec::new();
    for (table, found) in tables.zip(found) {
        masked.push(Vec::new());
        for (ix, target) in found.into_iter().enumerate() {
            let Some(target) = target else {
                continue;
            };
            masked.last_mut().expect("pushed above").push(ix);
            let with = Some(rules[target].with.clone()).filter(|with| !with.is_empty());
            for row in &mut table.rows {
                if let Some(cell) = row.get_mut(ix) {
                    *cell = with.clone();
                }
            }
            if masking.mark_headers {
                table.columns[ix].name.push_str(MASKED);
            }
        }
    }
    masked
}

#[cfg(test)]
mod tests {
    use wds_jdbc::{Column, ResultTable, StatementResult};

    use wds_servers::Registration;
    use wds_servers::masking::{MaskRule, Masking};

    use super::apply;

    #[test]
    fn masked_columns_show_their_text_or_null() {
        let reg = Registration {
            database: "waterdata".into(),
            masking: Masking {
                enabled: true,
                mark_headers: true,
                rules: vec![MaskRule {
                    enabled: true,
                    database: "waterdata".into(),
                    schema: "hydro".into(),
                    table: "stations".into(),
                    column: "name".into(),
                    with: String::new(),
                }],
            },
            ..Registration::default()
        };
        let column = |name: &str| Column {
            name: name.into(),
            ..Column::default()
        };
        let mut results = vec![StatementResult::Rows(ResultTable {
            columns: vec![column("code"), column("name")],
            rows: vec![vec![Some("DU001".into()), Some("Mohács".into())]],
            truncated: false,
        })];
        apply(&reg, "select code, name from hydro.stations", &mut results);
        let StatementResult::Rows(table) = &results[0] else {
            panic!("rows");
        };
        assert_eq!(table.rows[0], [Some("DU001".into()), None]);
        assert_eq!(table.columns[1].name, "name (masked)");
    }
}
