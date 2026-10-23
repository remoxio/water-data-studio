//! Describe: a table's or view's definition as text, which the Query
//! Analyzer shows for the name at the caret.

use std::collections::BTreeMap;

use crate::index::IndexDef;
use crate::scripts::{ColumnPrivilege, by_column};
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, Privilege, TableDef};
use crate::{Dialect, Folder};

/// The columns, constraints, indexes and permissions of a table.
pub fn table(
    dialect: Dialect,
    database: &str,
    def: &TableDef,
    indexes: &[IndexDef],
    column_grants: &[ColumnPrivilege],
) -> String {
    let forms = dialect.forms();
    let mut out = heading("Table", database, &def.schema, &def.name, &def.comment);
    let comments = def.columns.iter().any(|c| !c.comment.is_empty());
    let mut header = vec!["Column", "Type", "Nullable", "Default"];
    if comments {
        header.push("Comment");
    }
    let rows = def
        .columns
        .iter()
        .map(|c| {
            let mut row = vec![
                c.name.clone(),
                forms.type_label(c),
                yes_no(c.nullable),
                default_of(c),
            ];
            if comments {
                row.push(c.comment.clone());
            }
            row
        })
        .collect();
    section(&mut out, "Columns", &header, rows);
    let mut constraints: Vec<&ConstraintDef> = def.constraints.iter().collect();
    constraints.sort_by_key(|c| c.kind as u8);
    let rows = constraints
        .into_iter()
        .map(|c| vec![c.kind.label().to_owned(), c.name.clone(), definition_of(c)])
        .collect();
    section(
        &mut out,
        "Constraints",
        &["Kind", "Name", "Definition"],
        rows,
    );
    let rows = indexes
        .iter()
        .map(|i| vec![i.name.clone(), index_definition(i)])
        .collect();
    section(&mut out, "Indexes", &["Index", "Definition"], rows);
    let every = forms.privileges(Folder::Tables);
    let rows = def
        .grants
        .iter()
        .map(|g| {
            let (all, grantable) = privileges(&g.privileges, every);
            vec![g.grantee.clone(), all, grantable]
        })
        .collect();
    let header = ["Grantee", "Privileges", "With Grant Option"];
    section(&mut out, "Permissions", &header, rows);
    let rows = by_column(column_grants)
        .into_iter()
        .map(|(column, grantee, granted)| {
            let (all, grantable) = privileges(&granted, forms.column_privileges());
            vec![column.to_owned(), grantee.to_owned(), all, grantable]
        })
        .collect();
    let header = ["Column", "Grantee", "Privileges", "With Grant Option"];
    section(&mut out, "Column Permissions", &header, rows);
    out
}

/// The columns of a view, or of another object that has only columns:
/// (name, type).
pub fn columns(
    kind: &str,
    database: &str,
    schema: &str,
    name: &str,
    columns: &[(String, String)],
) -> String {
    let mut out = heading(kind, database, schema, name, "");
    let rows = columns
        .iter()
        .map(|(name, data_type)| vec![name.clone(), data_type.clone()])
        .collect();
    section(&mut out, "Columns", &["Column", "Type"], rows);
    out
}

/// "Table waterdata.hydro.stations" and the comment; a schema that is the
/// database (MySQL's) is named once.
fn heading(kind: &str, database: &str, schema: &str, name: &str, comment: &str) -> String {
    let mut parts = Vec::new();
    if !database.is_empty() {
        parts.push(database);
    }
    if !schema.is_empty() && schema != database {
        parts.push(schema);
    }
    parts.push(name);
    let mut out = format!("{kind} {}\n", parts.join("."));
    if !comment.is_empty() {
        out.push_str(&one_line(comment));
        out.push('\n');
    }
    out
}

fn yes_no(on: bool) -> String {
    if on { "yes" } else { "no" }.to_owned()
}

/// What fills a column without a value: its identity, default and what
/// follows it.
fn default_of(c: &ColumnDef) -> String {
    let identity = c
        .identity
        .as_ref()
        .map(|i| match (i.seed.as_str(), i.increment.as_str()) {
            ("", "") => "identity".to_owned(),
            (seed, increment) => format!("identity({seed}, {increment})"),
        });
    [
        identity.unwrap_or_default(),
        c.default.clone(),
        c.options.clone(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ")
}

fn definition_of(c: &ConstraintDef) -> String {
    let columns = format!("({})", c.columns.join(", "));
    match c.kind {
        ConstraintKind::PrimaryKey | ConstraintKind::Unique => match c.index_type.as_str() {
            "" => columns,
            index => format!("{columns} {}", index.to_lowercase()),
        },
        ConstraintKind::ForeignKey => {
            let table = match c.ref_schema.as_str() {
                "" => c.ref_table.clone(),
                schema => format!("{schema}.{}", c.ref_table),
            };
            let mut text = format!(
                "{columns} references {table} ({})",
                c.ref_columns.join(", ")
            );
            for (on, action) in [("delete", &c.on_delete), ("update", &c.on_update)] {
                if !action.is_empty() && !action.eq_ignore_ascii_case("no action") {
                    text.push_str(&format!(", on {on} {}", action.to_lowercase()));
                }
            }
            text
        }
        ConstraintKind::Check => c.check.clone(),
        ConstraintKind::Exclusion | ConstraintKind::Connection => match c.definition.as_str() {
            "" => columns,
            definition => definition.to_owned(),
        },
    }
}

fn index_definition(i: &IndexDef) -> String {
    let mut text = String::new();
    if i.unique {
        text.push_str("unique ");
    }
    // An access method follows USING; other kinds (bitmap, clustered,
    // fulltext) are a word of their own.
    let method = i.method.to_lowercase();
    match method.as_str() {
        "" | "btree" | "normal" => {}
        "hash" | "gist" | "gin" | "brin" | "spgist" => text.push_str(&format!("using {method} ")),
        kind => text.push_str(&format!("{kind} ")),
    }
    let columns: Vec<String> = i
        .columns
        .iter()
        .map(|c| match c.descending {
            true => format!("{} desc", c.name),
            false => c.name.clone(),
        })
        .collect();
    text.push_str(&format!("({})", columns.join(", ")));
    if !i.include.is_empty() {
        text.push_str(&format!(" include ({})", i.include.join(", ")));
    }
    if !i.predicate.is_empty() {
        text.push_str(&format!(" where {}", i.predicate));
    }
    text
}

/// All the privileges, and those granted with grant option; ALL when they
/// are `every` one there is.
fn privileges(granted: &BTreeMap<Privilege, bool>, every: &[Privilege]) -> (String, String) {
    let list = |grantable: bool| {
        let listed: Vec<Privilege> = granted
            .iter()
            .filter(|(_, with)| **with || !grantable)
            .map(|(privilege, _)| *privilege)
            .collect();
        if !every.is_empty()
            && listed.len() == every.len()
            && every.iter().all(|p| listed.contains(p))
        {
            return "ALL".to_owned();
        }
        listed
            .iter()
            .map(|privilege| privilege.keyword())
            .collect::<Vec<_>>()
            .join(", ")
    };
    (list(false), list(true))
}

/// Text that may run over several lines, on one.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A titled table of aligned columns; nothing when there are no rows.
fn section(out: &mut String, title: &str, header: &[&str], rows: Vec<Vec<String>>) {
    if rows.is_empty() {
        return;
    }
    let rows: Vec<Vec<String>> = rows
        .into_iter()
        .map(|row| row.iter().map(|cell| one_line(cell)).collect())
        .collect();
    let widths: Vec<usize> = header
        .iter()
        .enumerate()
        .map(|(ix, title)| {
            rows.iter()
                .map(|row| row[ix].chars().count())
                .chain([title.chars().count()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |out: &mut String, cells: Vec<String>| {
        let padded: Vec<String> = cells
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:width$}"))
            .collect();
        out.push_str(format!("  {}", padded.join("  ")).trim_end());
        out.push('\n');
    };
    out.push('\n');
    out.push_str(title);
    out.push('\n');
    line(out, header.iter().map(|title| title.to_string()).collect());
    line(out, widths.iter().map(|width| "-".repeat(*width)).collect());
    for row in rows {
        line(out, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::IndexColumn;
    use crate::table::{Grant, Identity};

    fn column(name: &str, data_type: &str, nullable: bool) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            ..ColumnDef::default()
        }
    }

    #[test]
    fn a_table_described() {
        let def = TableDef {
            schema: "hydro".into(),
            name: "alerts".into(),
            comment: "Raised by\nthe trigger".into(),
            columns: vec![
                ColumnDef {
                    identity: Some(Identity {
                        seed: "1".into(),
                        increment: "1".into(),
                        not_for_replication: false,
                    }),
                    ..column("alert_no", "int", false)
                },
                ColumnDef {
                    precision: "7".into(),
                    scale: "1".into(),
                    default: "0".into(),
                    ..column("level", "decimal", true)
                },
            ],
            constraints: vec![
                ConstraintDef {
                    name: "alerts_pk".into(),
                    columns: vec!["alert_no".into()],
                    ..ConstraintDef::default()
                },
                ConstraintDef {
                    name: "alerts_station".into(),
                    kind: ConstraintKind::ForeignKey,
                    columns: vec!["station_id".into()],
                    ref_schema: "hydro".into(),
                    ref_table: "stations".into(),
                    ref_columns: vec!["station_id".into()],
                    on_delete: "CASCADE".into(),
                    on_update: "NO ACTION".into(),
                    ..ConstraintDef::default()
                },
            ],
            grants: vec![Grant {
                grantee: "readers".into(),
                privileges: [(Privilege::Select, false), (Privilege::Update, true)].into(),
            }],
            ..TableDef::default()
        };
        let index = IndexDef {
            name: "alerts_open".into(),
            unique: true,
            columns: vec![IndexColumn {
                name: "level".into(),
                expression: false,
                descending: true,
            }],
            predicate: "level > 0".into(),
            ..IndexDef::default()
        };
        let grant = ColumnPrivilege {
            column: "level".into(),
            grantee: "writers".into(),
            privilege: Privilege::Update,
            grantable: false,
        };
        let text = table(Dialect::SqlServer, "waterdata", &def, &[index], &[grant]);
        let expected = "\
Table waterdata.hydro.alerts
Raised by the trigger

Columns
  Column    Type          Nullable  Default
  --------  ------------  --------  --------------
  alert_no  int           no        identity(1, 1)
  level     decimal(7,1)  yes       0

Constraints
  Kind         Name            Definition
  -----------  --------------  ----------------------------------------------------------------------
  Primary Key  alerts_pk       (alert_no)
  Foreign Key  alerts_station  (station_id) references hydro.stations (station_id), on delete cascade

Indexes
  Index        Definition
  -----------  -----------------------------------
  alerts_open  unique (level desc) where level > 0

Permissions
  Grantee  Privileges      With Grant Option
  -------  --------------  -----------------
  readers  SELECT, UPDATE  UPDATE

Column Permissions
  Column  Grantee  Privileges  With Grant Option
  ------  -------  ----------  -----------------
  level   writers  UPDATE
";
        assert_eq!(text, expected);
    }

    #[test]
    fn a_view_and_a_schema_that_is_the_database() {
        let columns = [("id".to_owned(), "int".to_owned())];
        let text = super::columns("View", "waterdata", "waterdata", "open_alerts", &columns);
        assert_eq!(
            text,
            "View waterdata.open_alerts\n\nColumns\n  Column  Type\n  ------  ----\n  id      int\n"
        );
    }
}
