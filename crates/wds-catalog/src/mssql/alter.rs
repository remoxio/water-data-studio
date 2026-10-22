//! The statements of SQL Server's Alter forms: what changed between the
//! loaded object and the edited one.

use std::collections::BTreeMap;

use super::ddl;
use super::script::{
    self, Extras, column_definition, constraint_clause, description, keywords, literal,
};
use super::table::Index;
use crate::Quote;
use crate::forms::{RoutineDef, ViewDef};
use crate::index::IndexDef;
use crate::scripts::ScriptOptions;
use crate::table::{ColumnDef, ColumnGrant, ConstraintDef, Grant, Privilege, TableDef};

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

/// CREATE TABLE with its constraints, filegroup, options, descriptions,
/// owner and grants.
pub fn create_table(def: &TableDef, quote: Quote) -> Vec<String> {
    script::create(def, &options(quote), Some(&Extras::default()), &[])
}

/// `sp_rename` of an object (`kind` "OBJECT"), column or index.
pub(super) fn rename(object: &str, new_name: &str, kind: Option<&str>) -> String {
    let mut sql = format!("EXEC sp_rename {}, {}", literal(object), literal(new_name));
    if let Some(kind) = kind {
        sql.push_str(&format!(", N'{kind}'"));
    }
    sql
}

/// Two-part name for `sp_rename`, always bracketed.
pub(super) fn path(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| ddl::quote_ident(part))
        .collect::<Vec<_>>()
        .join(".")
}

fn column_changed(old: &ColumnDef, new: &ColumnDef) -> bool {
    (
        &old.data_type,
        &old.length,
        &old.precision,
        &old.scale,
        old.nullable,
        &old.collation,
    ) != (
        &new.data_type,
        &new.length,
        &new.precision,
        &new.scale,
        new.nullable,
        &new.collation,
    )
}

fn constraint_changed(old: &ConstraintDef, new: &ConstraintDef) -> bool {
    old.kind != new.kind
        || old.columns != new.columns
        || old.ref_schema != new.ref_schema
        || old.ref_table != new.ref_table
        || old.ref_columns != new.ref_columns
        || old.check.trim() != new.check.trim()
        || old.on_delete != new.on_delete
        || old.on_update != new.on_update
        || old.index_type != new.index_type
        || old.definition != new.definition
}

/// In order: renames, dropped constraints and columns, changed and added
/// columns, added constraints, descriptions, owner and grants. Identity
/// and filegroups cannot be changed this way.
pub fn alter_table(old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
    let so = options(quote);
    let name = |name: &str| ddl::name(name, quote);
    let mut statements = Vec::new();
    let mut schema = old.schema.clone();
    let mut table_name = old.name.clone();
    if new.name != old.name {
        statements.push(rename(&path(&[&schema, &table_name]), &new.name, None));
        table_name = new.name.clone();
    }
    if new.schema != old.schema {
        statements.push(format!(
            "ALTER SCHEMA {} TRANSFER {}",
            name(&new.schema),
            ddl::qualified(&schema, &table_name, quote)
        ));
        schema = new.schema.clone();
    }
    let table = ddl::qualified(&schema, &table_name, quote);
    let current = TableDef {
        schema: schema.clone(),
        name: table_name.clone(),
        ..new.clone()
    };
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
    for o in &old.constraints {
        if !kept.iter().any(|(_, k)| *k == Some(o)) {
            statements.push(alter(format!("DROP CONSTRAINT {}", name(&o.name))));
        }
    }
    // Defaults go before their columns change or go.
    for o in &old.columns {
        if o.default_name.is_empty() {
            continue;
        }
        let gone = match new
            .columns
            .iter()
            .find(|c| c.original.as_ref() == Some(&o.name))
        {
            None => true,
            Some(c) => c.default != o.default || column_changed(o, c),
        };
        if gone {
            statements.push(alter(format!("DROP CONSTRAINT {}", name(&o.default_name))));
        }
    }
    for o in &old.columns {
        let new_column = new
            .columns
            .iter()
            .find(|c| c.original.as_ref() == Some(&o.name));
        let computed_changed =
            new_column.is_some_and(|c| o.default.starts_with("AS ") && c.default != o.default);
        if new_column.is_none() || computed_changed {
            statements.push(alter(format!("DROP COLUMN {}", name(&o.name))));
        }
    }
    for c in new.columns.iter().filter(|c| !c.name.is_empty()) {
        let Some(o) = old_column(c) else {
            statements.push(alter(format!(
                "ADD {}",
                column_definition(&current, c, &so)
            )));
            continue;
        };
        if o.default.starts_with("AS ") && c.default != o.default {
            statements.push(alter(format!(
                "ADD {}",
                column_definition(&current, c, &so)
            )));
            continue;
        }
        if c.name != o.name {
            statements.push(rename(
                &path(&[&schema, &table_name, &o.name]),
                &c.name,
                Some("COLUMN"),
            ));
        }
        if column_changed(o, c) && !c.default.starts_with("AS ") {
            let nullable = if c.nullable { "NULL" } else { "NOT NULL" };
            // Without COLLATE the column would take the database's.
            let collation = match c.collation.as_str() {
                "" => String::new(),
                collation => format!(" COLLATE {collation}"),
            };
            statements.push(alter(format!(
                "ALTER COLUMN {} {}{collation} {nullable}",
                name(&c.name),
                script::data_type(c, &so)
            )));
        }
        // An IDENTITY is made with its column; only its replication can change.
        let replication = |c: &ColumnDef| c.identity.as_ref().map(|i| i.not_for_replication);
        if let (Some(before), Some(after)) = (replication(o), replication(c))
            && before != after
        {
            let verb = if after { "ADD" } else { "DROP" };
            statements.push(alter(format!(
                "ALTER COLUMN {} {verb} NOT FOR REPLICATION",
                name(&c.name)
            )));
        }
        if o.row_guid != c.row_guid {
            let verb = if c.row_guid { "ADD" } else { "DROP" };
            statements.push(alter(format!(
                "ALTER COLUMN {} {verb} ROWGUIDCOL",
                name(&c.name)
            )));
        }
        let default_changed = c.default != o.default || column_changed(o, c);
        if default_changed && !c.default.is_empty() && !script::is_clause(&c.default) {
            let constraint = if c.default_name.is_empty() {
                String::new()
            } else {
                format!("CONSTRAINT {} ", name(&c.default_name))
            };
            statements.push(alter(format!(
                "ADD {constraint}DEFAULT {} FOR {}",
                c.default,
                name(&c.name)
            )));
        }
    }
    for (c, kept) in &kept {
        if c.name.is_empty() {
            continue;
        }
        match (kept, old_constraint(c)) {
            (Some(o), _) if o.name != c.name => {
                statements.push(rename(&path(&[&schema, &o.name]), &c.name, Some("OBJECT")));
            }
            (Some(_), _) => {}
            (None, _) => statements.push(alter(format!(
                "ADD CONSTRAINT {} {}",
                name(&c.name),
                constraint_clause(&current, c, &so)
            ))),
        }
    }

    let object = (schema.as_str(), "TABLE", table_name.as_str());
    statements.extend(description_change(object, None, &old.comment, &new.comment));
    for c in new.columns.iter().filter(|c| !c.name.is_empty()) {
        let before = old_column(c).map_or("", |o| o.comment.as_str());
        let level2 = Some(("COLUMN", c.name.as_str()));
        statements.extend(description_change(object, level2, before, &c.comment));
        let old_default = old_column(c).map_or("", |o| o.bound_default.as_str());
        if old_default != c.bound_default {
            if !old_default.is_empty() {
                statements.push(script::unbind_default(&schema, &table_name, &c.name));
            }
            if !c.bound_default.is_empty() {
                statements.push(script::bind_default(&schema, &table_name, c, quote));
            }
        }
        let old_rule = old_column(c).map_or("", |o| o.rule.as_str());
        if old_rule != c.rule {
            if !old_rule.is_empty() {
                statements.push(script::unbind_rule(&schema, &table_name, &c.name));
            }
            if !c.rule.is_empty() {
                statements.push(script::bind_rule(&schema, &table_name, c, quote));
            }
        }
        let before = old_column(c).map_or(&[][..], |o| o.extended_properties.as_slice());
        statements.extend(property_changes(
            object,
            level2,
            before,
            &c.extended_properties,
        ));
    }
    for (c, kept) in &kept {
        let before = kept.map_or("", |o| o.comment.as_str());
        let level2 = Some(("CONSTRAINT", c.name.as_str()));
        statements.extend(description_change(object, level2, before, &c.comment));
    }
    if new.owner != old.owner {
        let owner = if new.owner.is_empty() {
            "SCHEMA OWNER".to_owned()
        } else {
            name(&new.owner)
        };
        statements.push(format!("ALTER AUTHORIZATION ON OBJECT::{table} TO {owner}"));
    }
    statements.extend(alter_grants(&table, &old.grants, &new.grants, quote));
    statements
}

/// Adds, updates or drops a description.
/// The extended properties `before` become `after`, matched by name.
pub fn property_changes(
    object: (&str, &str, &str),
    level2: Option<(&str, &str)>,
    before: &[(String, String)],
    after: &[(String, String)],
) -> Vec<String> {
    let value_of = |list: &[(String, String)], name: &str| {
        list.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
    };
    let property = |action, name: &str, value: Option<&str>| {
        script::extended_property(action, name, object, level2, value, "    ")
    };
    let mut statements: Vec<String> = before
        .iter()
        .filter(|(name, _)| value_of(after, name).is_none())
        .map(|(name, _)| property("drop", name, None))
        .collect();
    for (name, value) in after {
        match value_of(before, name) {
            None => statements.push(property("add", name, Some(value))),
            Some(old) if old != *value => statements.push(property("update", name, Some(value))),
            Some(_) => {}
        }
    }
    statements
}

fn description_change(
    object: (&str, &str, &str),
    level2: Option<(&str, &str)>,
    before: &str,
    after: &str,
) -> Option<String> {
    match (before.is_empty(), after.is_empty()) {
        _ if before == after => None,
        (true, _) => Some(description("add", object, level2, Some(after), "    ")),
        (false, true) => Some(description("drop", object, level2, None, "    ")),
        (false, false) => Some(description("update", object, level2, Some(after), "    ")),
    }
}

/// GRANT and REVOKE turning `before` into `after` for one grantee;
/// `object` may name columns, as `SELECT(level)` does.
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
            .map(|p| format!("{}({column})", p.keyword()))
            .collect::<Vec<_>>()
            .join(", "),
        None => keywords(privileges.into_iter()),
    };
    let mut statements = Vec::new();
    let revoked: Vec<&Privilege> = before.keys().filter(|p| !after.contains_key(p)).collect();
    if !revoked.is_empty() {
        let cascade = if revoked.iter().any(|p| before[*p]) {
            " CASCADE"
        } else {
            ""
        };
        statements.push(format!(
            "REVOKE {} ON {object} FROM {grantee}{cascade}",
            list(revoked)
        ));
    }
    let lost_option: Vec<&Privilege> = after
        .iter()
        .filter(|(p, option)| !**option && before.get(*p) == Some(&true))
        .map(|(p, _)| p)
        .collect();
    if !lost_option.is_empty() {
        statements.push(format!(
            "REVOKE GRANT OPTION FOR {} ON {object} FROM {grantee} CASCADE",
            list(lost_option)
        ));
    }
    for option in [false, true] {
        let granted: Vec<&Privilege> = after
            .iter()
            .filter(|(p, o)| **o == option && before.get(*p).is_none_or(|b| !*b && option))
            .filter(|(p, _)| option || !before.contains_key(*p))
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

pub(super) fn alter_grants(
    object: &str,
    old: &[Grant],
    new: &[Grant],
    quote: Quote,
) -> Vec<String> {
    let none = BTreeMap::new();
    let mut statements = Vec::new();
    for grant in new.iter().filter(|g| !g.grantee.is_empty()) {
        let before = old
            .iter()
            .find(|o| o.grantee == grant.grantee)
            .map_or(&none, |o| &o.privileges);
        let grantee = ddl::name(&grant.grantee, quote);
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
        let grantee = ddl::name(&o.grantee, quote);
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
    let grantee = ddl::name(grantee, quote);
    let none = BTreeMap::new();
    let mut statements = Vec::new();
    let columns = new
        .iter()
        .map(|g| g.column.as_str())
        .chain(old.iter().map(|g| g.column.as_str()));
    let mut seen = Vec::new();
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

/// CREATE INDEX with its filegroup and description.
pub fn create_index(def: &IndexDef, quote: Quote) -> Vec<String> {
    let index = Index {
        def: def.clone(),
        ..Default::default()
    };
    script::create_index(&index, &options(quote), true)
}

/// A rename, a move to another filegroup (re-created with DROP_EXISTING)
/// and the description.
pub fn alter_index(
    old: &IndexDef,
    new: &IndexDef,
    default_filegroup: &str,
    quote: Quote,
) -> Vec<String> {
    let mut statements = Vec::new();
    if new.name != old.name {
        statements.push(rename(
            &path(&[&old.schema, &old.table, &old.name]),
            &new.name,
            Some("INDEX"),
        ));
    }
    let filegroup = |def: &IndexDef| {
        if def.tablespace.is_empty() {
            default_filegroup.to_owned()
        } else {
            def.tablespace.clone()
        }
    };
    if filegroup(new) != filegroup(old) {
        let mut moved = new.clone();
        moved.tablespace = filegroup(new);
        moved.comment.clear();
        let mut create = create_index(&moved, quote);
        if let Some(sql) = create.last_mut() {
            sql.push_str("\n    WITH (DROP_EXISTING = ON)");
        }
        statements.extend(create);
    }
    let object = (new.schema.as_str(), "TABLE", new.table.as_str());
    let level2 = Some(("INDEX", new.name.as_str()));
    statements.extend(description_change(
        object,
        level2,
        &old.comment,
        &new.comment,
    ));
    statements
}

pub fn drop_index(schema: &str, table: &str, name: &str, quote: Quote) -> String {
    format!(
        "DROP INDEX {} ON {}",
        ddl::name(name, quote),
        ddl::qualified(schema, table, quote)
    )
}

/// The view's CREATE as written; Alter runs it as ALTER VIEW.
/// ALTER as edited, then a rename and the grants.
pub fn alter_routine(old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    if new.source.trim() != old.source.trim() {
        statements.push(script::replace_create(new.source.trim(), "ALTER"));
    }
    let mut name = old.name.clone();
    if new.name != old.name {
        statements.push(rename(&path(&[&old.schema, &old.name]), &new.name, None));
        name = new.name.clone();
    }
    let routine = ddl::qualified(&old.schema, &name, quote);
    statements.extend(alter_grants(&routine, &old.grants, &new.grants, quote));
    statements
}

pub fn alter_view(old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    if new.source.trim() != old.source.trim() {
        statements.push(script::replace_create(new.source.trim(), "ALTER"));
    }
    let mut name = old.name.clone();
    if new.name != old.name {
        statements.push(rename(&path(&[&old.schema, &old.name]), &new.name, None));
        name = new.name.clone();
    }
    let object = (old.schema.as_str(), "VIEW", name.as_str());
    statements.extend(description_change(object, None, &old.comment, &new.comment));
    let view = ddl::qualified(&old.schema, &name, quote);
    statements.extend(alter_grants(&view, &old.grants, &new.grants, quote));
    statements
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::ConstraintKind;

    fn stations() -> TableDef {
        let column = |name: &str, data_type: &str| ColumnDef {
            original: Some(name.into()),
            name: name.into(),
            data_type: data_type.into(),
            ..Default::default()
        };
        TableDef {
            schema: "hydro".into(),
            name: "stations".into(),
            columns: vec![
                column("station_id", "int"),
                ColumnDef {
                    length: "100".into(),
                    default: "N'?'".into(),
                    default_name: "stations_name_default".into(),
                    nullable: true,
                    ..column("name", "nvarchar")
                },
            ],
            constraints: vec![ConstraintDef {
                original: Some("stations_pk".into()),
                name: "stations_pk".into(),
                kind: ConstraintKind::PrimaryKey,
                columns: vec!["station_id".into()],
                index_type: "CLUSTERED".into(),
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
        new.columns[1].length = "120".into();
        new.columns.push(ColumnDef {
            name: "level".into(),
            data_type: "decimal".into(),
            precision: "7".into(),
            scale: "1".into(),
            nullable: true,
            ..Default::default()
        });
        new.constraints[0].name = "gauges_pk".into();
        new.comment = "Gauges".into();
        new.grants = vec![Grant {
            grantee: "analyst".into(),
            privileges: [(Privilege::Select, false), (Privilege::Update, true)].into(),
        }];
        assert_eq!(
            alter_table(&old, &new, Quote::Needed),
            [
                "EXEC sp_rename N'[hydro].[stations]', N'gauges'",
                "ALTER TABLE hydro.gauges DROP CONSTRAINT stations_name_default",
                "EXEC sp_rename N'[hydro].[gauges].[name]', N'label', N'COLUMN'",
                "ALTER TABLE hydro.gauges ALTER COLUMN label nvarchar(120) NULL",
                "ALTER TABLE hydro.gauges ADD CONSTRAINT stations_name_default DEFAULT N'?' FOR label",
                "ALTER TABLE hydro.gauges ADD level decimal(7, 1) NULL",
                "EXEC sp_rename N'[hydro].[stations_pk]', N'gauges_pk', N'OBJECT'",
                "EXEC sys.sp_addextendedproperty @name = N'MS_Description', @value = N'Gauges',\n    \
                 @level0type = N'SCHEMA', @level0name = N'hydro',\n    \
                 @level1type = N'TABLE', @level1name = N'gauges'",
                "GRANT SELECT ON hydro.gauges TO analyst",
                "GRANT UPDATE ON hydro.gauges TO analyst WITH GRANT OPTION",
            ]
        );
    }

    #[test]
    fn grant_changes_revoke_with_cascade() {
        let before: BTreeMap<Privilege, bool> =
            [(Privilege::Select, true), (Privilege::Insert, false)].into();
        let after: BTreeMap<Privilege, bool> = [(Privilege::Select, false)].into();
        assert_eq!(
            grant_changes("hydro.t", "analyst", &before, &after, None),
            [
                "REVOKE INSERT ON hydro.t FROM analyst",
                "REVOKE GRANT OPTION FOR SELECT ON hydro.t FROM analyst CASCADE",
            ]
        );
    }
}
