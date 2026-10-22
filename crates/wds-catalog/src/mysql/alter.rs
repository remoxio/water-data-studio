//! The statements of the MySQL and MariaDB Alter forms: what changed
//! between the loaded object and the edited one.

use std::collections::BTreeMap;

use super::ddl;
use super::script::{self, Extras, column_definition, constraint_clause, keywords};
use super::table::{Index, literal};
use crate::Quote;
use crate::forms::ViewDef;
use crate::index::IndexDef;
use crate::scripts::{ScriptOptions, replace_create};
use crate::table::{
    ColumnDef, ColumnGrant, ConstraintDef, ConstraintKind, Grant, Privilege, TableDef,
};

pub(super) fn options(quote: Quote) -> ScriptOptions {
    ScriptOptions {
        quote,
        qualify: true,
        indent: 4,
        drop_first: false,
        conditional_drop: false,
        grants: true,
        format_select: false,
    }
}

/// CREATE TABLE with its keys, checks, foreign keys and grants.
pub fn create_table(def: &TableDef, quote: Quote) -> Vec<String> {
    script::create(def, &options(quote), &[], Some(&Extras::default()), &[])
}

fn column_changed(old: &ColumnDef, new: &ColumnDef) -> bool {
    (
        &old.data_type,
        &old.length,
        &old.precision,
        &old.scale,
        old.nullable,
        &old.default,
        &old.options,
        &old.comment,
    ) != (
        &new.data_type,
        &new.length,
        &new.precision,
        &new.scale,
        new.nullable,
        &new.default,
        &new.options,
        &new.comment,
    )
}

/// Foreign keys and checks cannot be renamed; they are dropped and added.
fn constraint_changed(old: &ConstraintDef, new: &ConstraintDef) -> bool {
    old.kind != new.kind
        || old.columns != new.columns
        || old.ref_schema != new.ref_schema
        || old.ref_table != new.ref_table
        || old.ref_columns != new.ref_columns
        || old.check.trim() != new.check.trim()
        || old.on_delete != new.on_delete
        || old.on_update != new.on_update
        || old.definition != new.definition
        || (old.name != new.name
            && matches!(new.kind, ConstraintKind::ForeignKey | ConstraintKind::Check))
}

/// The clause dropping a constraint of `kind`.
pub(super) fn drop_clause(kind: ConstraintKind, name: &str, quote: Quote) -> String {
    let name = ddl::name(name, quote);
    match kind {
        ConstraintKind::PrimaryKey => "DROP PRIMARY KEY".to_owned(),
        ConstraintKind::ForeignKey => format!("DROP FOREIGN KEY {name}"),
        ConstraintKind::Unique => format!("DROP INDEX {name}"),
        _ => format!("DROP CONSTRAINT {name}"),
    }
}

/// In order: the rename, dropped constraints and columns, changed and added
/// columns (in their place), added constraints, the comment, the
/// tablespace and grants.
pub fn alter_table(old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
    let so = options(quote);
    let name = |name: &str| ddl::name(name, quote);
    let mut statements = Vec::new();
    let table = ddl::qualified(&new.schema, &new.name, quote);
    if (&new.schema, &new.name) != (&old.schema, &old.name) {
        statements.push(format!(
            "RENAME TABLE {} TO {table}",
            ddl::qualified(&old.schema, &old.name, quote)
        ));
    }
    let alter = |action: String| format!("ALTER TABLE {table} {action}");

    let old_column = |c: &ColumnDef| {
        let original = c.original.as_deref()?;
        old.columns.iter().find(|o| o.name == original)
    };
    let old_constraint = |c: &ConstraintDef| {
        let original = c.original.as_deref()?;
        old.constraints.iter().find(|o| o.name == original)
    };
    let kept: Vec<(&ConstraintDef, Option<&ConstraintDef>)> = new
        .constraints
        .iter()
        .map(|c| (c, old_constraint(c).filter(|o| !constraint_changed(o, c))))
        .collect();
    // Foreign keys first: the keys they rest on cannot go before them.
    let mut dropped: Vec<&ConstraintDef> = old
        .constraints
        .iter()
        .filter(|o| !kept.iter().any(|(_, k)| *k == Some(*o)))
        .collect();
    dropped.sort_by_key(|o| o.kind != ConstraintKind::ForeignKey);
    for o in dropped {
        statements.push(alter(drop_clause(o.kind, &o.name, quote)));
    }
    for o in &old.columns {
        if !new
            .columns
            .iter()
            .any(|c| c.original.as_ref() == Some(&o.name))
        {
            statements.push(alter(format!("DROP COLUMN {}", name(&o.name))));
        }
    }
    let columns: Vec<&ColumnDef> = new.columns.iter().filter(|c| !c.name.is_empty()).collect();
    for (ix, c) in columns.iter().enumerate() {
        match old_column(c) {
            None => {
                let place = match ix {
                    0 => " FIRST".to_owned(),
                    _ if ix + 1 == columns.len() => String::new(),
                    _ => format!(" AFTER {}", name(&columns[ix - 1].name)),
                };
                statements.push(alter(format!(
                    "ADD COLUMN {}{place}",
                    column_definition(c, &so)
                )));
            }
            Some(o) if column_changed(o, c) => statements.push(alter(format!(
                "CHANGE COLUMN {} {}",
                name(&o.name),
                column_definition(c, &so)
            ))),
            Some(o) if o.name != c.name => statements.push(alter(format!(
                "RENAME COLUMN {} TO {}",
                name(&o.name),
                name(&c.name)
            ))),
            Some(_) => {}
        }
    }
    for (c, kept) in &kept {
        if c.name.is_empty() && c.kind != ConstraintKind::PrimaryKey {
            continue;
        }
        match kept {
            Some(o) if o.name != c.name && c.kind == ConstraintKind::Unique => {
                statements.push(alter(format!(
                    "RENAME INDEX {} TO {}",
                    name(&o.name),
                    name(&c.name)
                )));
            }
            Some(_) => {}
            None => {
                let clause = constraint_clause(c, &new.schema, &[], &so, " ");
                let clause = clause.replace("\n ", " ");
                statements.push(alter(match c.kind {
                    ConstraintKind::PrimaryKey => format!("ADD {clause}"),
                    _ => format!("ADD CONSTRAINT {} {clause}", name(&c.name)),
                }));
            }
        }
    }
    if new.comment != old.comment {
        statements.push(alter(format!("COMMENT = {}", literal(&new.comment))));
    }
    if new.tablespace != old.tablespace {
        let tablespace = if new.tablespace.is_empty() {
            "innodb_file_per_table".to_owned()
        } else {
            name(&new.tablespace)
        };
        statements.push(alter(format!("TABLESPACE {tablespace}")));
    }
    statements.extend(alter_grants(&table, &old.grants, &new.grants));
    statements
}

/// GRANT and REVOKE turning `before` into `after` for one grantee;
/// `column` makes them column privileges.
pub(super) fn grant_changes(
    object: &str,
    grantee: &str,
    before: &BTreeMap<Privilege, bool>,
    after: &BTreeMap<Privilege, bool>,
    column: Option<&str>,
) -> Vec<String> {
    let list = |privileges: Vec<&Privilege>| match column {
        Some(column) => privileges
            .iter()
            .map(|p| format!("{} ({column})", p.keyword()))
            .collect::<Vec<_>>()
            .join(", "),
        None => keywords(privileges.into_iter()),
    };
    let mut statements = Vec::new();
    let revoked: Vec<&Privilege> = before.keys().filter(|p| !after.contains_key(p)).collect();
    if !revoked.is_empty() {
        statements.push(format!(
            "REVOKE {} ON {object} FROM {grantee}",
            list(revoked)
        ));
    }
    // The grant option is held per object, not per privilege.
    let had_option = before.values().any(|o| *o);
    let lost_option = had_option && !after.values().any(|o| *o);
    if lost_option {
        statements.push(format!("REVOKE GRANT OPTION ON {object} FROM {grantee}"));
    }
    for option in [false, true] {
        let granted: Vec<&Privilege> = after
            .iter()
            .filter(|(p, o)| **o == option && (option || !before.contains_key(*p)))
            .filter(|(p, _)| !option || before.get(*p) != Some(&true))
            .map(|(p, _)| p)
            .collect();
        if !granted.is_empty() {
            let suffix = if option { " WITH GRANT OPTION" } else { "" };
            statements.push(format!(
                "GRANT {} ON {object} TO {grantee}{suffix}",
                list(granted)
            ));
        }
    }
    statements
}

pub(super) fn alter_grants(object: &str, old: &[Grant], new: &[Grant]) -> Vec<String> {
    let none = BTreeMap::new();
    let mut statements = Vec::new();
    for grant in new.iter().filter(|g| !g.grantee.is_empty()) {
        let before = old
            .iter()
            .find(|o| o.grantee == grant.grantee)
            .map_or(&none, |o| &o.privileges);
        let grantee = ddl::account(&grant.grantee);
        statements.extend(grant_changes(
            object,
            &grantee,
            before,
            &grant.privileges,
            None,
        ));
    }
    for o in old
        .iter()
        .filter(|o| !new.iter().any(|g| g.grantee == o.grantee))
    {
        let grantee = ddl::account(&o.grantee);
        statements.extend(grant_changes(object, &grantee, &o.privileges, &none, None));
    }
    statements
}

pub fn alter_column_grants(
    schema: &str,
    table: &str,
    grantee: &str,
    old: &[ColumnGrant],
    new: &[ColumnGrant],
    quote: Quote,
) -> Vec<String> {
    let object = ddl::qualified(schema, table, quote);
    let grantee = ddl::account(grantee);
    let none = BTreeMap::new();
    let mut statements = Vec::new();
    let mut seen = Vec::new();
    let columns = new
        .iter()
        .map(|g| g.column.as_str())
        .chain(old.iter().map(|g| g.column.as_str()));
    for column in columns {
        if seen.contains(&column) {
            continue;
        }
        seen.push(column);
        let find = |grants: &[ColumnGrant]| {
            grants
                .iter()
                .find(|g| g.column == column)
                .map_or(none.clone(), |g| g.privileges.clone())
        };
        let name = ddl::name(column, quote);
        statements.extend(grant_changes(
            &object,
            &grantee,
            &find(old),
            &find(new),
            Some(&name),
        ));
    }
    statements
}

pub fn create_index(def: &IndexDef, quote: Quote) -> Vec<String> {
    let index = Index {
        def: def.clone(),
        constraint: String::new(),
    };
    vec![script::create_index(&index, &options(quote))]
}

/// A rename; a changed comment re-creates the index.
pub fn alter_index(old: &IndexDef, new: &IndexDef, quote: Quote) -> Vec<String> {
    let table = ddl::qualified(&new.schema, &new.table, quote);
    let mut statements = Vec::new();
    if new.comment != old.comment {
        statements.push(drop_index(&old.schema, &old.table, &old.name, quote));
        statements.extend(create_index(new, quote));
    } else if new.name != old.name {
        statements.push(format!(
            "ALTER TABLE {table} RENAME INDEX {} TO {}",
            ddl::name(&old.name, quote),
            ddl::name(&new.name, quote)
        ));
    }
    statements
}

pub fn drop_index(schema: &str, table: &str, name: &str, quote: Quote) -> String {
    format!(
        "DROP INDEX {} ON {}",
        ddl::name(name, quote),
        ddl::qualified(schema, table, quote)
    )
}

/// The view's CREATE runs as ALTER VIEW; a rename is RENAME TABLE.
pub fn alter_view(old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    let source = new.source.trim();
    if source != old.source.trim() {
        // The source as typed, but a plain CREATE would fail on the view there.
        let replacing = source.split_whitespace().take(3).collect::<Vec<_>>();
        let replacing = matches!(&replacing[..], [c, o, r] if c.eq_ignore_ascii_case("create")
            && o.eq_ignore_ascii_case("or") && r.eq_ignore_ascii_case("replace"));
        statements.push(if replacing {
            source.to_owned()
        } else {
            replace_create(source, "ALTER")
        });
    }
    let mut name = old.name.clone();
    if new.name != old.name {
        statements.push(format!(
            "RENAME TABLE {} TO {}",
            ddl::qualified(&old.schema, &old.name, quote),
            ddl::qualified(&old.schema, &new.name, quote)
        ));
        name = new.name.clone();
    }
    let view = ddl::qualified(&old.schema, &name, quote);
    statements.extend(alter_grants(&view, &old.grants, &new.grants));
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stations() -> TableDef {
        let column = |name: &str, data_type: &str| ColumnDef {
            original: Some(name.into()),
            name: name.into(),
            data_type: data_type.into(),
            ..Default::default()
        };
        TableDef {
            schema: "waterdata".into(),
            name: "stations".into(),
            columns: vec![
                ColumnDef {
                    default: "AUTO_INCREMENT".into(),
                    ..column("station_id", "int")
                },
                ColumnDef {
                    length: "100".into(),
                    nullable: true,
                    ..column("name", "varchar")
                },
            ],
            constraints: vec![ConstraintDef {
                original: Some("PRIMARY".into()),
                name: "PRIMARY".into(),
                kind: ConstraintKind::PrimaryKey,
                columns: vec!["station_id".into()],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn alters_tables() {
        let old = stations();
        assert!(alter_table(&old, &old, Quote::Needed).is_empty());
        let mut new = old.clone();
        new.name = "gauges".into();
        new.columns[1].name = "label".into();
        new.columns.insert(
            1,
            ColumnDef {
                name: "level".into(),
                data_type: "decimal".into(),
                precision: "7".into(),
                scale: "1".into(),
                nullable: true,
                ..Default::default()
            },
        );
        new.constraints.push(ConstraintDef {
            name: "gauges_label".into(),
            kind: ConstraintKind::Unique,
            columns: vec!["label".into()],
            ..Default::default()
        });
        new.comment = "Gauges".into();
        new.grants = vec![Grant {
            grantee: "analyst@%".into(),
            privileges: [(Privilege::Select, false)].into(),
        }];
        assert_eq!(
            alter_table(&old, &new, Quote::Needed),
            [
                "RENAME TABLE waterdata.stations TO waterdata.gauges",
                "ALTER TABLE waterdata.gauges ADD COLUMN level decimal(7, 1) NULL AFTER station_id",
                "ALTER TABLE waterdata.gauges RENAME COLUMN name TO label",
                "ALTER TABLE waterdata.gauges ADD CONSTRAINT gauges_label UNIQUE (label)",
                "ALTER TABLE waterdata.gauges COMMENT = 'Gauges'",
                "GRANT SELECT ON waterdata.gauges TO 'analyst'@'%'",
            ]
        );
    }
}
