//! Scripts of MySQL and MariaDB tables, views, indexes and constraints,
//! laid out like PostgreSQL's. Values to fill in are written `<column>`.

use std::collections::BTreeMap;

use super::ddl;
use super::table::{Index, literal};
use crate::index::IndexColumn;
use crate::scripts::{ColumnPrivilege, ScriptOptions, by_column};
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, Privilege, TableDef};

/// What CREATE (Full) adds.
#[derive(Default)]
pub struct Extras {
    /// (name, timing, event, statement) of the table's triggers.
    pub triggers: Vec<[String; 4]>,
}

struct Script<'a> {
    def: &'a TableDef,
    o: &'a ScriptOptions,
    /// The table or view, as scripts name it.
    table: String,
    indent: String,
}

impl<'a> Script<'a> {
    fn new(def: &'a TableDef, o: &'a ScriptOptions) -> Self {
        Self {
            def,
            o,
            table: table_name(&def.schema, &def.name, o),
            indent: " ".repeat(o.indent),
        }
    }

    fn name(&self, name: &str) -> String {
        ddl::name(name, self.o.quote)
    }

    fn columns(&self) -> impl Iterator<Item = &'a ColumnDef> + use<'a> {
        self.def.columns.iter()
    }

    /// Columns a value can be given for: not generated.
    fn writable(&self) -> Vec<&'a ColumnDef> {
        self.columns()
            .filter(|c| !c.default.starts_with("GENERATED "))
            .collect()
    }

    fn key(&self) -> Vec<String> {
        self.def
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::PrimaryKey)
            .map(|c| c.columns.clone())
            .unwrap_or_default()
    }

    fn condition(&self) -> String {
        let key = self.key();
        if key.is_empty() {
            return "WHERE <condition>".into();
        }
        let terms: Vec<String> = key
            .iter()
            .map(|column| format!("{} = <{column}>", self.name(column)))
            .collect();
        format!("WHERE {}", terms.join(" AND "))
    }

    fn alter(&self, clause: String) -> String {
        format!("ALTER TABLE {}\n{}{clause}", self.table, self.indent)
    }
}

/// `database.name` when the options qualify names.
pub(super) fn table_name(schema: &str, name: &str, o: &ScriptOptions) -> String {
    let schema = if o.qualify { schema } else { "" };
    ddl::qualified(schema, name, o.quote)
}

/// A column as CREATE TABLE writes it, after its name.
pub(super) fn column(column: &ColumnDef) -> String {
    let mut sql = data_type(column);
    let generated = column.default.starts_with("GENERATED ");
    if generated {
        sql.push(' ');
        sql.push_str(&column.default);
    }
    // MariaDB takes no NULL after a generated column.
    match (column.nullable, generated) {
        (true, true) => {}
        (true, false) => sql.push_str(" NULL"),
        (false, _) => sql.push_str(" NOT NULL"),
    }
    if column.default == "AUTO_INCREMENT" {
        sql.push_str(" AUTO_INCREMENT");
    } else if !column.default.is_empty() && !generated {
        sql.push_str(&format!(" DEFAULT {}", column.default));
    }
    if !column.options.is_empty() {
        sql.push(' ');
        sql.push_str(&column.options);
    }
    if !column.comment.is_empty() {
        sql.push_str(&format!(" COMMENT {}", literal(&column.comment)));
    }
    sql
}

/// A column with its name.
pub(super) fn column_definition(column: &ColumnDef, o: &ScriptOptions) -> String {
    format!(
        "{} {}",
        ddl::name(&column.name, o.quote),
        self::column(column)
    )
}

/// A type with its length, precision or scale before its modifiers:
/// "decimal unsigned" with 7, 1 is `decimal(7, 1) unsigned`.
pub(super) fn data_type(column: &ColumnDef) -> String {
    let args = if !column.length.is_empty() {
        column.length.clone()
    } else if !column.scale.is_empty() {
        format!("{}, {}", column.precision, column.scale)
    } else {
        column.precision.clone()
    };
    if args.is_empty() {
        return column.data_type.clone();
    }
    match column.data_type.split_once(' ') {
        Some((base, modifiers)) => format!("{base}({args}) {modifiers}"),
        None => format!("{}({args})", column.data_type),
    }
}

/// The key parts of an index or key, as written in its column list.
fn key_parts(columns: &[IndexColumn], o: &ScriptOptions) -> String {
    columns
        .iter()
        .map(|c| {
            let name = if c.expression {
                c.name.clone()
            } else {
                ddl::name(&c.name, o.quote)
            };
            if c.descending {
                format!("{name} DESC")
            } else {
                name
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The key parts of a constraint: its index's when known, which keep
/// prefixes, expressions and order.
fn constraint_parts(c: &ConstraintDef, indexes: &[Index], o: &ScriptOptions) -> String {
    match indexes.iter().find(|i| i.def.name == c.name) {
        Some(index) => key_parts(&index.def.columns, o),
        None => names(&c.columns, o),
    }
}

fn names(names: &[String], o: &ScriptOptions) -> String {
    names
        .iter()
        .map(|name| ddl::name(name, o.quote))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The clause of a constraint after ADD [CONSTRAINT name], of a table in
/// `schema`. A referenced table names its database when it is another one.
pub(super) fn constraint_clause(
    c: &ConstraintDef,
    schema: &str,
    indexes: &[Index],
    o: &ScriptOptions,
    indent: &str,
) -> String {
    match c.kind {
        ConstraintKind::PrimaryKey => {
            format!(
                "PRIMARY KEY ({}){}",
                constraint_parts(c, indexes, o),
                index_options(c, indexes)
            )
        }
        ConstraintKind::Unique => {
            format!(
                "UNIQUE ({}){}",
                constraint_parts(c, indexes, o),
                index_options(c, indexes)
            )
        }
        ConstraintKind::ForeignKey => {
            let mut sql = format!(
                "FOREIGN KEY ({})\n{indent}REFERENCES {}({})",
                names(&c.columns, o),
                table_name(
                    &c.ref_schema,
                    &c.ref_table,
                    &ScriptOptions {
                        qualify: o.qualify || c.ref_schema != schema,
                        ..o.clone()
                    }
                ),
                names(&c.ref_columns, o)
            );
            if !c.on_delete.is_empty() {
                sql.push_str(&format!("\n{indent}ON DELETE {}", c.on_delete));
            }
            if !c.on_update.is_empty() {
                sql.push_str(&format!("\n{indent}ON UPDATE {}", c.on_update));
            }
            sql
        }
        ConstraintKind::Check => {
            let mut sql = format!("CHECK ({})", c.check);
            if !c.definition.is_empty() {
                sql.push(' ');
                sql.push_str(&c.definition);
            }
            sql
        }
        ConstraintKind::Exclusion | ConstraintKind::Connection => c.definition.clone(),
    }
}

/// A key's COMMENT and visibility, from its index.
fn index_options(c: &ConstraintDef, indexes: &[Index]) -> String {
    let Some(index) = indexes.iter().find(|i| i.def.name == c.name) else {
        return String::new();
    };
    let mut options = String::new();
    if !index.def.comment.is_empty() {
        options.push_str(&format!(" COMMENT {}", literal(&index.def.comment)));
    }
    if !index.def.definition.is_empty() {
        options.push(' ');
        options.push_str(&index.def.definition);
    }
    options
}

/// ALTER TABLE … ADD CONSTRAINT; a primary key has no name of its own.
fn add_constraint(s: &Script, c: &ConstraintDef, indexes: &[Index]) -> String {
    let clause = constraint_clause(c, &s.def.schema, indexes, s.o, &s.indent);
    if c.kind == ConstraintKind::PrimaryKey {
        s.alter(format!("ADD {clause}"))
    } else {
        s.alter(format!(
            "ADD CONSTRAINT {}\n{}{clause}",
            s.name(&c.name),
            s.indent
        ))
    }
}

pub fn select_all(def: &TableDef, o: &ScriptOptions) -> String {
    format!("SELECT *\nFROM {}", Script::new(def, o).table)
}

pub fn select(def: &TableDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    let columns: Vec<String> = s.columns().map(|c| s.name(&c.name)).collect();
    if o.format_select {
        let separator = format!(",\n{}", s.indent);
        format!(
            "SELECT\n{}{}\nFROM {}",
            s.indent,
            columns.join(&separator),
            s.table
        )
    } else {
        format!("SELECT {}\nFROM {}", columns.join(", "), s.table)
    }
}

pub fn insert(def: &TableDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    let columns = s.writable();
    let names: Vec<String> = columns.iter().map(|c| s.name(&c.name)).collect();
    let values: Vec<String> = columns.iter().map(|c| format!("<{}>", c.name)).collect();
    format!(
        "INSERT INTO {}({})\n{}VALUES({})",
        s.table,
        names.join(", "),
        s.indent,
        values.join(", ")
    )
}

pub fn update(def: &TableDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    let key = s.key();
    let set: Vec<String> = s
        .writable()
        .into_iter()
        .filter(|c| !key.contains(&c.name))
        .map(|c| format!("{} = <{}>", s.name(&c.name), c.name))
        .collect();
    let separator = format!(",\n{}", s.indent);
    format!(
        "UPDATE {}\nSET {}\n{}",
        s.table,
        set.join(&separator),
        s.condition()
    )
}

pub fn delete(def: &TableDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    format!("DELETE FROM {}\n{}", s.table, s.condition())
}

/// A template to add a column, after a blank line.
pub fn alter(def: &TableDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    format!(
        "\nALTER TABLE {}\n{}ADD COLUMN <COLUMN_NAME> <DATATYPE>",
        s.table, s.indent
    )
}

pub fn drop(def: &TableDef, o: &ScriptOptions) -> String {
    drop_object("TABLE", def, o)
}

pub fn drop_view(def: &TableDef, o: &ScriptOptions) -> String {
    drop_object("VIEW", def, o)
}

fn drop_object(kind: &str, def: &TableDef, o: &ScriptOptions) -> String {
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    format!("DROP {kind} {exists}{}", Script::new(def, o).table)
}

/// MySQL 4.x's CREATE TABLE as the server shows it, named as the options
/// say.
pub fn create_as_shown(def: &TableDef, o: &ScriptOptions, shown: &str) -> Vec<String> {
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop(def, o));
    }
    let head = format!("CREATE TABLE `{}`", def.name.replace('`', "``"));
    statements.push(match shown.strip_prefix(&head) {
        Some(rest) => format!("CREATE TABLE {}{rest}", Script::new(def, o).table),
        None => shown.to_owned(),
    });
    statements
}

/// CREATE TABLE with its primary key and options, then its unique keys and
/// checks, the other indexes (`full`), the foreign keys, the triggers
/// (`full`) and the GRANTs (`full`, or when the options ask). Indexes come
/// before foreign keys, which would otherwise add their own.
pub fn create(
    def: &TableDef,
    o: &ScriptOptions,
    indexes: &[Index],
    full: Option<&Extras>,
    privileges: &[ColumnPrivilege],
) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop(def, o));
    }
    let width = s
        .columns()
        .map(|c| s.name(&c.name).len())
        .max()
        .unwrap_or(0);
    let mut elements: Vec<String> = s
        .columns()
        .map(|c| format!("{}{:width$}    {}", s.indent, s.name(&c.name), column(c)))
        .collect();
    elements.extend(def.elements.iter().map(|e| format!("{}{e}", s.indent)));
    for c in def
        .constraints
        .iter()
        .filter(|c| c.kind == ConstraintKind::PrimaryKey)
    {
        let clause = constraint_clause(c, &def.schema, indexes, o, &s.indent);
        elements.push(format!("{}{clause}", s.indent));
    }
    let temporary = if def.temporary { "TEMPORARY " } else { "" };
    let mut create = format!(
        "CREATE {temporary}TABLE {} (\n{}\n)",
        s.table,
        elements.join(",\n")
    );
    let mut options = Vec::new();
    // MariaDB alters no system-versioned table: versioning comes last.
    let versioning = " WITH SYSTEM VERSIONING";
    let versioned = format!(" {}", def.storage_parameters).contains(versioning);
    let table_options = format!(" {}", def.storage_parameters).replace(versioning, "");
    if !table_options.trim().is_empty() {
        options.push(table_options.trim().to_owned());
    }
    if !def.tablespace.is_empty() {
        options.push(format!("TABLESPACE {}", s.name(&def.tablespace)));
    }
    if !def.comment.is_empty() {
        options.push(format!("COMMENT={}", literal(&def.comment)));
    }
    if !options.is_empty() {
        create.push(' ');
        create.push_str(&options.join(" "));
    }
    if !def.suffix.is_empty() {
        create.push('\n');
        create.push_str(&def.suffix);
    }
    statements.push(create);
    let others = |kind: ConstraintKind| def.constraints.iter().filter(move |c| c.kind == kind);
    for c in others(ConstraintKind::Unique).chain(others(ConstraintKind::Check)) {
        statements.push(add_constraint(&s, c, indexes));
    }
    if full.is_some() {
        for index in indexes.iter().filter(|i| i.constraint.is_empty()) {
            statements.push(create_index(index, o));
        }
    }
    for c in others(ConstraintKind::ForeignKey) {
        statements.push(add_constraint(&s, c, indexes));
    }
    if versioned {
        statements.push(s.alter("ADD SYSTEM VERSIONING".into()));
    }
    if let Some(extras) = full {
        // A trigger lives in its table's database.
        for [name, timing, event, statement] in &extras.triggers {
            statements.push(format!(
                "CREATE TRIGGER {} {timing} {event} ON {}\nFOR EACH ROW\n{}",
                table_name(&def.schema, name, o),
                s.table,
                statement.trim()
            ));
        }
    }
    if o.grants || full.is_some() {
        statements.extend(grant(def, o, privileges));
    }
    if full.is_none() {
        statements[0].insert(0, '\n');
    }
    statements
}

/// CREATE [OR REPLACE] VIEW or ALTER VIEW from the view's query; then the
/// GRANTs when the options ask.
pub fn create_view(
    def: &TableDef,
    view: &ViewSource,
    verb: &str,
    o: &ScriptOptions,
    privileges: &[ColumnPrivilege],
) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    if o.drop_first && verb == "CREATE" {
        statements.push(drop_view(def, o));
    }
    statements.push(view_statement(verb, &s.table, view));
    if o.grants && verb != "ALTER" {
        statements.extend(grant(def, o, privileges));
    }
    statements
}

/// A view's query as the server keeps it, with its options.
#[derive(Debug, Clone, Default)]
pub struct ViewSource {
    pub query: String,
    /// CASCADED or LOCAL; NONE for none.
    pub check_option: String,
    /// DEFINER or INVOKER.
    pub security: String,
}

pub(super) fn view_statement(verb: &str, view: &str, source: &ViewSource) -> String {
    let security = if source.security == "INVOKER" {
        "SQL SECURITY INVOKER "
    } else {
        ""
    };
    let mut sql = format!("{verb} {security}VIEW {view} AS\n{}", source.query.trim());
    if !source.check_option.is_empty() && source.check_option != "NONE" {
        sql.push_str(&format!("\nWITH {} CHECK OPTION", source.check_option));
    }
    sql
}

/// A GRANT per column and grantee, with grant option apart; then what is
/// granted on the whole table or view.
pub fn grant(def: &TableDef, o: &ScriptOptions, privileges: &[ColumnPrivilege]) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    for (column, to, map) in by_column(privileges) {
        let to = ddl::account(to);
        for option in [false, true] {
            let list = column_privileges(
                &s,
                column,
                map.iter().filter(|&(_, &g)| g == option).map(|(p, _)| p),
            );
            if !list.is_empty() {
                let suffix = if option { " WITH GRANT OPTION" } else { "" };
                statements.push(format!("GRANT {list} ON {} TO {to}{suffix}", s.table));
            }
        }
    }
    for g in &def.grants {
        statements.extend(grants(&s.table, &ddl::account(&g.grantee), &g.privileges));
    }
    statements
}

/// A REVOKE per column and grantee, then of what is granted on the whole
/// table or view, grant options included.
pub fn revoke(def: &TableDef, o: &ScriptOptions, privileges: &[ColumnPrivilege]) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements: Vec<String> = by_column(privileges)
        .into_iter()
        .map(|(column, from, map)| {
            format!(
                "REVOKE {} ON {} FROM {}",
                column_privileges(&s, column, map.keys()),
                s.table,
                ddl::account(from)
            )
        })
        .collect();
    for g in &def.grants {
        let mut list = keywords(g.privileges.keys());
        if g.privileges.values().any(|g| *g) {
            list.push_str(", GRANT OPTION");
        }
        statements.push(format!(
            "REVOKE {list} ON {} FROM {}",
            s.table,
            ddl::account(&g.grantee)
        ));
    }
    statements
}

/// GRANTs of `privileges` on `object`: those with grant option apart.
pub(super) fn grants(
    object: &str,
    to: &str,
    privileges: &BTreeMap<Privilege, bool>,
) -> Vec<String> {
    [false, true]
        .into_iter()
        .filter_map(|option| {
            let list = keywords(
                privileges
                    .iter()
                    .filter(|&(_, &g)| g == option)
                    .map(|(p, _)| p),
            );
            let suffix = if option { " WITH GRANT OPTION" } else { "" };
            (!list.is_empty()).then(|| format!("GRANT {list} ON {object} TO {to}{suffix}"))
        })
        .collect()
}

pub(super) fn keywords<'p>(privileges: impl Iterator<Item = &'p Privilege>) -> String {
    privileges
        .map(|p| p.keyword())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `SELECT (level), INSERT (level)`.
fn column_privileges<'p>(
    s: &Script,
    column: &str,
    privileges: impl Iterator<Item = &'p Privilege>,
) -> String {
    let column = s.name(column);
    privileges
        .map(|p| format!("{} ({column})", p.keyword()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// CREATE [UNIQUE | FULLTEXT | SPATIAL | VECTOR] INDEX, or the key it is.
pub fn create_index(index: &Index, o: &ScriptOptions) -> String {
    let def = &index.def;
    let table = table_name(&def.schema, &def.table, o);
    let indent = " ".repeat(o.indent);
    let parts = key_parts(&def.columns, o);
    let name = ddl::name(&def.name, o.quote);
    let mut options = String::new();
    if !def.comment.is_empty() {
        options.push_str(&format!(" COMMENT {}", literal(&def.comment)));
    }
    if !def.definition.is_empty() {
        options.push(' ');
        options.push_str(&def.definition);
    }
    match index.constraint.as_str() {
        "PRIMARY KEY" => {
            return format!("ALTER TABLE {table}\n{indent}ADD PRIMARY KEY ({parts}){options}");
        }
        "UNIQUE" => {
            return format!(
                "ALTER TABLE {table}\n{indent}ADD CONSTRAINT {name}\n{indent}UNIQUE ({parts}){options}"
            );
        }
        _ => {}
    }
    let kind = match def.method.as_str() {
        "FULLTEXT" | "SPATIAL" | "VECTOR" => format!("{} ", def.method),
        _ if def.unique => "UNIQUE ".to_owned(),
        _ => String::new(),
    };
    let using = if def.method == "HASH" {
        " USING HASH"
    } else {
        ""
    };
    format!("CREATE {kind}INDEX {name}\n{indent}ON {table}({parts}){using}{options}")
}

/// One ALTER TABLE that drops the index and adds it back.
pub fn alter_index(index: &Index, o: &ScriptOptions) -> String {
    let def = &index.def;
    let table = table_name(&def.schema, &def.table, o);
    let indent = " ".repeat(o.indent);
    let parts = key_parts(&def.columns, o);
    let name = ddl::name(&def.name, o.quote);
    let mut options = String::new();
    if !def.comment.is_empty() {
        options.push_str(&format!(" COMMENT {}", literal(&def.comment)));
    }
    if !def.definition.is_empty() {
        options.push(' ');
        options.push_str(&def.definition);
    }
    let (drop, add) = match index.constraint.as_str() {
        "PRIMARY KEY" => (
            "DROP PRIMARY KEY".to_owned(),
            format!("ADD PRIMARY KEY ({parts})"),
        ),
        "UNIQUE" => (
            format!("DROP INDEX {name}"),
            format!("ADD CONSTRAINT {name} UNIQUE ({parts})"),
        ),
        _ => {
            let kind = match def.method.as_str() {
                "FULLTEXT" | "SPATIAL" | "VECTOR" => format!("{} ", def.method),
                _ if def.unique => "UNIQUE ".to_owned(),
                _ => String::new(),
            };
            let using = if def.method == "HASH" {
                " USING HASH"
            } else {
                ""
            };
            (
                format!("DROP INDEX {name}"),
                format!("ADD {kind}INDEX {name} ({parts}){using}"),
            )
        }
    };
    format!("ALTER TABLE {table}\n{indent}{drop},\n{indent}{add}{options}")
}

pub fn drop_index(index: &Index, o: &ScriptOptions) -> String {
    let def = &index.def;
    let table = table_name(&def.schema, &def.table, o);
    match index.constraint.as_str() {
        "PRIMARY KEY" => format!("ALTER TABLE {table} DROP PRIMARY KEY"),
        _ => format!("DROP INDEX {} ON {table}", ddl::name(&def.name, o.quote)),
    }
}

/// ALTER TABLE ADD for the table's constraint `name`; `None` when the table
/// has no such constraint.
pub fn create_constraint(
    def: &TableDef,
    name: &str,
    indexes: &[Index],
    o: &ScriptOptions,
) -> Option<Vec<String>> {
    let s = Script::new(def, o);
    let constraint = def.constraints.iter().find(|c| c.name == name)?;
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop_constraint(def, name, o));
    }
    statements.push(add_constraint(&s, constraint, indexes));
    Some(statements)
}

/// By kind: MySQL drops a primary key, foreign key or unique key with
/// their own clauses.
pub fn drop_constraint(def: &TableDef, name: &str, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    let kind = def
        .constraints
        .iter()
        .find(|c| c.name == name)
        .map(|c| c.kind);
    let clause = match kind {
        Some(ConstraintKind::PrimaryKey) => "DROP PRIMARY KEY".to_owned(),
        Some(ConstraintKind::ForeignKey) => format!("DROP FOREIGN KEY {}", s.name(name)),
        Some(ConstraintKind::Unique) => format!("DROP INDEX {}", s.name(name)),
        _ => format!("DROP CONSTRAINT {}", s.name(name)),
    };
    format!("ALTER TABLE {} {clause}", s.table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Quote;
    use crate::index::IndexDef;

    fn options() -> ScriptOptions {
        ScriptOptions {
            quote: Quote::Needed,
            qualify: true,
            indent: 4,
            drop_first: false,
            conditional_drop: false,
            grants: false,
            format_select: false,
        }
    }

    fn stations() -> TableDef {
        TableDef {
            schema: "waterdata".into(),
            name: "stations".into(),
            columns: vec![
                ColumnDef {
                    name: "station_id".into(),
                    data_type: "int".into(),
                    default: "AUTO_INCREMENT".into(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "code".into(),
                    data_type: "char CHARACTER SET ascii COLLATE ascii_bin".into(),
                    length: "5".into(),
                    comment: "River and number".into(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "level".into(),
                    data_type: "decimal unsigned".into(),
                    precision: "7".into(),
                    scale: "1".into(),
                    nullable: true,
                    ..Default::default()
                },
                ColumnDef {
                    name: "level_m".into(),
                    data_type: "decimal".into(),
                    precision: "8".into(),
                    scale: "3".into(),
                    nullable: true,
                    default: "GENERATED ALWAYS AS (`level` / 100) VIRTUAL".into(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "status".into(),
                    data_type: "enum('active','retired')".into(),
                    default: "'active'".into(),
                    options: "INVISIBLE".into(),
                    ..Default::default()
                },
            ],
            constraints: vec![
                ConstraintDef {
                    name: "PRIMARY".into(),
                    kind: ConstraintKind::PrimaryKey,
                    columns: vec!["station_id".into()],
                    ..Default::default()
                },
                ConstraintDef {
                    name: "stations_river".into(),
                    kind: ConstraintKind::ForeignKey,
                    columns: vec!["river_id".into()],
                    ref_schema: "waterdata".into(),
                    ref_table: "rivers".into(),
                    ref_columns: vec!["river_id".into()],
                    on_delete: "CASCADE".into(),
                    ..Default::default()
                },
                ConstraintDef {
                    name: "level_range".into(),
                    kind: ConstraintKind::Check,
                    check: "`level` < 2000".into(),
                    ..Default::default()
                },
            ],
            storage_parameters: "ENGINE=InnoDB".into(),
            comment: "Gauging stations".into(),
            ..Default::default()
        }
    }

    #[test]
    fn data_scripts() {
        let def = stations();
        let o = options();
        assert_eq!(
            insert(&def, &o),
            "INSERT INTO waterdata.stations(station_id, code, level, status)\n    \
             VALUES(<station_id>, <code>, <level>, <status>)"
        );
        assert_eq!(
            update(&def, &o),
            "UPDATE waterdata.stations\nSET code = <code>,\n    level = <level>,\n    \
             status = <status>\nWHERE station_id = <station_id>"
        );
    }

    #[test]
    fn create_scripts() {
        let def = stations();
        let index = Index {
            def: IndexDef {
                schema: "waterdata".into(),
                name: "stations_name".into(),
                table: "stations".into(),
                method: "BTREE".into(),
                columns: vec![IndexColumn {
                    name: "(lower(`name`))".into(),
                    expression: true,
                    descending: false,
                }],
                definition: "INVISIBLE".into(),
                ..Default::default()
            },
            constraint: String::new(),
        };
        let full = create(&def, &options(), &[index], Some(&Extras::default()), &[]);
        assert_eq!(
            full,
            [
                "CREATE TABLE waterdata.stations (\n\
                 \x20   station_id    int NOT NULL AUTO_INCREMENT,\n\
                 \x20   code          char(5) CHARACTER SET ascii COLLATE ascii_bin NOT NULL \
                 COMMENT 'River and number',\n\
                 \x20   level         decimal(7, 1) unsigned NULL,\n\
                 \x20   level_m       decimal(8, 3) GENERATED ALWAYS AS (`level` / 100) VIRTUAL,\n\
                 \x20   status        enum('active','retired') NOT NULL DEFAULT 'active' INVISIBLE,\n\
                 \x20   PRIMARY KEY (station_id)\n\
                 ) ENGINE=InnoDB COMMENT='Gauging stations'",
                "ALTER TABLE waterdata.stations\n    ADD CONSTRAINT level_range\n    CHECK (`level` < 2000)",
                "CREATE INDEX stations_name\n    ON waterdata.stations((lower(`name`))) INVISIBLE",
                "ALTER TABLE waterdata.stations\n    ADD CONSTRAINT stations_river\n    \
                 FOREIGN KEY (river_id)\n    REFERENCES waterdata.rivers(river_id)\n    ON DELETE CASCADE",
            ]
        );
        assert_eq!(
            drop_constraint(&def, "stations_river", &options()),
            "ALTER TABLE waterdata.stations DROP FOREIGN KEY stations_river"
        );
    }

    #[test]
    fn names_go_without_their_database() {
        let mut def = stations();
        def.constraints.push(ConstraintDef {
            name: "stations_basin".into(),
            kind: ConstraintKind::ForeignKey,
            columns: vec!["basin_id".into()],
            ref_schema: "geo".into(),
            ref_table: "basins".into(),
            ref_columns: vec!["basin_id".into()],
            ..Default::default()
        });
        let o = ScriptOptions {
            qualify: false,
            ..options()
        };
        let statements = create(&def, &o, &[], None, &[]);
        assert!(statements[0].starts_with("\nCREATE TABLE stations ("));
        assert!(statements.contains(
            &"ALTER TABLE stations\n    ADD CONSTRAINT stations_river\n    FOREIGN KEY (river_id)\n    \
              REFERENCES rivers(river_id)\n    ON DELETE CASCADE"
                .to_owned()
        ));
        assert!(
            statements
                .iter()
                .any(|s| s.contains("REFERENCES geo.basins(basin_id)"))
        );
    }

    #[test]
    fn view_scripts() {
        let source = ViewSource {
            query: "select 1 AS `a`".into(),
            check_option: "CASCADED".into(),
            security: "INVOKER".into(),
        };
        assert_eq!(
            view_statement("CREATE OR REPLACE", "waterdata.v", &source),
            "CREATE OR REPLACE SQL SECURITY INVOKER VIEW waterdata.v AS\nselect 1 AS `a`\n\
             WITH CASCADED CHECK OPTION"
        );
    }
}
