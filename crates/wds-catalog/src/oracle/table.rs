//! Oracle tables as the table form edits them. An identity or virtual
//! column keeps its clause in `default`; the NOT NULL checks Oracle makes
//! for columns are their columns' NOT NULL, not constraints. Alter changes
//! what changed: MODIFY names only the parts of a column that did.

use super::ddl;
use crate::Quote;
use crate::Row;
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, Grant, TableDef};
use crate::tree::text;

/// One row: the table's tablespace, 'Y' when temporary, and its comment.
/// Takes the schema and the table.
pub const TABLE: &str = "\
select t.tablespace_name, t.temporary,
  (select comments from all_tab_comments c where c.owner = t.owner and c.table_name = t.table_name)
from all_tables t where t.owner = ? and t.table_name = ?";

/// (name, type, length in characters, 'C' for character semantics, length
/// in bytes, precision, scale, 'Y' when nullable, default, 'YES' for an
/// identity, 'YES' when virtual, how an identity is generated, comment).
/// Takes the schema and the table.
pub const COLUMNS: &str = "\
select c.column_name, c.data_type, c.char_length, c.char_used, c.data_length, c.data_precision,
  c.data_scale, c.nullable, c.data_default, c.identity_column, c.virtual_column,
  (select generation_type from all_tab_identity_cols i
   where i.owner = c.owner and i.table_name = c.table_name and i.column_name = c.column_name),
  (select comments from all_col_comments m
   where m.owner = c.owner and m.table_name = c.table_name and m.column_name = c.column_name)
from all_tab_cols c
where c.owner = ? and c.table_name = ? and c.hidden_column = 'NO'
order by c.column_id";

/// (name, P/U/R/C, condition, referenced schema and table, delete rule,
/// DEFERRABLE, DEFERRED). Takes the schema and the table.
pub const CONSTRAINTS: &str = "\
select c.constraint_name, c.constraint_type, c.search_condition_vc, r.owner, r.table_name,
  c.delete_rule, c.deferrable, c.deferred
from all_constraints c
left join all_constraints r on r.owner = c.r_owner and r.constraint_name = c.r_constraint_name
where c.owner = ? and c.table_name = ? and c.constraint_type in ('P', 'U', 'R', 'C')
order by case c.constraint_type when 'P' then 0 when 'U' then 1 when 'R' then 2 else 3 end,
  c.constraint_name";

/// (constraint, column, the column it references). Takes the schema and the
/// table.
pub const CONSTRAINT_COLUMNS: &str = "\
select cc.constraint_name, cc.column_name, rc.column_name
from all_cons_columns cc
join all_constraints c on c.owner = cc.owner and c.constraint_name = cc.constraint_name
left join all_cons_columns rc on rc.owner = c.r_owner and rc.constraint_name = c.r_constraint_name
  and rc.position = cc.position
where cc.owner = ? and cc.table_name = ?
order by cc.constraint_name, cc.position";

/// The table from the rows of [`TABLE`], [`COLUMNS`], [`CONSTRAINTS`],
/// [`CONSTRAINT_COLUMNS`], and its grants.
pub fn def(schema: &str, name: &str, rows: &[Vec<Row>], grants: Vec<Grant>) -> TableDef {
    let read = |ix: usize| rows.get(ix).map_or(&[][..], Vec::as_slice);
    let table = read(0).first();
    let columns: Vec<ColumnDef> = read(1).iter().map(column).collect();
    let column_names = |constraint: &str, referenced: bool| -> Vec<String> {
        read(3)
            .iter()
            .filter(|row| text(row, 0) == constraint)
            .map(|row| text(row, if referenced { 2 } else { 1 }))
            .collect()
    };
    let constraints = read(2)
        .iter()
        .filter_map(|row| {
            let name = text(row, 0);
            let own = column_names(&name, false);
            let kind = match text(row, 1).as_str() {
                "P" => ConstraintKind::PrimaryKey,
                "U" => ConstraintKind::Unique,
                "R" => ConstraintKind::ForeignKey,
                _ => ConstraintKind::Check,
            };
            let check = text(row, 2);
            // A column's NOT NULL.
            if kind == ConstraintKind::Check
                && own.len() == 1
                && check.trim() == format!("\"{}\" IS NOT NULL", own[0])
            {
                return None;
            }
            let on_delete = match text(row, 5).as_str() {
                "NO ACTION" => String::new(),
                rule => rule.to_owned(),
            };
            Some(ConstraintDef {
                original: Some(name.clone()),
                ref_columns: if kind == ConstraintKind::ForeignKey {
                    column_names(&name, true)
                } else {
                    Vec::new()
                },
                name,
                kind,
                columns: if kind == ConstraintKind::Check {
                    Vec::new()
                } else {
                    own
                },
                ref_schema: text(row, 3),
                ref_table: text(row, 4),
                check: if kind == ConstraintKind::Check {
                    check
                } else {
                    String::new()
                },
                on_delete,
                deferrable: text(row, 6) == "DEFERRABLE",
                initially_deferred: text(row, 7) == "DEFERRED",
                ..ConstraintDef::default()
            })
        })
        .collect();
    TableDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        columns,
        constraints,
        tablespace: table.map(|row| text(row, 0)).unwrap_or_default(),
        temporary: table.is_some_and(|row| text(row, 1) == "Y"),
        comment: table.map(|row| text(row, 2)).unwrap_or_default(),
        grants,
        ..TableDef::default()
    }
}

fn column(row: &Row) -> ColumnDef {
    let data_type = text(row, 1);
    let (mut length, mut precision, mut scale) = (String::new(), String::new(), String::new());
    match data_type.as_str() {
        "VARCHAR2" | "CHAR" => {
            length = text(row, 2);
            if text(row, 3) == "C" {
                length.push_str(" CHAR");
            }
        }
        "NVARCHAR2" | "NCHAR" => length = text(row, 2),
        "RAW" => length = text(row, 4),
        "NUMBER" => {
            precision = text(row, 5);
            scale = text(row, 6);
            if precision.is_empty() && scale == "0" {
                precision = "*".into();
            } else if precision.is_empty() {
                scale.clear();
            }
        }
        "FLOAT" => precision = text(row, 5),
        _ => {}
    }
    let written = text(row, 8).trim().to_owned();
    let default = if text(row, 9) == "YES" {
        format!("GENERATED {} AS IDENTITY", text(row, 11))
    } else if text(row, 10) == "YES" {
        format!("GENERATED ALWAYS AS ({written}) VIRTUAL")
    } else {
        written
    };
    ColumnDef {
        original: Some(text(row, 0)),
        name: text(row, 0),
        data_type,
        length,
        precision,
        scale,
        nullable: text(row, 7) == "Y",
        default,
        comment: text(row, 12),
        ..ColumnDef::default()
    }
}

/// The column's type with its length, or precision and scale.
fn column_type(c: &ColumnDef) -> String {
    let base = c.data_type.trim();
    match (c.length.trim(), c.precision.trim(), c.scale.trim()) {
        (length, _, _) if !length.is_empty() => format!("{base}({length})"),
        (_, precision, "") if !precision.is_empty() => format!("{base}({precision})"),
        (_, precision, scale) if !precision.is_empty() => format!("{base}({precision},{scale})"),
        _ => base.to_owned(),
    }
}

/// Whether the column's value is generated: its clause is in `default`.
fn generated(c: &ColumnDef) -> bool {
    c.default
        .trim_start()
        .to_ascii_uppercase()
        .starts_with("GENERATED")
}

fn column_sql(c: &ColumnDef, quote: Quote) -> String {
    let mut sql = format!("{} {}", ddl::name(&c.name, quote), column_type(c));
    let default = c.default.trim();
    if generated(c) {
        sql.push_str(&format!(" {default}"));
    } else if !default.is_empty() {
        sql.push_str(&format!(" DEFAULT {default}"));
    }
    if !c.nullable {
        sql.push_str(" NOT NULL");
    }
    sql
}

fn constraint_sql(c: &ConstraintDef, quote: Quote) -> String {
    let list = |names: &[String]| {
        names
            .iter()
            .map(|n| ddl::name(n, quote))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let named = if c.name.trim().is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", ddl::name(c.name.trim(), quote))
    };
    let mut sql = match c.kind {
        ConstraintKind::PrimaryKey => format!("PRIMARY KEY ({})", list(&c.columns)),
        ConstraintKind::Unique => format!("UNIQUE ({})", list(&c.columns)),
        ConstraintKind::Check => format!("CHECK ({})", c.check.trim()),
        ConstraintKind::ForeignKey => {
            let mut sql = format!(
                "FOREIGN KEY ({}) REFERENCES {}",
                list(&c.columns),
                ddl::qualified(&c.ref_schema, &c.ref_table, quote)
            );
            if !c.ref_columns.is_empty() {
                sql.push_str(&format!(" ({})", list(&c.ref_columns)));
            }
            if !c.on_delete.is_empty() && c.on_delete != "NO ACTION" {
                sql.push_str(&format!(" ON DELETE {}", c.on_delete));
            }
            sql
        }
        _ => c.definition.clone(),
    };
    if c.deferrable {
        let initially = if c.initially_deferred {
            "DEFERRED"
        } else {
            "IMMEDIATE"
        };
        sql.push_str(&format!(" DEFERRABLE INITIALLY {initially}"));
    }
    format!("{named}{sql}")
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// CREATE TABLE, then its comments; grants are the caller's.
pub fn create(def: &TableDef, quote: Quote) -> Vec<String> {
    let table = ddl::qualified(&def.schema, &def.name, quote);
    let mut elements: Vec<String> = def
        .columns
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .map(|c| column_sql(c, quote))
        .collect();
    elements.extend(def.constraints.iter().map(|c| constraint_sql(c, quote)));
    let temporary = if def.temporary {
        "GLOBAL TEMPORARY "
    } else {
        ""
    };
    let mut create = format!(
        "CREATE {temporary}TABLE {table} (\n  {}\n)",
        elements.join(",\n  ")
    );
    if !def.tablespace.trim().is_empty() && !def.temporary {
        create.push_str(&format!(
            " TABLESPACE {}",
            ddl::name(def.tablespace.trim(), quote)
        ));
    }
    let mut statements = vec![create];
    if !def.comment.trim().is_empty() {
        statements.push(format!(
            "COMMENT ON TABLE {table} IS {}",
            literal(def.comment.trim())
        ));
    }
    for c in def.columns.iter().filter(|c| !c.comment.trim().is_empty()) {
        statements.push(format!(
            "COMMENT ON COLUMN {table}.{} IS {}",
            ddl::name(&c.name, quote),
            literal(c.comment.trim())
        ));
    }
    statements
}

fn constraint_changed(old: &ConstraintDef, new: &ConstraintDef) -> bool {
    (
        old.kind,
        &old.columns,
        &old.ref_schema,
        &old.ref_table,
        &old.ref_columns,
        old.check.trim(),
        &old.on_delete,
        old.deferrable,
        old.initially_deferred,
    ) != (
        new.kind,
        &new.columns,
        &new.ref_schema,
        &new.ref_table,
        &new.ref_columns,
        new.check.trim(),
        &new.on_delete,
        new.deferrable,
        new.initially_deferred,
    )
}

/// What turns `old` into `new`; grants are the caller's.
pub fn alter(old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    let mut table = ddl::qualified(&old.schema, &old.name, quote);
    if new.name != old.name {
        statements.push(format!(
            "ALTER TABLE {table} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
        table = ddl::qualified(&old.schema, &new.name, quote);
    }
    let table = table;
    let mut alter = |action: String| statements.push(format!("ALTER TABLE {table} {action}"));
    let old_column = |c: &ColumnDef| {
        let original = c.original.as_deref()?;
        old.columns.iter().find(|o| o.name == original)
    };
    let old_constraint = |c: &ConstraintDef| {
        let original = c.original.as_deref()?;
        old.constraints.iter().find(|o| o.name == original)
    };
    let constraints: Vec<_> = new
        .constraints
        .iter()
        .map(|c| (c, old_constraint(c).filter(|o| !constraint_changed(o, c))))
        .collect();
    // Foreign keys first: the keys they rest on cannot go before them.
    let mut dropped: Vec<&ConstraintDef> = old
        .constraints
        .iter()
        .filter(|o| !constraints.iter().any(|(_, kept)| *kept == Some(*o)))
        .collect();
    dropped.sort_by_key(|o| o.kind != ConstraintKind::ForeignKey);
    for o in dropped {
        alter(format!("DROP CONSTRAINT {}", ddl::name(&o.name, quote)));
    }
    for o in &old.columns {
        if !new
            .columns
            .iter()
            .any(|c| c.original.as_ref() == Some(&o.name))
        {
            alter(format!("DROP COLUMN {}", ddl::name(&o.name, quote)));
        }
    }
    for c in new.columns.iter().filter(|c| !c.name.trim().is_empty()) {
        let Some(o) = old_column(c) else { continue };
        let column = ddl::name(&c.name, quote);
        if c.name != o.name {
            alter(format!(
                "RENAME COLUMN {} TO {column}",
                ddl::name(&o.name, quote)
            ));
        }
        // A generated column keeps what generates it.
        if generated(o) || generated(c) {
            continue;
        }
        let mut parts = Vec::new();
        if column_type(c) != column_type(o) {
            parts.push(column_type(c));
        }
        if c.default.trim() != o.default.trim() {
            let default = c.default.trim();
            parts.push(format!(
                "DEFAULT {}",
                if default.is_empty() { "NULL" } else { default }
            ));
        }
        if c.nullable != o.nullable {
            parts.push(if c.nullable { "NULL" } else { "NOT NULL" }.into());
        }
        if !parts.is_empty() {
            alter(format!("MODIFY ({column} {})", parts.join(" ")));
        }
    }
    for c in new.columns.iter().filter(|c| !c.name.trim().is_empty()) {
        if old_column(c).is_none() {
            alter(format!("ADD ({})", column_sql(c, quote)));
        }
    }
    for (c, kept) in &constraints {
        match kept {
            Some(o) if c.name != o.name && !c.name.trim().is_empty() => alter(format!(
                "RENAME CONSTRAINT {} TO {}",
                ddl::name(&o.name, quote),
                ddl::name(c.name.trim(), quote)
            )),
            Some(_) => {}
            None => alter(format!("ADD {}", constraint_sql(c, quote))),
        }
    }
    if new.tablespace.trim() != old.tablespace.trim() && !new.tablespace.trim().is_empty() {
        alter(format!(
            "MOVE TABLESPACE {} UPDATE INDEXES",
            ddl::name(new.tablespace.trim(), quote)
        ));
    }
    if new.comment.trim() != old.comment.trim() {
        statements.push(format!(
            "COMMENT ON TABLE {table} IS {}",
            literal(new.comment.trim())
        ));
    }
    for c in new.columns.iter().filter(|c| !c.name.trim().is_empty()) {
        let before = old_column(c).map_or("", |o| o.comment.trim());
        if c.comment.trim() != before {
            statements.push(format!(
                "COMMENT ON COLUMN {table}.{} IS {}",
                ddl::name(&c.name, quote),
                literal(c.comment.trim())
            ));
        }
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells
            .iter()
            .map(|c| (!c.is_empty()).then(|| c.to_string()))
            .collect()
    }

    fn stations() -> TableDef {
        let column = |cells: &[&str]| row(cells);
        def(
            "HYDRO",
            "STATIONS",
            &[
                vec![row(&["HYDRO_DATA", "N", "Gauging stations"])],
                vec![
                    column(&[
                        "STATION_ID",
                        "NUMBER",
                        "",
                        "",
                        "22",
                        "",
                        "0",
                        "N",
                        "",
                        "YES",
                        "NO",
                        "BY DEFAULT",
                        "",
                    ]),
                    column(&[
                        "CODE", "VARCHAR2", "5", "C", "20", "", "", "N", "", "NO", "NO", "",
                        "Its code",
                    ]),
                    column(&[
                        "LEVEL_CM", "NUMBER", "", "", "22", "7", "1", "Y", "0 ", "NO", "NO", "", "",
                    ]),
                    column(&[
                        "LABEL",
                        "VARCHAR2",
                        "80",
                        "B",
                        "80",
                        "",
                        "",
                        "Y",
                        "\"CODE\"||' '",
                        "NO",
                        "YES",
                        "",
                        "",
                    ]),
                ],
                vec![
                    row(&[
                        "STATIONS_PK",
                        "P",
                        "",
                        "",
                        "",
                        "",
                        "NOT DEFERRABLE",
                        "IMMEDIATE",
                    ]),
                    row(&[
                        "SYS_C001",
                        "C",
                        "\"CODE\" IS NOT NULL",
                        "",
                        "",
                        "",
                        "NOT DEFERRABLE",
                        "IMMEDIATE",
                    ]),
                    row(&[
                        "STATIONS_RIVER_FK",
                        "R",
                        "",
                        "HYDRO",
                        "RIVERS",
                        "CASCADE",
                        "NOT DEFERRABLE",
                        "IMMEDIATE",
                    ]),
                    row(&[
                        "LEVEL_CK",
                        "C",
                        "level_cm >= 0",
                        "",
                        "",
                        "",
                        "NOT DEFERRABLE",
                        "IMMEDIATE",
                    ]),
                ],
                vec![
                    row(&["LEVEL_CK", "LEVEL_CM", ""]),
                    row(&["STATIONS_PK", "STATION_ID", ""]),
                    row(&["STATIONS_RIVER_FK", "CODE", "RIVER_CODE"]),
                    row(&["SYS_C001", "CODE", ""]),
                ],
            ],
            Vec::new(),
        )
    }

    #[test]
    fn reads_a_table() {
        let def = stations();
        assert_eq!(def.columns[0].default, "GENERATED BY DEFAULT AS IDENTITY");
        assert_eq!(def.columns[0].precision, "*");
        assert_eq!(def.columns[1].length, "5 CHAR");
        assert_eq!(
            (
                def.columns[2].precision.as_str(),
                def.columns[2].scale.as_str()
            ),
            ("7", "1")
        );
        assert_eq!(def.columns[2].default, "0");
        assert_eq!(
            def.columns[3].default,
            "GENERATED ALWAYS AS (\"CODE\"||' ') VIRTUAL"
        );
        let names: Vec<&str> = def.constraints.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            ["STATIONS_PK", "STATIONS_RIVER_FK", "LEVEL_CK"],
            "NOT NULL is the column's"
        );
        assert_eq!(def.constraints[1].ref_columns, ["RIVER_CODE"]);
        assert_eq!(def.constraints[1].on_delete, "CASCADE");
        assert_eq!(def.comment, "Gauging stations");
    }

    #[test]
    fn creates_and_alters_what_changed() {
        let old = stations();
        let created = create(&old, Quote::Needed);
        assert!(
            created[0]
                .contains("STATION_ID NUMBER(*,0) GENERATED BY DEFAULT AS IDENTITY NOT NULL,"),
            "{created:?}"
        );
        assert!(
            created[0].contains("CODE VARCHAR2(5 CHAR) NOT NULL,"),
            "{created:?}"
        );
        assert!(created[0].contains("CONSTRAINT STATIONS_RIVER_FK FOREIGN KEY (CODE) REFERENCES HYDRO.RIVERS (RIVER_CODE) ON DELETE CASCADE"), "{created:?}");
        assert!(
            created[0].ends_with(") TABLESPACE HYDRO_DATA"),
            "{created:?}"
        );
        assert_eq!(
            created[1],
            "COMMENT ON TABLE HYDRO.STATIONS IS 'Gauging stations'"
        );

        let mut new = old.clone();
        new.columns[1].name = "STATION_CODE".into();
        new.columns[2].nullable = false;
        new.columns[2].default.clear();
        new.constraints[2].name = "LEVEL_POSITIVE".into();
        new.constraints[1].on_delete.clear();
        new.columns.push(ColumnDef {
            name: "NOTE".into(),
            data_type: "VARCHAR2".into(),
            length: "200".into(),
            nullable: true,
            ..ColumnDef::default()
        });
        assert_eq!(
            alter(&old, &new, Quote::Needed),
            [
                "ALTER TABLE HYDRO.STATIONS DROP CONSTRAINT STATIONS_RIVER_FK",
                "ALTER TABLE HYDRO.STATIONS RENAME COLUMN CODE TO STATION_CODE",
                "ALTER TABLE HYDRO.STATIONS MODIFY (LEVEL_CM DEFAULT NULL NOT NULL)",
                "ALTER TABLE HYDRO.STATIONS ADD (NOTE VARCHAR2(200))",
                "ALTER TABLE HYDRO.STATIONS ADD CONSTRAINT STATIONS_RIVER_FK FOREIGN KEY (CODE) REFERENCES HYDRO.RIVERS (RIVER_CODE)",
                "ALTER TABLE HYDRO.STATIONS RENAME CONSTRAINT LEVEL_CK TO LEVEL_POSITIVE",
            ]
        );
    }
}
