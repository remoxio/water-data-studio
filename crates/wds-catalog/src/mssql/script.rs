//! Scripts of SQL Server tables, views, indexes and constraints, laid out
//! like PostgreSQL's. Values to fill in are written `<column>`.

use std::collections::BTreeMap;

use super::ddl;
use super::table::Index;
pub(super) use crate::scripts::replace_create;
use crate::scripts::{ColumnPrivilege, ScriptOptions, by_column};
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, Identity, Privilege, TableDef};

/// What CREATE (Full) adds.
#[derive(Default)]
pub struct Extras {
    pub indexes: Vec<Index>,
    /// CREATE TRIGGER statements, as written.
    pub triggers: Vec<String>,
}

struct Script<'a> {
    def: &'a TableDef,
    o: &'a ScriptOptions,
    /// The table or view, as scripts name it.
    table: String,
    indent: String,
    /// Keys are placed on their filegroups.
    full: bool,
}

impl<'a> Script<'a> {
    fn new(def: &'a TableDef, o: &'a ScriptOptions) -> Self {
        let schema = if o.qualify { def.schema.as_str() } else { "" };
        Self {
            def,
            o,
            table: ddl::qualified(schema, &def.name, o.quote),
            indent: " ".repeat(o.indent),
            full: false,
        }
    }

    fn name(&self, name: &str) -> String {
        ddl::name(name, self.o.quote)
    }

    fn columns(&self) -> impl Iterator<Item = &'a ColumnDef> + use<'a> {
        self.def.columns.iter()
    }

    /// Columns a value can be given for: not identity, computed or
    /// generated, nor a row version.
    fn writable(&self) -> Vec<&'a ColumnDef> {
        self.columns()
            .filter(|c| c.identity.is_none() && !is_clause(&c.default))
            .filter(|c| !matches!(c.data_type.as_str(), "timestamp" | "rowversion"))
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

    /// A column as CREATE TABLE writes it, after its name.
    fn column(&self, column: &ColumnDef) -> String {
        if column.default.starts_with("AS ") {
            return column.default.clone();
        }
        let mut sql = self.data_type(column);
        if !column.collation.is_empty() {
            sql.push_str(&format!(" COLLATE {}", column.collation));
        }
        if let Some(identity) = &column.identity {
            sql.push(' ');
            sql.push_str(&identity_clause(identity));
        }
        if is_clause(&column.default) {
            sql.push(' ');
            sql.push_str(&column.default);
        }
        if column.row_guid {
            sql.push_str(" ROWGUIDCOL");
        }
        sql.push_str(if column.nullable {
            " NULL"
        } else {
            " NOT NULL"
        });
        if !column.default.is_empty() && !is_clause(&column.default) {
            if !column.default_name.is_empty() {
                sql.push_str(&format!(" CONSTRAINT {}", self.name(&column.default_name)));
            }
            sql.push_str(&format!(" DEFAULT {}", column.default));
        }
        sql
    }

    fn data_type(&self, column: &ColumnDef) -> String {
        data_type(column, self.o)
    }

    fn names(&self, names: &[String]) -> String {
        names
            .iter()
            .map(|name| self.name(name))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// A constraint's clause, after its name.
    fn constraint(&self, c: &ConstraintDef) -> Vec<String> {
        let index_type = if c.index_type.is_empty() {
            String::new()
        } else {
            format!(" {}", c.index_type)
        };
        match c.kind {
            ConstraintKind::PrimaryKey | ConstraintKind::Unique => {
                let kind = if c.kind == ConstraintKind::PrimaryKey {
                    "PRIMARY KEY"
                } else {
                    "UNIQUE"
                };
                let mut options = if c.definition.is_empty() {
                    String::new()
                } else {
                    format!(" {}", c.definition)
                };
                if self.full && !c.tablespace.is_empty() && c.definition.is_empty() {
                    options.push_str(&format!(" ON {}", data_space(&c.tablespace, self.o)));
                }
                vec![format!(
                    "{kind}{index_type}({}){options}",
                    self.names(&c.columns)
                )]
            }
            ConstraintKind::ForeignKey => {
                let referenced = ddl::qualified(&c.ref_schema, &c.ref_table, self.o.quote);
                let action = |action: &str| {
                    if action.is_empty() {
                        "NO ACTION".to_owned()
                    } else {
                        action.to_owned()
                    }
                };
                vec![
                    format!("FOREIGN KEY({})", self.names(&c.columns)),
                    format!("REFERENCES {referenced}({})", self.names(&c.ref_columns)),
                    format!("ON DELETE {}", action(&c.on_delete)),
                    format!("ON UPDATE {}", action(&c.on_update)),
                ]
            }
            ConstraintKind::Check => vec![format!("CHECK ({})", c.check)],
            ConstraintKind::Exclusion | ConstraintKind::Connection => vec![c.definition.clone()],
        }
    }

    fn add_constraint(&self, c: &ConstraintDef) -> String {
        let mut lines = vec![format!("ADD CONSTRAINT {}", self.name(&c.name))];
        lines.extend(self.constraint(c));
        let lines: Vec<String> = lines
            .into_iter()
            .map(|line| format!("{}{line}", self.indent))
            .collect();
        format!("ALTER TABLE {}\n{}", self.table, lines.join("\n"))
    }

    fn description(&self, kind: &str, level2: Option<(&str, &str)>, text: &str) -> String {
        let object = (self.def.schema.as_str(), kind, self.def.name.as_str());
        description("add", object, level2, Some(text), &self.indent)
    }

    /// The descriptions of the object, its columns and constraints.
    fn descriptions(&self, kind: &str) -> Vec<String> {
        let mut statements = Vec::new();
        if !self.def.comment.is_empty() {
            statements.push(self.description(kind, None, &self.def.comment));
        }
        for c in self.columns().filter(|c| !c.comment.is_empty()) {
            statements.push(self.description(kind, Some(("COLUMN", &c.name)), &c.comment));
        }
        for c in self
            .def
            .constraints
            .iter()
            .filter(|c| !c.comment.is_empty())
        {
            statements.push(self.description(kind, Some(("CONSTRAINT", &c.name)), &c.comment));
        }
        statements
    }

    /// The rules bound to columns and the columns' other extended properties.
    fn column_extras(&self) -> Vec<String> {
        let mut statements = Vec::new();
        for c in self.columns() {
            if !c.rule.is_empty() {
                statements.push(bind_rule(&self.def.schema, &self.def.name, c, self.o.quote));
            }
            if !c.bound_default.is_empty() {
                statements.push(bind_default(
                    &self.def.schema,
                    &self.def.name,
                    c,
                    self.o.quote,
                ));
            }
            for (property, value) in &c.extended_properties {
                statements.push(extended_property(
                    "add",
                    property,
                    (&self.def.schema, "TABLE", &self.def.name),
                    Some(("COLUMN", &c.name)),
                    Some(value),
                    &self.indent,
                ));
            }
        }
        statements
    }
}

/// `sp_bindrule` of the column's rule.
pub(super) fn bind_rule(schema: &str, table: &str, c: &ColumnDef, quote: crate::Quote) -> String {
    format!(
        "EXEC sp_bindrule {}, {}",
        literal(&ddl::requote(&c.rule, quote)),
        literal(&column_path(schema, table, &c.name))
    )
}

/// `sp_bindefault` of the column's bound default.
pub(super) fn bind_default(
    schema: &str,
    table: &str,
    c: &ColumnDef,
    quote: crate::Quote,
) -> String {
    format!(
        "EXEC sp_bindefault {}, {}",
        literal(&ddl::requote(&c.bound_default, quote)),
        literal(&column_path(schema, table, &c.name))
    )
}

/// `sp_unbindefault` of the column's own bound default.
pub(super) fn unbind_default(schema: &str, table: &str, column: &str) -> String {
    format!(
        "EXEC sp_unbindefault {}",
        literal(&column_path(schema, table, column))
    )
}

/// `sp_unbindrule` of the column's own rule.
pub(super) fn unbind_rule(schema: &str, table: &str, column: &str) -> String {
    format!(
        "EXEC sp_unbindrule {}",
        literal(&column_path(schema, table, column))
    )
}

/// `schema.table.column`, bracketed, as the rule procedures take it.
fn column_path(schema: &str, table: &str, column: &str) -> String {
    [schema, table, column]
        .iter()
        .map(|part| ddl::quote_ident(part))
        .collect::<Vec<_>>()
        .join(".")
}

/// A column as CREATE TABLE and ALTER TABLE ADD write it, with its name.
pub(super) fn column_definition(def: &TableDef, column: &ColumnDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    format!("{} {}", s.name(&column.name), s.column(column))
}

/// A constraint's clauses after its name, on one line.
pub(super) fn constraint_clause(def: &TableDef, c: &ConstraintDef, o: &ScriptOptions) -> String {
    Script::new(def, o).constraint(c).join(" ")
}

/// `IDENTITY(seed, increment)`, seed and increment 1 when not given.
pub(super) fn identity_clause(identity: &Identity) -> String {
    let or_one = |value: &str| match value.trim() {
        "" => "1".to_owned(),
        value => value.to_owned(),
    };
    let mut clause = format!(
        "IDENTITY({}, {})",
        or_one(&identity.seed),
        or_one(&identity.increment)
    );
    if identity.not_for_replication {
        clause.push_str(" NOT FOR REPLICATION");
    }
    clause
}

/// Computed and generated columns keep their clause in `default`, as does
/// an IDENTITY written there by hand.
pub(super) fn is_clause(default: &str) -> bool {
    default.starts_with("IDENTITY(")
        || default.starts_with("AS ")
        || default.starts_with("GENERATED ALWAYS")
}

/// A column's type with its length, precision or scale.
pub(super) fn data_type(column: &ColumnDef, o: &ScriptOptions) -> String {
    let name = if !column.type_schema.is_empty() && o.qualify {
        ddl::qualified(&column.type_schema, &column.data_type, o.quote)
    } else if column.data_type.contains('.') {
        ddl::requote(&column.data_type, o.quote)
    } else {
        column.data_type.clone()
    };
    if let Some((kind @ ("DOCUMENT" | "CONTENT"), collection)) = column.length.split_once(' ') {
        format!("{name}({kind} {})", ddl::requote(collection, o.quote))
    } else if !column.length.is_empty() {
        format!("{name}({})", column.length)
    } else if !column.scale.is_empty() {
        format!("{name}({}, {})", column.precision, column.scale)
    } else if !column.precision.is_empty() {
        format!("{name}({})", column.precision)
    } else {
        name
    }
}

/// `sp_addextendedproperty`, `sp_updateextendedproperty` (`action`
/// "update") or `sp_dropextendedproperty` (no `text`) of a description.
/// `object` is (schema, type, name) of a table or view; `level2` is (type,
/// name) of its column, constraint or index.
pub(super) fn description(
    action: &str,
    object: (&str, &str, &str),
    level2: Option<(&str, &str)>,
    text: Option<&str>,
    indent: &str,
) -> String {
    extended_property(action, "MS_Description", object, level2, text, indent)
}

/// `sp_addextendedproperty` (`action` "add"), `sp_updateextendedproperty`
/// ("update") or `sp_dropextendedproperty` (no `text`) of the property
/// named `property`, as [`description`].
pub(super) fn extended_property(
    action: &str,
    property: &str,
    (schema, kind, name): (&str, &str, &str),
    level2: Option<(&str, &str)>,
    text: Option<&str>,
    indent: &str,
) -> String {
    let action = if text.is_none() { "drop" } else { action };
    let mut sql = format!(
        "EXEC sys.sp_{action}extendedproperty @name = {}",
        literal(property)
    );
    if let Some(text) = text {
        sql.push_str(&format!(", @value = {}", literal(text)));
    }
    sql.push_str(&format!(
        ",\n{indent}@level0type = N'SCHEMA', @level0name = {},\n\
         {indent}@level1type = N'{kind}', @level1name = {}",
        literal(schema),
        literal(name)
    ));
    if let Some((kind, name)) = level2 {
        sql.push_str(&format!(
            ",\n{indent}@level2type = N'{kind}', @level2name = {}",
            literal(name)
        ));
    }
    sql
}

pub(super) fn literal(text: &str) -> String {
    format!("N'{}'", text.replace('\'', "''"))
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
        "\nALTER TABLE {}\n{}ADD <COLUMN_NAME> <DATATYPE>",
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

/// CREATE TABLE with its primary key, then the other constraints and the
/// owner. `full` adds the filegroup, descriptions, indexes, triggers and
/// the GRANTs; the options can add the GRANTs to the plain one too.
pub fn create(
    def: &TableDef,
    o: &ScriptOptions,
    full: Option<&Extras>,
    privileges: &[ColumnPrivilege],
) -> Vec<String> {
    let s = Script {
        full: full.is_some(),
        ..Script::new(def, o)
    };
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
        .map(|c| format!("{}{:width$}    {}", s.indent, s.name(&c.name), s.column(c)))
        .collect();
    let (key, others): (Vec<_>, Vec<_>) = def
        .constraints
        .iter()
        .partition(|c| c.kind == ConstraintKind::PrimaryKey);
    for c in key {
        let clause = s.constraint(c).join(" ");
        elements.push(format!(
            "{}CONSTRAINT {} {clause}",
            s.indent,
            s.name(&c.name)
        ));
    }
    elements.extend(
        def.elements
            .iter()
            .map(|e| format!("{}{}", s.indent, element(e, o))),
    );
    let mut create = format!("CREATE TABLE {} (\n{}\n)", s.table, elements.join(",\n"));
    if !def.suffix.is_empty() {
        create.push_str(&format!(" {}", def.suffix));
    }
    if full.is_some() && !def.tablespace.is_empty() {
        create.push_str(&format!("\nON {}", data_space(&def.tablespace, o)));
    }
    if full.is_some() && !def.lob_tablespace.is_empty() {
        let space = ddl::name(&def.lob_tablespace, o.quote);
        create.push_str(&format!("\nTEXTIMAGE_ON {space}"));
    }
    if !def.storage_parameters.is_empty() {
        let parameters = after_keyword(&def.storage_parameters, "HISTORY_TABLE = ", o);
        create.push_str(&format!("\nWITH ({parameters})"));
    }
    statements.push(create);
    statements.extend(others.into_iter().map(|c| s.add_constraint(c)));
    if !def.owner.is_empty() {
        statements.push(format!(
            "ALTER AUTHORIZATION ON OBJECT::{} TO {}",
            s.table,
            s.name(&def.owner)
        ));
    }
    if let Some(extras) = full {
        statements.extend(s.descriptions("TABLE"));
        statements.extend(s.column_extras());
        for index in extras.indexes.iter().filter(|i| i.constraint.is_empty()) {
            statements.extend(create_index(index, o, true));
        }
        statements.extend(extras.triggers.iter().map(|t| t.trim().to_owned()));
    }
    if o.grants || full.is_some() {
        statements.extend(grant(def, o, privileges));
    }
    if full.is_none() {
        statements[0].insert(0, '\n');
    }
    statements
}

/// A filegroup by name, or a partition scheme with its column as loaded.
fn data_space(space: &str, o: &ScriptOptions) -> String {
    if space.contains('(') {
        ddl::requote(space, o.quote)
    } else {
        ddl::name(space, o.quote)
    }
}

/// `PERIOD FOR SYSTEM_TIME (…)` with its columns in the script's quoting.
fn element(element: &str, o: &ScriptOptions) -> String {
    match element.strip_prefix("PERIOD FOR SYSTEM_TIME ") {
        Some(columns) => format!("PERIOD FOR SYSTEM_TIME {}", ddl::requote(columns, o.quote)),
        None => element.to_owned(),
    }
}

/// `text` with the name after `keyword` in the script's quoting.
fn after_keyword(text: &str, keyword: &str, o: &ScriptOptions) -> String {
    let Some((head, rest)) = text.split_once(keyword) else {
        return text.to_owned();
    };
    let (name, tail) = rest.split_at(ddl::name_len(rest));
    format!("{head}{keyword}{}{tail}", ddl::requote(name, o.quote))
}

/// The view's CREATE VIEW as written, or the same as ALTER VIEW; then its
/// descriptions, and the GRANTs when the options ask.
pub fn create_view(
    def: &TableDef,
    definition: &str,
    alter: bool,
    o: &ScriptOptions,
    privileges: &[ColumnPrivilege],
) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    if o.drop_first && !alter {
        statements.push(drop_view(def, o));
    }
    let verb = if alter { "ALTER" } else { "CREATE" };
    statements.push(view_statement(definition, verb, &s.table));
    if !alter {
        statements.extend(s.descriptions("VIEW"));
    }
    if o.grants && !alter {
        statements.extend(grant(def, o, privileges));
    }
    statements
}

/// The view's statement as written, opening with `verb VIEW name` the
/// script's way; all after the name stays.
pub(super) fn view_statement(definition: &str, verb: &str, name: &str) -> String {
    let definition = definition.trim();
    match ddl::split_opening(definition, "VIEW") {
        Some((lead, rest)) => format!("{lead}{verb} VIEW {name}{rest}"),
        None if verb == "ALTER" => replace_create(definition, verb),
        None => definition.to_owned(),
    }
}

/// A GRANT per column and grantee, with grant option apart; then what is
/// granted on the whole table or view.
pub fn grant(def: &TableDef, o: &ScriptOptions, privileges: &[ColumnPrivilege]) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    for (column, to, map) in by_column(privileges) {
        let to = s.name(to);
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
        statements.extend(grants(&s.table, &s.name(&g.grantee), &g.privileges));
    }
    statements
}

/// A REVOKE per column and grantee, then of what is granted on the whole
/// table or view. Grant options are revoked with CASCADE.
pub fn revoke(def: &TableDef, o: &ScriptOptions, privileges: &[ColumnPrivilege]) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements: Vec<String> = by_column(privileges)
        .into_iter()
        .map(|(column, from, map)| {
            let cascade = if map.values().any(|g| *g) {
                " CASCADE"
            } else {
                ""
            };
            format!(
                "REVOKE {} ON {} FROM {}{cascade}",
                column_privileges(&s, column, map.keys()),
                s.table,
                s.name(from)
            )
        })
        .collect();
    for g in &def.grants {
        let from = s.name(&g.grantee);
        let cascade = if g.privileges.values().any(|g| *g) {
            " CASCADE"
        } else {
            ""
        };
        statements.push(format!(
            "REVOKE {} ON {} FROM {from}{cascade}",
            keywords(g.privileges.keys()),
            s.table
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

/// `SELECT(level), INSERT(level)`.
fn column_privileges<'p>(
    s: &Script,
    column: &str,
    privileges: impl Iterator<Item = &'p Privilege>,
) -> String {
    let column = s.name(column);
    privileges
        .map(|p| format!("{}({column})", p.keyword()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// CREATE INDEX; ALTER TABLE ADD INDEX for memory-optimized tables. `full`
/// adds the filegroup and description.
pub fn create_index(index: &Index, o: &ScriptOptions, full: bool) -> Vec<String> {
    let def = &index.def;
    let schema = if o.qualify { def.schema.as_str() } else { "" };
    let table = ddl::qualified(schema, &def.table, o.quote);
    let indent = " ".repeat(o.indent);
    let names = |columns: &mut dyn Iterator<Item = String>| columns.collect::<Vec<_>>().join(", ");
    let keys = names(&mut def.columns.iter().map(|c| {
        let name = ddl::name(&c.name, o.quote);
        if c.descending {
            format!("{name} DESC")
        } else {
            name
        }
    }));
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop_index(index, o));
    }
    let name = ddl::name(&def.name, o.quote);
    let mut sql = match def.method.as_str() {
        method if index.memory_optimized => format!(
            "ALTER TABLE {table}\n{indent}ADD INDEX {name} {method}({keys}) {}",
            def.definition
        )
        .trim_end()
        .to_owned(),
        "CLUSTERED COLUMNSTORE" => {
            format!("CREATE CLUSTERED COLUMNSTORE INDEX {name}\n{indent}ON {table}")
        }
        "PRIMARY XML" | "XML" | "SPATIAL" => {
            let mut sql = format!(
                "CREATE {} INDEX {name}\n{indent}ON {table}({keys})",
                def.method
            );
            if !def.definition.is_empty() {
                let using = after_keyword(&def.definition, "USING XML INDEX ", o);
                sql.push_str(&format!("\n{indent}{using}"));
            }
            sql
        }
        method => {
            let unique = if def.unique { "UNIQUE" } else { "" };
            let create = ["CREATE", unique, method, "INDEX"]
                .into_iter()
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            format!("{create} {name}\n{indent}ON {table}({keys})")
        }
    };
    if !def.include.is_empty() {
        let include = names(&mut def.include.iter().map(|c| ddl::name(c, o.quote)));
        sql.push_str(&format!("\n{indent}INCLUDE({include})"));
    }
    if !def.predicate.is_empty() {
        sql.push_str(&format!("\n{indent}WHERE {}", def.predicate));
    }
    if !index.compression.is_empty() && !index.memory_optimized {
        let compression = &index.compression;
        sql.push_str(&format!(
            "\n{indent}WITH (DATA_COMPRESSION = {compression})"
        ));
    }
    if full && !def.tablespace.is_empty() && !index.memory_optimized && !def.method.contains("XML")
    {
        sql.push_str(&format!("\n{indent}ON {}", data_space(&def.tablespace, o)));
    }
    statements.push(sql);
    if full && !def.comment.is_empty() {
        statements.push(description(
            "add",
            (&def.schema, "TABLE", &def.table),
            Some(("INDEX", &def.name)),
            Some(&def.comment),
            &indent,
        ));
    }
    statements
}

pub fn drop_index(index: &Index, o: &ScriptOptions) -> String {
    let def = &index.def;
    let schema = if o.qualify { def.schema.as_str() } else { "" };
    let table = ddl::qualified(schema, &def.table, o.quote);
    let name = ddl::name(&def.name, o.quote);
    if index.memory_optimized {
        format!("ALTER TABLE {table} DROP INDEX {name}")
    } else {
        format!("DROP INDEX {name} ON {table}")
    }
}

/// ALTER TABLE ADD CONSTRAINT for the table's constraint `name`, a default
/// constraint too; `None` when the table has no such constraint.
pub fn create_constraint(def: &TableDef, name: &str, o: &ScriptOptions) -> Option<Vec<String>> {
    let s = Script::new(def, o);
    let sql = match def.constraints.iter().find(|c| c.name == name) {
        Some(constraint) => s.add_constraint(constraint),
        None => {
            let column = def.columns.iter().find(|c| c.default_name == name)?;
            format!(
                "ALTER TABLE {}\n{i}ADD CONSTRAINT {}\n{i}DEFAULT {} FOR {}",
                s.table,
                s.name(name),
                column.default,
                s.name(&column.name),
                i = s.indent
            )
        }
    };
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop_constraint(def, name, o));
    }
    statements.push(sql);
    Some(statements)
}

pub fn drop_constraint(def: &TableDef, name: &str, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    format!("ALTER TABLE {} DROP CONSTRAINT {}", s.table, s.name(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Quote;
    use crate::index::IndexColumn;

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
            schema: "hydro".into(),
            name: "stations".into(),
            columns: vec![
                ColumnDef {
                    name: "station_id".into(),
                    data_type: "int".into(),
                    identity: Some(Identity {
                        seed: "1".into(),
                        increment: "1".into(),
                        not_for_replication: false,
                    }),
                    ..Default::default()
                },
                ColumnDef {
                    name: "code".into(),
                    data_type: "station_code".into(),
                    type_schema: "hydro".into(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "name".into(),
                    data_type: "nvarchar".into(),
                    length: "100".into(),
                    nullable: true,
                    default: "N'?'".into(),
                    default_name: "stations_name_default".into(),
                    ..Default::default()
                },
                ColumnDef {
                    name: "level".into(),
                    data_type: "decimal".into(),
                    precision: "7".into(),
                    scale: "1".into(),
                    nullable: true,
                    ..Default::default()
                },
                ColumnDef {
                    name: "level_m".into(),
                    default: "AS ([level]/(100.0)) PERSISTED".into(),
                    ..Default::default()
                },
            ],
            constraints: vec![
                ConstraintDef {
                    name: "stations_pk".into(),
                    kind: ConstraintKind::PrimaryKey,
                    columns: vec!["station_id".into()],
                    index_type: "CLUSTERED".into(),
                    ..Default::default()
                },
                ConstraintDef {
                    name: "stations_river_fk".into(),
                    kind: ConstraintKind::ForeignKey,
                    columns: vec!["river".into()],
                    ref_schema: "hydro".into(),
                    ref_table: "rivers".into(),
                    ref_columns: vec!["code".into()],
                    on_delete: "CASCADE".into(),
                    ..Default::default()
                },
            ],
            tablespace: "PRIMARY".into(),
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
            "INSERT INTO hydro.stations(code, name, level)\n    VALUES(<code>, <name>, <level>)"
        );
        assert_eq!(
            update(&def, &o),
            "UPDATE hydro.stations\nSET code = <code>,\n    name = <name>,\n    level = <level>\n\
             WHERE station_id = <station_id>"
        );
        assert_eq!(
            select(&def, &o),
            "SELECT station_id, code, name, level, level_m\nFROM hydro.stations"
        );
    }

    #[test]
    fn create_scripts() {
        let def = stations();
        let full = create(&def, &options(), Some(&Extras::default()), &[]);
        assert_eq!(
            full[0],
            "CREATE TABLE hydro.stations (\n\
             \x20   station_id    int IDENTITY(1, 1) NOT NULL,\n\
             \x20   code          hydro.station_code NOT NULL,\n\
             \x20   name          nvarchar(100) NULL CONSTRAINT stations_name_default DEFAULT N'?',\n\
             \x20   level         decimal(7, 1) NULL,\n\
             \x20   level_m       AS ([level]/(100.0)) PERSISTED,\n\
             \x20   CONSTRAINT stations_pk PRIMARY KEY CLUSTERED(station_id)\n\
             )\nON [PRIMARY]"
        );
        assert_eq!(
            full[1],
            "ALTER TABLE hydro.stations\n    ADD CONSTRAINT stations_river_fk\n    \
             FOREIGN KEY(river)\n    REFERENCES hydro.rivers(code)\n    ON DELETE CASCADE\n    \
             ON UPDATE NO ACTION"
        );
        assert!(full[2].starts_with(
            "EXEC sys.sp_addextendedproperty @name = N'MS_Description', @value = N'Gauging stations'"
        ));
        let plain = create(&def, &options(), None, &[]);
        assert!(plain[0].starts_with("\nCREATE TABLE hydro.stations ("));
        assert!(plain[0].ends_with(")"));
    }

    #[test]
    fn view_scripts() {
        let definition = "-- Newest\n/* level */ create view hydro.latest\nas select 1 as a";
        assert_eq!(
            view_statement(definition, "ALTER", "[hydro].[latest]"),
            "-- Newest\n/* level */ ALTER VIEW [hydro].[latest]\nas select 1 as a"
        );
        assert_eq!(
            view_statement(
                "CREATE VIEW v(a) WITH SCHEMABINDING AS SELECT 1",
                "CREATE",
                "[dbo].[v]"
            ),
            "CREATE VIEW [dbo].[v](a) WITH SCHEMABINDING AS SELECT 1"
        );
    }

    #[test]
    fn index_scripts() {
        let index = crate::index::IndexDef {
            schema: "hydro".into(),
            name: "alerts_open".into(),
            table: "alerts".into(),
            method: "NONCLUSTERED".into(),
            columns: vec![IndexColumn {
                name: "station_id".into(),
                expression: false,
                descending: true,
            }],
            include: vec!["level".into()],
            predicate: "[acknowledged]=(0)".into(),
            tablespace: "PRIMARY".into(),
            ..Default::default()
        };
        let index = Index {
            def: index,
            ..Default::default()
        };
        assert_eq!(
            create_index(&index, &options(), false),
            [
                "CREATE NONCLUSTERED INDEX alerts_open\n    ON hydro.alerts(station_id DESC)\n    \
              INCLUDE(level)\n    WHERE [acknowledged]=(0)"
            ]
        );
        assert_eq!(
            drop_index(&index, &options()),
            "DROP INDEX alerts_open ON hydro.alerts"
        );
    }
}
