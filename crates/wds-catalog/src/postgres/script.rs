//! Scripts of a table: SELECT, INSERT, UPDATE and DELETE templates, CREATE
//! (with or without indexes, triggers, storage and comments), DROP, GRANT
//! and REVOKE. Values to fill in are written `<column>`. Also those of
//! materialized views and indexes.

use std::collections::BTreeMap;

use super::ddl::{self, Quote};
use super::table::{
    ForeignKeyClauses, column_type, constraint_sql, grant_changes, grantee, literal, names,
    paren_groups, qualified, text_array,
};
use crate::index::IndexDef;
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, Privilege, TableDef};

pub struct ScriptOptions {
    pub quote: Quote,
    /// Names with their schema.
    pub qualify: bool,
    /// Spaces per indentation level.
    pub indent: usize,
    /// CREATE starts with DROP.
    pub drop_first: bool,
    /// DROP … IF EXISTS.
    pub conditional_drop: bool,
    /// CREATE ends with the GRANTs; CREATE (Full) always does.
    pub grants: bool,
    /// SELECT lists one column per line.
    pub format_select: bool,
}

/// What CREATE (Full) adds, as the server writes it.
#[derive(Default)]
pub struct Extras {
    pub indexes: Vec<Index>,
    pub triggers: Vec<String>,
}

/// A row of [`super::table::COLUMN_PRIVILEGES`].
#[derive(Clone)]
pub struct ColumnPrivilege {
    pub column: String,
    pub grantee: String,
    pub privilege: Privilege,
    pub grantable: bool,
}

impl ColumnPrivilege {
    /// `None` for a privilege the model does not have.
    pub fn from_row(row: &crate::Row) -> Option<Self> {
        let text = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
        let keyword = text(2);
        Some(Self {
            column: text(0),
            grantee: text(1),
            privilege: Privilege::ALL
                .into_iter()
                .find(|p| p.keyword() == keyword)?,
            grantable: text(3) == "1",
        })
    }
}

/// The privileges by column and grantee, in their order.
fn by_column(privileges: &[ColumnPrivilege]) -> Vec<(&str, &str, BTreeMap<Privilege, bool>)> {
    let mut groups: Vec<(&str, &str, BTreeMap<Privilege, bool>)> = Vec::new();
    for p in privileges {
        match groups.last_mut() {
            Some((column, grantee, map)) if *column == p.column && *grantee == p.grantee => {
                map.insert(p.privilege, p.grantable);
            }
            _ => groups.push((&p.column, &p.grantee, [(p.privilege, p.grantable)].into())),
        }
    }
    groups
}

/// A row of [`super::table::INDEXES`].
pub struct Index {
    pub definition: String,
    /// Per key column, its default operator class, or "".
    pub opclasses: Vec<String>,
}

impl Index {
    pub fn from_row(row: &crate::Row) -> Self {
        let text = |ix: usize| row.get(ix).cloned().flatten().unwrap_or_default();
        Self {
            definition: text(0),
            opclasses: text_array(&text(1)),
        }
    }
}

struct Script<'a> {
    def: &'a TableDef,
    o: &'a ScriptOptions,
    table: String,
    indent: String,
}

impl<'a> Script<'a> {
    fn new(def: &'a TableDef, o: &'a ScriptOptions) -> Self {
        let schema = if o.qualify { def.schema.as_str() } else { "" };
        Self {
            def,
            o,
            table: qualified(schema, &def.name, o.quote),
            indent: " ".repeat(o.indent),
        }
    }

    fn name(&self, name: &str) -> String {
        ddl::name(name, self.o.quote)
    }

    fn columns(&self) -> impl Iterator<Item = &'a ColumnDef> + use<'a> {
        self.def.columns.iter()
    }

    /// Columns a value can be given for: not generated, nor identity ALWAYS.
    fn writable(&self) -> Vec<&'a ColumnDef> {
        self.columns()
            .filter(|c| {
                !c.default
                    .trim_start()
                    .to_uppercase()
                    .starts_with("GENERATED ALWAYS")
            })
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

    /// `WHERE key = <key> AND …`, or a condition to write.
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

    /// A column's type, NOT NULL and default, as CREATE TABLE writes them:
    /// types of the table's schema with their schema, NOT NULL constraints
    /// named only when not by default.
    fn column(&self, column: &ColumnDef) -> String {
        let mut typed = column.clone();
        if self.o.qualify && !typed.type_schema.is_empty() && !typed.data_type.contains('.') {
            typed.data_type = format!("{}.{}", self.name(&typed.type_schema), typed.data_type);
        }
        let mut sql = column_type(&typed);
        if !column.nullable {
            let default_name = format!("{}_{}_not_null", self.def.name, column.name);
            match column.not_null_name.as_str() {
                "" => sql.push_str(" NOT NULL"),
                name if name == default_name => sql.push_str(" NOT NULL"),
                name => sql.push_str(&format!(" CONSTRAINT {} NOT NULL", self.name(name))),
            }
        }
        match column.default.trim() {
            "" => {}
            generated if generated.to_uppercase().starts_with("GENERATED ") => {
                sql.push(' ');
                sql.push_str(generated);
            }
            default => sql.push_str(&format!(" DEFAULT {default}")),
        }
        sql
    }

    /// The primary key in CREATE TABLE; unnamed when its name is the default.
    fn primary_key(&self, key: &ConstraintDef) -> Option<String> {
        let sql = constraint_sql(key, self.o.quote)?;
        let sql = if key.name == format!("{}_pkey", self.def.name) {
            let prefix = format!("CONSTRAINT {} ", self.name(&key.name));
            sql.strip_prefix(&prefix).unwrap_or(&sql).to_owned()
        } else {
            sql
        };
        Some(sql.replacen("PRIMARY KEY (", "PRIMARY KEY(", 1))
    }

    /// `ALTER TABLE … ADD CONSTRAINT`, a clause per line.
    fn add_constraint(&self, constraint: &ConstraintDef) -> Option<String> {
        let mut lines = vec![format!("ADD CONSTRAINT {}", self.name(&constraint.name))];
        if constraint.kind == ConstraintKind::ForeignKey {
            lines.extend(self.foreign_key(constraint));
        } else {
            let sql = constraint_sql(constraint, self.o.quote)?;
            let prefix = format!("CONSTRAINT {} ", self.name(&constraint.name));
            lines.push(sql.strip_prefix(&prefix).unwrap_or(&sql).to_owned());
        }
        let lines: Vec<String> = lines
            .into_iter()
            .map(|line| format!("{}{line}", self.indent))
            .collect();
        Some(format!("ALTER TABLE {}\n{}", self.table, lines.join("\n")))
    }

    /// A foreign key's clauses, with its MATCH and actions also when they
    /// are the defaults.
    fn foreign_key(&self, key: &ConstraintDef) -> Vec<String> {
        let mut lines = vec![format!(
            "FOREIGN KEY({})",
            names(&key.columns, self.o.quote)
        )];
        let referenced = qualified(&key.ref_schema, &key.ref_table, self.o.quote);
        lines.push(if key.ref_columns.is_empty() {
            format!("REFERENCES {referenced}")
        } else {
            format!(
                "REFERENCES {referenced}({})",
                names(&key.ref_columns, self.o.quote)
            )
        });
        let tail = match paren_groups(&key.definition).get(1) {
            Some(&(_, close)) => &key.definition[close + 1..],
            None => "",
        };
        let clauses = ForeignKeyClauses::parse(tail);
        lines.push(format!("MATCH {}", clauses.matching));
        lines.push(format!("ON DELETE {}", clauses.on_delete));
        lines.push(format!("ON UPDATE {}", clauses.on_update));
        lines.extend(clauses.rest);
        lines
    }
}

/// The server's CREATE INDEX, with each key column's operator class, and
/// its table and its WHERE on lines of their own.
fn index(index: &Index, indent: &str) -> String {
    let mut sql = with_opclasses(index);
    if let Some(at) = sql.find(" ON ") {
        sql.replace_range(at..at + 1, &format!("\n{indent}"));
    }
    if let Some(at) = sql.find(" WHERE ") {
        sql.replace_range(at..at + 1, &format!("\n{indent}"));
    }
    sql
}

/// The definition with the default operator classes it leaves out: after
/// each key column, before its ASC/DESC and NULLS.
fn with_opclasses(index: &Index) -> String {
    let definition = &index.definition;
    let Some(using) = definition.find(" USING ") else {
        return definition.clone();
    };
    let Some(&(open, close)) = paren_groups(&definition[using..]).first() else {
        return definition.clone();
    };
    let (open, close) = (using + open, using + close);
    let columns: Vec<String> = split_top_level(&definition[open + 1..close])
        .into_iter()
        .enumerate()
        .map(|(ix, column)| match index.opclasses.get(ix) {
            Some(opclass) if !opclass.is_empty() => {
                let mut head = column.as_str();
                let mut tail = String::new();
                for suffix in [" NULLS FIRST", " NULLS LAST", " DESC", " ASC"] {
                    if let Some(rest) = head.strip_suffix(suffix) {
                        tail = format!("{suffix}{tail}");
                        head = rest;
                    }
                }
                format!("{head} {opclass}{tail}")
            }
            _ => column,
        })
        .collect();
    format!(
        "{}({}){}",
        &definition[..open],
        columns.join(", "),
        &definition[close + 1..]
    )
}

/// `text` split at the commas outside parentheses and quotes.
fn split_top_level(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let (mut depth, mut quote) = (0, None);
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(String::new());
                continue;
            }
            _ => {}
        }
        parts.last_mut().expect("never empty").push(c);
    }
    parts
        .into_iter()
        .map(|part| part.trim().to_owned())
        .collect()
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

/// A template to add a column, after a blank line as Aqua Data Studio
/// writes it.
pub fn alter(def: &TableDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    format!(
        "\nALTER TABLE {}\n{}ADD COLUMN <COLUMN_NAME> <DATATYPE>",
        s.table, s.indent
    )
}

pub fn drop(def: &TableDef, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    format!("DROP TABLE {exists}{}", s.table)
}

/// `SELECT(level), INSERT(level)`.
fn column_privileges<'a>(
    s: &Script,
    column: &str,
    privileges: impl Iterator<Item = &'a Privilege>,
) -> String {
    let column = s.name(column);
    privileges
        .map(|p| format!("{}({column})", p.keyword()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A GRANT per column and grantee, and another for what is granted with
/// grant option; then what is granted on the whole table.
pub fn grant(def: &TableDef, o: &ScriptOptions, privileges: &[ColumnPrivilege]) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    for (column, to, map) in by_column(privileges) {
        let to = grantee(to, o.quote);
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
    let none = BTreeMap::new();
    for g in &def.grants {
        let to = grantee(&g.grantee, o.quote);
        statements.extend(grant_changes(&s.table, &to, &none, &g.privileges));
    }
    statements
}

/// The GRANTs a CREATE script ends with: those to others than the owner,
/// who has every privilege on what it creates.
fn grants_on_create(
    def: &TableDef,
    o: &ScriptOptions,
    privileges: &[ColumnPrivilege],
) -> Vec<String> {
    let others: Vec<ColumnPrivilege> = privileges
        .iter()
        .filter(|p| p.grantee != def.owner)
        .cloned()
        .collect();
    grant(def, o, &others)
}

/// A REVOKE per column and grantee; then what is granted on the whole table.
pub fn revoke(def: &TableDef, o: &ScriptOptions, privileges: &[ColumnPrivilege]) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements: Vec<String> = by_column(privileges)
        .into_iter()
        .map(|(column, from, map)| {
            format!(
                "REVOKE {} ON {} FROM {}",
                column_privileges(&s, column, map.keys()),
                s.table,
                grantee(from, o.quote)
            )
        })
        .collect();
    let none = BTreeMap::new();
    for g in &def.grants {
        let from = grantee(&g.grantee, o.quote);
        statements.extend(grant_changes(&s.table, &from, &g.privileges, &none));
    }
    statements
}

/// CREATE TABLE with its primary key, then the other constraints and the
/// owner. `full` adds storage, comments, indexes, triggers and the GRANTs;
/// the options can add the GRANTs to the plain one too.
pub fn create(
    def: &TableDef,
    o: &ScriptOptions,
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
        .map(|c| format!("{}{:width$}    {}", s.indent, s.name(&c.name), s.column(c)))
        .collect();
    let (key, others): (Vec<_>, Vec<_>) = def
        .constraints
        .iter()
        .partition(|c| c.kind == ConstraintKind::PrimaryKey);
    elements.extend(
        key.iter()
            .filter_map(|c| s.primary_key(c))
            .map(|sql| format!("{}{sql}", s.indent)),
    );
    let temporary = if def.temporary { "TEMPORARY " } else { "" };
    // Laid out as Aqua Data Studio writes it.
    let mut create = format!(
        "CREATE {temporary}TABLE {}  (\n{}\n)",
        s.table,
        elements.join(",\n")
    );
    if full.is_some() {
        match def.storage_parameters.trim() {
            "" => create.push_str("\nWITHOUT OIDS"),
            parameters => create.push_str(&format!("\nWITH ({parameters})")),
        }
        if !def.tablespace.is_empty() {
            create.push_str(&format!("\nTABLESPACE {}", s.name(&def.tablespace)));
        }
    }
    statements.push(create);

    statements.extend(others.into_iter().filter_map(|c| s.add_constraint(c)));
    if !def.owner.is_empty() {
        statements.push(format!(
            "ALTER TABLE {} OWNER TO {}",
            s.table,
            s.name(&def.owner)
        ));
    }
    if let Some(extras) = full {
        if !def.comment.is_empty() {
            statements.push(format!(
                "COMMENT ON TABLE {} IS {}",
                s.table,
                literal(&def.comment)
            ));
        }
        for c in s.columns().filter(|c| !c.comment.is_empty()) {
            statements.push(format!(
                "COMMENT ON COLUMN {}.{} IS {}",
                s.table,
                s.name(&c.name),
                literal(&c.comment)
            ));
        }
        for c in def.constraints.iter().filter(|c| !c.comment.is_empty()) {
            statements.push(format!(
                "COMMENT ON CONSTRAINT {} ON {} IS {}",
                s.name(&c.name),
                s.table,
                literal(&c.comment)
            ));
        }
        statements.extend(extras.indexes.iter().map(|sql| index(sql, &s.indent)));
        statements.extend(extras.triggers.iter().cloned());
    }
    if o.grants || full.is_some() {
        statements.extend(grants_on_create(def, o, privileges));
    }
    // So is the plain script's blank first line.
    if full.is_none() {
        statements[0].insert(0, '\n');
    }
    statements
}

/// CREATE MATERIALIZED VIEW with the server's `query`, then its owner,
/// indexes and comments; the options can add the GRANTs.
pub fn create_materialized_view(
    def: &TableDef,
    query: &str,
    populated: bool,
    indexes: &[Index],
    o: &ScriptOptions,
    privileges: &[ColumnPrivilege],
) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop_materialized_view(def, o));
    }
    let mut create = format!("CREATE MATERIALIZED VIEW {}", s.table);
    if !def.storage_parameters.trim().is_empty() {
        create.push_str(&format!("\nWITH ({})", def.storage_parameters.trim()));
    }
    if !def.tablespace.is_empty() {
        create.push_str(&format!("\nTABLESPACE {}", s.name(&def.tablespace)));
    }
    let query = trimmed(query);
    let data = if populated {
        "WITH DATA"
    } else {
        "WITH NO DATA"
    };
    create.push_str(&format!("\nAS\n{query}\n{data}"));
    statements.push(create);
    if !def.owner.is_empty() {
        statements.push(format!(
            "ALTER MATERIALIZED VIEW {} OWNER TO {}",
            s.table,
            s.name(&def.owner)
        ));
    }
    statements.extend(indexes.iter().map(|i| index(i, &s.indent)));
    statements.extend(comments(&s, "MATERIALIZED VIEW"));
    if o.grants {
        statements.extend(grants_on_create(def, o, privileges));
    }
    statements
}

pub fn drop_materialized_view(def: &TableDef, o: &ScriptOptions) -> String {
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    format!(
        "DROP MATERIALIZED VIEW {exists}{}",
        Script::new(def, o).table
    )
}

/// CREATE [OR REPLACE] VIEW with the server's `query`, then its owner and
/// comments; the options can add the GRANTs.
pub fn create_view(
    def: &TableDef,
    query: &str,
    replace: bool,
    o: &ScriptOptions,
    privileges: &[ColumnPrivilege],
) -> Vec<String> {
    let s = Script::new(def, o);
    let mut statements = Vec::new();
    if o.drop_first && !replace {
        statements.push(drop_view(def, o));
    }
    let mut create = format!(
        "CREATE {}VIEW {}",
        if replace { "OR REPLACE " } else { "" },
        s.table
    );
    if !def.storage_parameters.trim().is_empty() {
        create.push_str(&format!("\nWITH ({})", def.storage_parameters.trim()));
    }
    create.push_str(&format!("\nAS\n{}", trimmed(query)));
    statements.push(create);
    if !def.owner.is_empty() {
        statements.push(format!(
            "ALTER VIEW {} OWNER TO {}",
            s.table,
            s.name(&def.owner)
        ));
    }
    statements.extend(comments(&s, "VIEW"));
    if o.grants {
        statements.extend(grants_on_create(def, o, privileges));
    }
    statements
}

pub fn drop_view(def: &TableDef, o: &ScriptOptions) -> String {
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    format!("DROP VIEW {exists}{}", Script::new(def, o).table)
}

/// The comments of a view of `kind` and of its columns.
fn comments(s: &Script, kind: &str) -> Vec<String> {
    let mut statements = Vec::new();
    if !s.def.comment.is_empty() {
        statements.push(format!(
            "COMMENT ON {kind} {} IS {}",
            s.table,
            literal(&s.def.comment)
        ));
    }
    for c in s.columns().filter(|c| !c.comment.is_empty()) {
        statements.push(format!(
            "COMMENT ON COLUMN {}.{} IS {}",
            s.table,
            s.name(&c.name),
            literal(&c.comment)
        ));
    }
    statements
}

fn trimmed(query: &str) -> &str {
    query.trim_end().trim_end_matches(';').trim_end()
}

/// `ALTER TABLE … ADD CONSTRAINT` for the table's constraint `name`, a
/// NOT NULL one too; `None` when the table has no such constraint.
pub fn create_constraint(def: &TableDef, name: &str, o: &ScriptOptions) -> Option<Vec<String>> {
    let s = Script::new(def, o);
    let create = match def.constraints.iter().find(|c| c.name == name) {
        Some(constraint) => s.add_constraint(constraint)?,
        None => {
            let column = def.columns.iter().find(|c| c.not_null_name == name)?;
            format!(
                "ALTER TABLE {}\n{i}ADD CONSTRAINT {}\n{i}NOT NULL {}",
                s.table,
                s.name(name),
                s.name(&column.name),
                i = s.indent
            )
        }
    };
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop_constraint(def, name, o));
    }
    statements.push(create);
    Some(statements)
}

/// Also drops what depends on the constraint, such as other tables'
/// foreign keys on a primary key.
pub fn drop_constraint(def: &TableDef, name: &str, o: &ScriptOptions) -> String {
    let s = Script::new(def, o);
    format!(
        "ALTER TABLE {}\n{}DROP CONSTRAINT {} CASCADE",
        s.table,
        s.indent,
        s.name(name)
    )
}

/// The server's CREATE INDEX, laid out like in CREATE (Full). `full` adds
/// the default operator classes, the tablespace and the comment.
pub fn create_index(def: &IndexDef, o: &ScriptOptions, full: bool) -> Vec<String> {
    let indent = " ".repeat(o.indent);
    let mut statements = Vec::new();
    if o.drop_first {
        statements.push(drop_index(def, o));
    }
    let source = Index {
        definition: def.definition.clone(),
        opclasses: if full {
            def.opclasses.clone()
        } else {
            Vec::new()
        },
    };
    let mut create = index(&source, &indent);
    if full && !def.tablespace.is_empty() {
        let tablespace = format!(
            "\n{indent}TABLESPACE {}",
            ddl::name(&def.tablespace, o.quote)
        );
        match create.find(&format!("\n{indent}WHERE ")) {
            Some(at) => create.insert_str(at, &tablespace),
            None => create.push_str(&tablespace),
        }
    }
    statements.push(create);
    if full && !def.comment.is_empty() {
        statements.push(format!(
            "COMMENT ON INDEX {} IS {}",
            qualified(&def.schema, &def.name, o.quote),
            literal(&def.comment)
        ));
    }
    statements
}

pub fn drop_index(def: &IndexDef, o: &ScriptOptions) -> String {
    let schema = if o.qualify { def.schema.as_str() } else { "" };
    format!("DROP INDEX {}", qualified(schema, &def.name, o.quote))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::Grant;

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

    fn column(name: &str, data_type: &str) -> ColumnDef {
        ColumnDef {
            original: Some(name.into()),
            name: name.into(),
            data_type: data_type.into(),
            nullable: false,
            not_null_name: format!("alerts_{name}_not_null"),
            ..Default::default()
        }
    }

    fn alerts() -> TableDef {
        TableDef {
            schema: "hydro".into(),
            name: "alerts".into(),
            columns: vec![
                ColumnDef {
                    sequence: "hydro.alert_number_seq".into(),
                    ..column("alert_no", "serial")
                },
                ColumnDef {
                    type_schema: "hydro".into(),
                    ..column("level", "alert_level")
                },
                ColumnDef {
                    default: "false".into(),
                    ..column("acknowledged", "boolean")
                },
                ColumnDef {
                    default: "GENERATED ALWAYS AS ((level)::text) STORED".into(),
                    nullable: true,
                    not_null_name: String::new(),
                    ..column("label", "text")
                },
            ],
            constraints: vec![
                ConstraintDef {
                    name: "alerts_pkey".into(),
                    kind: ConstraintKind::PrimaryKey,
                    columns: vec!["alert_no".into()],
                    definition: "PRIMARY KEY (alert_no)".into(),
                    ..Default::default()
                },
                ConstraintDef {
                    name: "alerts_station_id_fkey".into(),
                    kind: ConstraintKind::ForeignKey,
                    columns: vec!["station_id".into()],
                    ref_schema: "hydro".into(),
                    ref_table: "stations".into(),
                    ref_columns: vec!["station_id".into()],
                    definition: "FOREIGN KEY (station_id) REFERENCES hydro.stations(station_id) \
                                 ON DELETE CASCADE"
                        .into(),
                    ..Default::default()
                },
                ConstraintDef {
                    name: "alerts_level_check".into(),
                    kind: ConstraintKind::Check,
                    check: "level <> 'none'".into(),
                    definition: "CHECK ((level <> 'none'))".into(),
                    comment: "Some level".into(),
                    ..Default::default()
                },
            ],
            owner: "postgres".into(),
            tablespace: "pg_default".into(),
            grants: vec![Grant {
                grantee: "analyst".into(),
                privileges: [(Privilege::Select, false)].into_iter().collect(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn data_scripts() {
        let def = alerts();
        let o = options();
        assert_eq!(select_all(&def, &o), "SELECT *\nFROM hydro.alerts");
        assert_eq!(
            select(&def, &o),
            "SELECT alert_no, level, acknowledged, label\nFROM hydro.alerts"
        );
        let formatted = ScriptOptions {
            format_select: true,
            qualify: false,
            ..options()
        };
        assert_eq!(
            select(&def, &formatted),
            "SELECT\n    alert_no,\n    level,\n    acknowledged,\n    label\nFROM alerts"
        );
        assert_eq!(
            insert(&def, &o),
            "INSERT INTO hydro.alerts(alert_no, level, acknowledged)\n    \
             VALUES(<alert_no>, <level>, <acknowledged>)"
        );
        assert_eq!(
            update(&def, &o),
            "UPDATE hydro.alerts\nSET level = <level>,\n    acknowledged = <acknowledged>\n\
             WHERE alert_no = <alert_no>"
        );
        assert_eq!(
            delete(&def, &o),
            "DELETE FROM hydro.alerts\nWHERE alert_no = <alert_no>"
        );
        assert_eq!(
            alter(&def, &o),
            "\nALTER TABLE hydro.alerts\n    ADD COLUMN <COLUMN_NAME> <DATATYPE>"
        );
        let mut keyless = def.clone();
        keyless.constraints.clear();
        assert_eq!(
            delete(&keyless, &o),
            "DELETE FROM hydro.alerts\nWHERE <condition>"
        );
    }

    #[test]
    fn create_and_drop_scripts() {
        let def = alerts();
        let o = options();
        assert_eq!(
            create(&def, &o, None, &[]),
            [
                "\nCREATE TABLE hydro.alerts  (\n    \
                 alert_no        serial NOT NULL,\n    \
                 level           hydro.alert_level NOT NULL,\n    \
                 acknowledged    boolean NOT NULL DEFAULT false,\n    \
                 label           text GENERATED ALWAYS AS ((level)::text) STORED,\n    \
                 PRIMARY KEY(alert_no)\n)",
                "ALTER TABLE hydro.alerts\n    \
                 ADD CONSTRAINT alerts_station_id_fkey\n    \
                 FOREIGN KEY(station_id)\n    \
                 REFERENCES hydro.stations(station_id)\n    \
                 MATCH SIMPLE\n    \
                 ON DELETE CASCADE\n    \
                 ON UPDATE NO ACTION",
                "ALTER TABLE hydro.alerts\n    \
                 ADD CONSTRAINT alerts_level_check\n    \
                 CHECK (level <> 'none')",
                "ALTER TABLE hydro.alerts OWNER TO postgres",
            ]
        );
        let extras = Extras {
            indexes: vec![Index {
                definition:
                    "CREATE INDEX alerts_open ON hydro.alerts USING btree (alert_no) WHERE (NOT x)"
                        .into(),
                opclasses: vec!["int4_ops".into()],
            }],
            triggers: vec![],
        };
        let full = create(&def, &o, Some(&extras), &[]);
        assert!(
            full[0].starts_with("CREATE TABLE hydro.alerts  ("),
            "{}",
            full[0]
        );
        assert!(
            full[0].ends_with("\n)\nWITHOUT OIDS\nTABLESPACE pg_default"),
            "{}",
            full[0]
        );
        // Full has the GRANTs whatever the options say.
        assert_eq!(
            full[4..],
            [
                "COMMENT ON CONSTRAINT alerts_level_check ON hydro.alerts IS 'Some level'",
                "CREATE INDEX alerts_open\n    ON hydro.alerts USING btree (alert_no int4_ops)\n    \
                 WHERE (NOT x)",
                "GRANT SELECT ON hydro.alerts TO analyst",
            ]
        );
        let granting = ScriptOptions {
            grants: true,
            ..options()
        };
        let privileges = privileges();
        let created = create(&def, &granting, None, &privileges);
        assert_eq!(
            created[created.len() - 2..],
            [
                "GRANT SELECT(level) ON hydro.alerts TO analyst",
                "GRANT SELECT ON hydro.alerts TO analyst",
            ]
        );
        let mut renamed = def.clone();
        renamed.constraints[0].name = "alerts_key".into();
        assert!(
            create(&renamed, &o, None, &[])[0]
                .ends_with("CONSTRAINT alerts_key PRIMARY KEY(alert_no)\n)")
        );
        let mut stored = def.clone();
        stored.storage_parameters = "fillfactor=70".into();
        let full = create(&stored, &o, Some(&Extras::default()), &[]);
        assert!(full[0].ends_with("\n)\nWITH (fillfactor=70)\nTABLESPACE pg_default"));
        let dropping = ScriptOptions {
            drop_first: true,
            conditional_drop: true,
            ..options()
        };
        assert_eq!(
            create(&def, &dropping, None, &[])[0],
            "\nDROP TABLE IF EXISTS hydro.alerts"
        );
        let mut def = def;
        def.grants[0].privileges.insert(Privilege::Delete, false);
        assert_eq!(
            grant(&def, &o, &privileges),
            [
                "GRANT SELECT(alert_no), INSERT(alert_no) ON hydro.alerts TO analyst",
                "GRANT UPDATE(alert_no) ON hydro.alerts TO analyst WITH GRANT OPTION",
                "GRANT SELECT(level) ON hydro.alerts TO analyst",
                "GRANT SELECT, DELETE ON hydro.alerts TO analyst",
            ]
        );
        assert_eq!(
            revoke(&def, &o, &privileges),
            [
                "REVOKE SELECT(alert_no), INSERT(alert_no), UPDATE(alert_no) ON hydro.alerts FROM analyst",
                "REVOKE SELECT(level) ON hydro.alerts FROM analyst",
                "REVOKE SELECT, DELETE ON hydro.alerts FROM analyst",
            ]
        );
    }

    fn privileges() -> Vec<ColumnPrivilege> {
        let privilege = |column: &str, privilege, grantable| ColumnPrivilege {
            column: column.into(),
            grantee: "analyst".into(),
            privilege,
            grantable,
        };
        vec![
            privilege("alert_no", Privilege::Select, false),
            privilege("alert_no", Privilege::Insert, false),
            privilege("alert_no", Privilege::Update, true),
            privilege("level", Privilege::Select, false),
        ]
    }

    #[test]
    fn materialized_views() {
        let def = TableDef {
            schema: "hydro".into(),
            name: "daily_summary".into(),
            owner: "postgres".into(),
            tablespace: "pg_default".into(),
            comment: "Per day".into(),
            ..Default::default()
        };
        let index = Index {
            definition: "CREATE UNIQUE INDEX daily_summary_key ON hydro.daily_summary USING btree \
                         (station_id, day)"
                .into(),
            opclasses: vec!["int4_ops".into(), "date_ops".into()],
        };
        assert_eq!(
            create_materialized_view(
                &def,
                " SELECT station_id,\n    count(*) AS readings\n   FROM measurements\n  GROUP BY station_id;",
                true,
                &[index],
                &options(),
                &[],
            ),
            [
                "CREATE MATERIALIZED VIEW hydro.daily_summary\nTABLESPACE pg_default\nAS\n \
                 SELECT station_id,\n    count(*) AS readings\n   FROM measurements\n  \
                 GROUP BY station_id\nWITH DATA",
                "ALTER MATERIALIZED VIEW hydro.daily_summary OWNER TO postgres",
                "CREATE UNIQUE INDEX daily_summary_key\n    ON hydro.daily_summary USING btree \
                 (station_id int4_ops, day date_ops)",
                "COMMENT ON MATERIALIZED VIEW hydro.daily_summary IS 'Per day'",
            ]
        );
        assert_eq!(
            drop_materialized_view(&def, &options()),
            "DROP MATERIALIZED VIEW hydro.daily_summary"
        );
    }

    #[test]
    fn views() {
        let def = TableDef {
            schema: "hydro".into(),
            name: "open_alerts".into(),
            owner: "postgres".into(),
            storage_parameters: "check_option=local".into(),
            comment: "Unresolved".into(),
            columns: vec![ColumnDef {
                name: "level".into(),
                comment: "In cm".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let query = " SELECT level\n   FROM alerts;";
        let mut o = options();
        o.drop_first = true;
        assert_eq!(
            create_view(&def, query, false, &o, &[]),
            [
                "DROP VIEW hydro.open_alerts",
                "CREATE VIEW hydro.open_alerts\nWITH (check_option=local)\nAS\n SELECT level\n   \
                 FROM alerts",
                "ALTER VIEW hydro.open_alerts OWNER TO postgres",
                "COMMENT ON VIEW hydro.open_alerts IS 'Unresolved'",
                "COMMENT ON COLUMN hydro.open_alerts.level IS 'In cm'",
            ]
        );
        assert!(
            create_view(&def, query, true, &o, &[])[0]
                .starts_with("CREATE OR REPLACE VIEW hydro.open_alerts\n")
        );
        o.conditional_drop = true;
        assert_eq!(drop_view(&def, &o), "DROP VIEW IF EXISTS hydro.open_alerts");
    }

    #[test]
    fn index_operator_classes() {
        let index = |definition: &str, opclasses: &[&str]| Index {
            definition: definition.into(),
            opclasses: opclasses.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(
            with_opclasses(&index(
                "CREATE INDEX ix ON t USING btree (a DESC NULLS LAST, b text_pattern_ops, \
                 ((c + 1)), lower(\"D, e\")) INCLUDE (f) WHERE (g > 0)",
                &["text_ops", "", "int4_ops", "text_ops"]
            )),
            "CREATE INDEX ix ON t USING btree (a text_ops DESC NULLS LAST, b text_pattern_ops, \
             ((c + 1)) int4_ops, lower(\"D, e\") text_ops) INCLUDE (f) WHERE (g > 0)"
        );
    }

    #[test]
    fn constraint_scripts() {
        let def = alerts();
        let o = options();
        assert_eq!(
            create_constraint(&def, "alerts_pkey", &o).unwrap(),
            [
                "ALTER TABLE hydro.alerts\n    ADD CONSTRAINT alerts_pkey\n    PRIMARY KEY (alert_no)"
            ]
        );
        assert_eq!(
            create_constraint(&def, "alerts_level_not_null", &o).unwrap(),
            [
                "ALTER TABLE hydro.alerts\n    ADD CONSTRAINT alerts_level_not_null\n    NOT NULL level"
            ]
        );
        assert_eq!(create_constraint(&def, "no_such_constraint", &o), None);
        assert_eq!(
            drop_constraint(&def, "alerts_pkey", &o),
            "ALTER TABLE hydro.alerts\n    DROP CONSTRAINT alerts_pkey CASCADE"
        );
    }

    #[test]
    fn index_scripts() {
        let def = IndexDef {
            schema: "hydro".into(),
            name: "alerts_open".into(),
            table: "alerts".into(),
            definition: "CREATE INDEX alerts_open ON hydro.alerts USING btree (station_id) \
                         WHERE (NOT acknowledged)"
                .into(),
            opclasses: vec!["int4_ops".into()],
            ..Default::default()
        };
        let o = options();
        assert_eq!(
            create_index(&def, &o, false),
            [
                "CREATE INDEX alerts_open\n    ON hydro.alerts USING btree (station_id)\n    WHERE (NOT acknowledged)"
            ]
        );
        assert_eq!(
            create_index(&def, &o, true),
            [
                "CREATE INDEX alerts_open\n    ON hydro.alerts USING btree (station_id int4_ops)\n    WHERE (NOT acknowledged)"
            ]
        );
        let stored = IndexDef {
            tablespace: "fast".into(),
            comment: "Open".into(),
            ..def.clone()
        };
        assert_eq!(
            create_index(&stored, &o, true),
            [
                "CREATE INDEX alerts_open\n    ON hydro.alerts USING btree (station_id int4_ops)\n    TABLESPACE fast\n    WHERE (NOT acknowledged)",
                "COMMENT ON INDEX hydro.alerts_open IS 'Open'"
            ]
        );
        assert_eq!(drop_index(&def, &o), "DROP INDEX hydro.alerts_open");
        let unqualified = ScriptOptions {
            qualify: false,
            drop_first: true,
            ..options()
        };
        assert_eq!(
            create_index(&def, &unqualified, false)[0],
            "DROP INDEX alerts_open"
        );
    }

    #[test]
    fn foreign_key_clauses() {
        let clauses = ForeignKeyClauses::parse(
            " MATCH FULL ON UPDATE SET NULL (a) ON DELETE SET DEFAULT DEFERRABLE INITIALLY DEFERRED",
        );
        assert_eq!(clauses.matching, "FULL");
        assert_eq!(clauses.on_update, "SET NULL (a)");
        assert_eq!(clauses.on_delete, "SET DEFAULT");
        assert_eq!(
            clauses.rest.as_deref(),
            Some("DEFERRABLE INITIALLY DEFERRED")
        );
        let defaults = ForeignKeyClauses::parse("");
        assert_eq!(
            (
                defaults.matching.as_str(),
                defaults.on_update.as_str(),
                defaults.on_delete.as_str()
            ),
            ("SIMPLE", "NO ACTION", "NO ACTION")
        );
    }
}
