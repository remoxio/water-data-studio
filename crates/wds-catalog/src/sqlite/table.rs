//! SQLite tables as the table form edits them, read from the statement that
//! made them. SQLite alters a table only by renaming it or a column, adding
//! a column at the end or dropping one no key holds; any other change makes
//! the table again: a new one, the rows copied into it, the old one dropped
//! and the new one renamed, then the table's indexes and triggers made
//! again. The rename runs with `legacy_alter_table`, which lets it pass the
//! views that named the dropped table. A virtual table keeps its USING
//! clause as written, in `elements`; Alter only renames it.

use super::ddl::{self, tokens_from};
use crate::Quote;
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, TableDef};

/// One row: the statement that made the table. Takes the database and the
/// table. SQLite's own schema table, and other databases' tables, have none
/// kept: one is made of their columns.
pub const TABLE: &str = "\
select sql from sqlite_schema where ?1 = 'main' and type = 'table' and name = ?2
union all
select 'CREATE TABLE \"' || replace(?2, '\"', '\"\"') || '\" (' || cols || ')' from (
  select group_concat('\"' || replace(name, '\"', '\"\"') || '\" ' || type, ', ') as cols
  from pragma_table_xinfo(?2, ?1))
where cols is not null
  and not exists (select 1 from sqlite_schema where ?1 = 'main' and type = 'table' and name = ?2)";

/// The statements of the table's indexes and triggers. Takes the database
/// and the table.
pub const DEPENDENTS: &str = "\
select sql from sqlite_schema
where ?1 = 'main' and type in ('index', 'trigger') and tbl_name = ?2 and sql is not null
order by type, name";

/// What starts a column's constraint, which ends its type.
const COLUMN_CONSTRAINTS: &[&str] = &[
    "CONSTRAINT",
    "PRIMARY",
    "NOT",
    "NULL",
    "UNIQUE",
    "CHECK",
    "DEFAULT",
    "COLLATE",
    "REFERENCES",
    "GENERATED",
    "AS",
];

/// The tokens of one text.
struct Words<'a> {
    text: &'a str,
    spans: Vec<(usize, usize)>,
}

impl<'a> Words<'a> {
    fn of(text: &'a str) -> Self {
        Self {
            text,
            spans: tokens_from(text, 0).collect(),
        }
    }

    fn len(&self) -> usize {
        self.spans.len()
    }

    fn get(&self, at: usize) -> Option<&'a str> {
        self.spans
            .get(at)
            .map(|&(start, end)| &self.text[start..end])
    }

    fn is(&self, at: usize, keyword: &str) -> bool {
        self.get(at)
            .is_some_and(|w| w.eq_ignore_ascii_case(keyword))
    }

    /// The text of words `from..to`, as written.
    fn join(&self, from: usize, to: usize) -> &'a str {
        let to = to.min(self.len());
        if from >= to {
            return "";
        }
        &self.text[self.spans[from].0..self.spans[to - 1].1]
    }

    /// The text inside the `(` at `at` and its `)`, and the word after it.
    fn parenthesized(&self, at: usize) -> (&'a str, usize) {
        let mut depth = 0;
        for ix in at..self.len() {
            match self.get(ix) {
                Some("(") => depth += 1,
                Some(")") => {
                    depth -= 1;
                    if depth == 0 {
                        return (self.join(at + 1, ix), ix + 1);
                    }
                }
                _ => {}
            }
        }
        (self.join(at + 1, self.len()), self.len())
    }

    /// A name list in parentheses at `at`, without quotes, and the word
    /// after it.
    fn names(&self, at: usize) -> (Vec<String>, usize) {
        let (inside, next) = self.parenthesized(at);
        let names = split(inside)
            .into_iter()
            .filter_map(|item| Words::of(item).get(0).map(ddl::unquoted))
            .collect();
        (names, next)
    }
}

/// `text` split at its commas outside parentheses.
fn split(text: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let (mut depth, mut from) = (0, 0);
    for (start, end) in tokens_from(text, 0) {
        match &text[start..end] {
            "(" => depth += 1,
            ")" => depth -= 1,
            "," if depth == 0 => {
                items.push(text[from..start].trim());
                from = end;
            }
            _ => {}
        }
    }
    items.push(text[from..].trim());
    items.retain(|item| !item.is_empty());
    items
}

/// A declared type split as the form edits it: "varchar(60)" has the
/// length 60, "decimal(7, 1)" the precision 7 and scale 1.
fn split_type(declared: &str) -> (String, String, String, String) {
    let Some(open) = declared.find('(') else {
        return (
            declared.trim().to_owned(),
            String::new(),
            String::new(),
            String::new(),
        );
    };
    let base = declared[..open].trim().to_owned();
    let inside = declared[open + 1..].trim_end().trim_end_matches(')');
    let numbers: Vec<&str> = inside.split(',').map(str::trim).collect();
    let numeric = ["DECIMAL", "NUMERIC"]
        .iter()
        .any(|t| base.eq_ignore_ascii_case(t));
    match numbers.as_slice() {
        [length] if !numeric => (base, (*length).to_owned(), String::new(), String::new()),
        [precision] => (base, String::new(), (*precision).to_owned(), String::new()),
        [precision, scale] => (
            base,
            String::new(),
            (*precision).to_owned(),
            (*scale).to_owned(),
        ),
        _ => (
            declared.trim().to_owned(),
            String::new(),
            String::new(),
            String::new(),
        ),
    }
}

/// What a foreign key says from its REFERENCES on; the word after it.
fn references(words: &Words, mut at: usize, key: &mut ConstraintDef) -> usize {
    at += 1;
    if let Some(table) = words.get(at) {
        key.ref_table = ddl::unquoted(table);
        at += 1;
    }
    if words.get(at) == Some("(") {
        let (columns, next) = words.names(at);
        key.ref_columns = columns;
        at = next;
    }
    loop {
        if words.is(at, "ON") {
            let event = words.get(at + 1).map(str::to_ascii_uppercase);
            let length = if words.is(at + 2, "SET") || words.is(at + 2, "NO") {
                2
            } else {
                1
            };
            let action = words.join(at + 2, at + 2 + length).to_ascii_uppercase();
            at += 2 + length;
            let action = if action == "NO ACTION" {
                String::new()
            } else {
                action
            };
            match event.as_deref() {
                Some("DELETE") => key.on_delete = action,
                Some("UPDATE") => key.on_update = action,
                _ => {}
            }
        } else if words.is(at, "MATCH") || (words.is(at, "NOT") && words.is(at + 1, "DEFERRABLE")) {
            at += 2;
        } else if words.is(at, "DEFERRABLE") {
            key.deferrable = true;
            at += 1;
            if words.is(at, "INITIALLY") {
                key.initially_deferred = words.is(at + 1, "DEFERRED");
                at += 2;
            }
        } else {
            return at;
        }
    }
}

/// The table a CREATE TABLE statement makes, as the form edits it.
pub fn parse(schema: &str, name: &str, statement: &str, dependents: Vec<String>) -> TableDef {
    let mut def = TableDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        dependents,
        ..TableDef::default()
    };
    let Some((_, after_name)) = ddl::created_name(statement) else {
        return def;
    };
    let Some(open) = tokens_from(statement, after_name).find(|&(s, e)| &statement[s..e] == "(")
    else {
        return def;
    };
    // A virtual table's columns are its module's arguments.
    if let Some((using, _)) = tokens_from(statement, after_name)
        .find(|&(s, e)| statement[s..e].eq_ignore_ascii_case("USING"))
    {
        def.elements = vec![statement[using..].trim().to_owned()];
    }
    let mut depth = 0;
    let mut close = statement.len();
    for (start, end) in tokens_from(statement, open.0) {
        match &statement[start..end] {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    close = start;
                    break;
                }
            }
            _ => {}
        }
    }
    def.suffix = statement[(close + 1).min(statement.len())..]
        .trim()
        .to_owned();
    for element in split(&statement[open.1..close]) {
        let words = Words::of(element);
        let first = words
            .get(0)
            .map(str::to_ascii_uppercase)
            .unwrap_or_default();
        if ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"].contains(&first.as_str()) {
            table_constraint(&words, &mut def);
        } else {
            column(&words, &mut def);
        }
    }
    def
}

fn column(words: &Words, def: &mut TableDef) {
    let Some(name) = words.get(0) else {
        return;
    };
    let name = ddl::unquoted(name);
    let mut at = 1;
    let mut depth = 0;
    while let Some(word) = words.get(at) {
        if depth == 0
            && COLUMN_CONSTRAINTS
                .iter()
                .any(|k| word.eq_ignore_ascii_case(k))
        {
            break;
        }
        match word {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ => {}
        }
        at += 1;
    }
    let (data_type, length, precision, scale) = split_type(words.join(1, at));
    let mut column = ColumnDef {
        original: Some(name.clone()),
        name: name.clone(),
        data_type,
        length,
        precision,
        scale,
        nullable: true,
        ..ColumnDef::default()
    };
    let mut constraint_name = String::new();
    while let Some(word) = words.get(at) {
        let named = std::mem::take(&mut constraint_name);
        let constraint = |kind| ConstraintDef {
            original: Some(named.clone()),
            name: named.clone(),
            kind,
            columns: vec![name.clone()],
            ..ConstraintDef::default()
        };
        match word.to_ascii_uppercase().as_str() {
            "CONSTRAINT" => {
                constraint_name = words.get(at + 1).map(ddl::unquoted).unwrap_or_default();
                at += 2;
            }
            "PRIMARY" => {
                at += 2;
                loop {
                    if words.is(at, "ASC") || words.is(at, "DESC") {
                        at += 1;
                    } else if words.is(at, "AUTOINCREMENT") {
                        column.options = "AUTOINCREMENT".into();
                        at += 1;
                    } else if words.is(at, "ON") && words.is(at + 1, "CONFLICT") {
                        at += 3;
                    } else {
                        break;
                    }
                }
                def.constraints.push(constraint(ConstraintKind::PrimaryKey));
            }
            "NOT" => {
                column.nullable = false;
                at += 2;
            }
            "UNIQUE" => {
                at += 1;
                def.constraints.push(constraint(ConstraintKind::Unique));
            }
            "CHECK" => {
                let (check, next) = words.parenthesized(at + 1);
                at = next;
                def.constraints.push(ConstraintDef {
                    check: check.to_owned(),
                    columns: Vec::new(),
                    ..constraint(ConstraintKind::Check)
                });
            }
            "DEFAULT" => {
                let from = at + 1;
                at = match words.get(from) {
                    Some("(") => words.parenthesized(from).1,
                    Some("-" | "+") => from + 2,
                    _ => from + 1,
                };
                column.default = words.join(from, at).to_owned();
            }
            "COLLATE" => {
                column.collation = words.get(at + 1).map(ddl::unquoted).unwrap_or_default();
                at += 2;
            }
            "REFERENCES" => {
                let mut key = constraint(ConstraintKind::ForeignKey);
                at = references(words, at, &mut key);
                def.constraints.push(key);
            }
            "GENERATED" | "AS" => {
                let from = at;
                while words.get(at).is_some_and(|w| w != "(") {
                    at += 1;
                }
                at = words.parenthesized(at).1;
                if words.is(at, "STORED") || words.is(at, "VIRTUAL") {
                    at += 1;
                }
                column.default = words.join(from, at).to_owned();
            }
            "ON" if words.is(at + 1, "CONFLICT") => at += 3,
            _ => at += 1,
        }
    }
    def.columns.push(column);
}

fn table_constraint(words: &Words, def: &mut TableDef) {
    let mut at = 0;
    let mut name = String::new();
    if words.is(0, "CONSTRAINT") {
        name = words.get(1).map(ddl::unquoted).unwrap_or_default();
        at = 2;
    }
    let mut constraint = ConstraintDef {
        original: Some(name.clone()),
        name,
        ..ConstraintDef::default()
    };
    if words.is(at, "PRIMARY") || words.is(at, "UNIQUE") {
        let primary = words.is(at, "PRIMARY");
        constraint.kind = if primary {
            ConstraintKind::PrimaryKey
        } else {
            ConstraintKind::Unique
        };
        constraint.columns = words.names(at + if primary { 2 } else { 1 }).0;
    } else if words.is(at, "CHECK") {
        constraint.kind = ConstraintKind::Check;
        constraint.check = words.parenthesized(at + 1).0.to_owned();
    } else if words.is(at, "FOREIGN") {
        constraint.kind = ConstraintKind::ForeignKey;
        let (columns, next) = words.names(at + 2);
        constraint.columns = columns;
        references(words, next, &mut constraint);
    } else {
        return;
    }
    def.constraints.push(constraint);
}

/// A column's type as declared, with its length or precision and scale.
fn declared(column: &ColumnDef) -> String {
    let base = column.data_type.trim();
    match (
        column.length.trim(),
        column.precision.trim(),
        column.scale.trim(),
    ) {
        (length, _, _) if !length.is_empty() => format!("{base}({length})"),
        (_, precision, "") if !precision.is_empty() => format!("{base}({precision})"),
        (_, precision, scale) if !precision.is_empty() => format!("{base}({precision}, {scale})"),
        _ => base.to_owned(),
    }
}

/// Whether the column's value is computed: its clause is in `default`.
fn generated(column: &ColumnDef) -> bool {
    let default = column.default.trim_start().to_ascii_uppercase();
    default.starts_with("GENERATED") || default.starts_with("AS ") || default.starts_with("AS(")
}

fn column_definition(column: &ColumnDef, autoincrement: bool, quote: Quote) -> String {
    let mut text = ddl::name(&column.name, quote);
    let data_type = declared(column);
    if !data_type.is_empty() {
        text.push_str(&format!(" {data_type}"));
    }
    if autoincrement {
        text.push_str(" PRIMARY KEY AUTOINCREMENT");
    }
    if !column.nullable {
        text.push_str(" NOT NULL");
    }
    let default = column.default.trim();
    if !default.is_empty() {
        if generated(column) {
            text.push_str(&format!(" {default}"));
        } else {
            text.push_str(&format!(" DEFAULT {default}"));
        }
    }
    if !column.collation.trim().is_empty() {
        text.push_str(&format!(
            " COLLATE {}",
            ddl::name(column.collation.trim(), quote)
        ));
    }
    text
}

fn constraint_definition(constraint: &ConstraintDef, quote: Quote) -> String {
    let list = |names: &[String]| {
        names
            .iter()
            .map(|n| ddl::name(n, quote))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let named = if constraint.name.trim().is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", ddl::name(constraint.name.trim(), quote))
    };
    let body = match constraint.kind {
        ConstraintKind::PrimaryKey => format!("PRIMARY KEY ({})", list(&constraint.columns)),
        ConstraintKind::Unique => format!("UNIQUE ({})", list(&constraint.columns)),
        ConstraintKind::Check => format!("CHECK ({})", constraint.check.trim()),
        ConstraintKind::ForeignKey => {
            let mut text = format!(
                "FOREIGN KEY ({}) REFERENCES {}",
                list(&constraint.columns),
                ddl::name(&constraint.ref_table, quote)
            );
            if !constraint.ref_columns.is_empty() {
                text.push_str(&format!(" ({})", list(&constraint.ref_columns)));
            }
            for (event, action) in [
                ("DELETE", &constraint.on_delete),
                ("UPDATE", &constraint.on_update),
            ] {
                if !action.is_empty() && action != "NO ACTION" {
                    text.push_str(&format!(" ON {event} {action}"));
                }
            }
            if constraint.deferrable {
                let initially = if constraint.initially_deferred {
                    "DEFERRED"
                } else {
                    "IMMEDIATE"
                };
                text.push_str(&format!(" DEFERRABLE INITIALLY {initially}"));
            }
            text
        }
        _ => constraint.definition.clone(),
    };
    format!("{named}{body}")
}

/// The one column a key makes AUTOINCREMENT: written with the column.
fn autoincremented(def: &TableDef) -> Option<&str> {
    let key = def
        .constraints
        .iter()
        .find(|c| c.kind == ConstraintKind::PrimaryKey && c.columns.len() == 1)?;
    let column = def.columns.iter().find(|c| c.name == key.columns[0])?;
    (column.options == "AUTOINCREMENT").then_some(column.name.as_str())
}

/// The table's CREATE TABLE, named `name`.
pub fn create(def: &TableDef, name: &str, quote: Quote) -> String {
    if let Some(using) = def.elements.first() {
        return format!("CREATE VIRTUAL TABLE {} {using}", ddl::name(name, quote));
    }
    let auto = autoincremented(def);
    let mut elements: Vec<String> = def
        .columns
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .map(|c| column_definition(c, auto == Some(c.name.as_str()), quote))
        .collect();
    elements.extend(
        def.constraints
            .iter()
            .filter(|c| !(c.kind == ConstraintKind::PrimaryKey && auto.is_some()))
            .map(|c| constraint_definition(c, quote)),
    );
    let temporary = if def.temporary { "TEMP " } else { "" };
    let mut statement = format!(
        "CREATE {temporary}TABLE {} (\n  {}\n)",
        ddl::name(name, quote),
        elements.join(",\n  ")
    );
    if !def.suffix.trim().is_empty() {
        statement.push_str(&format!(" {}", def.suffix.trim()));
    }
    statement
}

/// What a column is besides its name.
fn column_shape(c: &ColumnDef) -> (String, bool, &str, &str, &str) {
    (
        declared(c),
        c.nullable,
        c.default.trim(),
        c.collation.trim(),
        c.options.as_str(),
    )
}

/// What a constraint is, its columns named as `renamed` has them.
fn constraint_shape(c: &ConstraintDef, renamed: &dyn Fn(&str) -> String) -> String {
    let columns: Vec<String> = c.columns.iter().map(|n| renamed(n)).collect();
    format!(
        "{:?} {} {columns:?} {} {:?} {} {} {} {} {}",
        c.kind,
        c.name.trim(),
        c.ref_table,
        c.ref_columns,
        c.check.trim(),
        c.on_delete,
        c.on_update,
        c.deferrable,
        c.initially_deferred
    )
}

/// `statement` with each of its names in `renames` as the new one.
fn renamed_in(statement: &str, renames: &[(&str, &str)], quote: Quote) -> String {
    let mut out = String::with_capacity(statement.len());
    let mut at = 0;
    for (start, end) in tokens_from(statement, 0) {
        let word = &statement[start..end];
        if let Some((_, new)) = renames.iter().find(|(old, _)| {
            ddl::unquoted(word).eq_ignore_ascii_case(old) && !word.starts_with('\'')
        }) {
            out.push_str(&statement[at..start]);
            out.push_str(&ddl::name(new, quote));
            at = end;
        }
    }
    out.push_str(&statement[at..]);
    out
}

pub fn alter(old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
    let table = ddl::name(&old.name, quote);
    if !old.elements.is_empty() {
        return if old.name == new.name {
            Vec::new()
        } else {
            vec![format!(
                "ALTER TABLE {table} RENAME TO {}",
                ddl::name(&new.name, quote)
            )]
        };
    }
    let kept: Vec<(&ColumnDef, &ColumnDef)> = new
        .columns
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .filter_map(|c| {
            let original = c.original.as_deref()?;
            Some((old.columns.iter().find(|o| o.name == original)?, c))
        })
        .collect();
    let column_renames: Vec<(&str, &str)> = kept
        .iter()
        .filter(|(o, n)| o.name != n.name)
        .map(|(o, n)| (o.name.as_str(), n.name.as_str()))
        .collect();
    let renamed = |name: &str| {
        column_renames
            .iter()
            .find(|(old, _)| *old == name)
            .map_or_else(|| name.to_owned(), |(_, new)| (*new).to_owned())
    };
    let dropped: Vec<&ColumnDef> = old
        .columns
        .iter()
        .filter(|o| !kept.iter().any(|(k, _)| k.name == o.name))
        .collect();
    let added: Vec<&ColumnDef> = new
        .columns
        .iter()
        .filter(|c| !c.name.trim().is_empty() && c.original.is_none())
        .collect();

    // What ALTER TABLE does on its own.
    let in_order = {
        let positions: Vec<usize> = kept
            .iter()
            .filter_map(|(o, _)| old.columns.iter().position(|c| c.name == o.name))
            .collect();
        positions.windows(2).all(|w| w[0] < w[1])
            && new
                .columns
                .iter()
                .filter(|c| !c.name.trim().is_empty())
                .skip(kept.len())
                .all(|c| c.original.is_none())
    };
    let columns_kept = kept.iter().all(|(o, n)| column_shape(o) == column_shape(n));
    let mut old_constraints: Vec<String> = old
        .constraints
        .iter()
        .map(|c| constraint_shape(c, &renamed))
        .collect();
    let mut new_constraints: Vec<String> = new
        .constraints
        .iter()
        .map(|c| constraint_shape(c, &|n| n.to_owned()))
        .collect();
    old_constraints.sort();
    new_constraints.sort();
    let keys_hold = |column: &str| {
        old.constraints
            .iter()
            .any(|c| c.columns.iter().any(|n| n == column) || c.check.contains(column))
    };
    let simple = in_order
        && columns_kept
        && old_constraints == new_constraints
        && dropped.iter().all(|c| !keys_hold(&c.name))
        && added
            .iter()
            .all(|c| !generated(c) && (c.nullable || !c.default.trim().is_empty()))
        && old.suffix.trim() == new.suffix.trim()
        && old.temporary == new.temporary;

    // Renames first, either way: SQLite rewrites what names the table and
    // its columns, views too.
    let mut statements = Vec::new();
    if old.name != new.name {
        statements.push(format!(
            "ALTER TABLE {table} RENAME TO {}",
            ddl::name(&new.name, quote)
        ));
    }
    let table = ddl::name(&new.name, quote);
    for (old_name, new_name) in &column_renames {
        statements.push(format!(
            "ALTER TABLE {table} RENAME COLUMN {} TO {}",
            ddl::name(old_name, quote),
            ddl::name(new_name, quote)
        ));
    }
    if simple {
        for column in &dropped {
            statements.push(format!(
                "ALTER TABLE {table} DROP COLUMN {}",
                ddl::name(&column.name, quote)
            ));
        }
        for column in &added {
            statements.push(format!(
                "ALTER TABLE {table} ADD COLUMN {}",
                column_definition(column, false, quote)
            ));
        }
        return statements;
    }

    // Made again; its indexes and triggers too, which name it as it was.
    let building = format!("wds_new_{}", new.name);
    let copied: Vec<&str> = kept
        .iter()
        .filter(|(_, n)| !generated(n))
        .map(|(_, n)| n.name.as_str())
        .collect();
    let list = copied
        .iter()
        .map(|n| ddl::name(n, quote))
        .collect::<Vec<_>>()
        .join(", ");
    // Checks and computed columns name the columns as they were.
    let mut rebuilt = new.clone();
    for constraint in &mut rebuilt.constraints {
        constraint.check = renamed_in(&constraint.check, &column_renames, quote);
    }
    for column in rebuilt.columns.iter_mut().filter(|c| generated(c)) {
        column.default = renamed_in(&column.default, &column_renames, quote);
    }
    statements.push(create(&rebuilt, &building, quote));
    statements.push(format!(
        "INSERT INTO {} ({list})\nSELECT {list} FROM {table}",
        ddl::name(&building, quote),
    ));
    statements.push(format!("DROP TABLE {table}"));
    statements.push("PRAGMA legacy_alter_table = ON".into());
    statements.push(format!(
        "ALTER TABLE {} RENAME TO {table}",
        ddl::name(&building, quote),
    ));
    statements.push("PRAGMA legacy_alter_table = OFF".into());
    let mut renames = column_renames.clone();
    if old.name != new.name {
        renames.push((old.name.as_str(), new.name.as_str()));
    }
    statements.extend(
        old.dependents
            .iter()
            .map(|statement| renamed_in(statement, &renames, quote)),
    );
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATIONS: &str = "CREATE TABLE stations (
    station_id integer primary key autoincrement,
    code text not null,
    name varchar(60) not null collate nocase,
    level decimal(7, 1) default 0.0,
    status text not null default 'active',
    river_id integer not null references rivers (river_id) on delete cascade,
    label text generated always as (code || ' ' || name) virtual,
    constraint stations_code_uq unique (code),
    constraint stations_status_ck check (status in ('active', 'retired'))
) strict";

    fn stations() -> TableDef {
        parse(
            "main",
            "stations",
            STATIONS,
            vec!["CREATE INDEX stations_name on stations (lower(name))".into()],
        )
    }

    #[test]
    fn reads_a_table() {
        let def = stations();
        assert_eq!(def.suffix, "strict");
        let names: Vec<&str> = def.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "station_id",
                "code",
                "name",
                "level",
                "status",
                "river_id",
                "label"
            ]
        );
        let name = &def.columns[2];
        assert_eq!(
            (name.data_type.as_str(), name.length.as_str()),
            ("varchar", "60")
        );
        assert!(!name.nullable);
        assert_eq!(name.collation, "nocase");
        let level = &def.columns[3];
        assert_eq!((level.precision.as_str(), level.scale.as_str()), ("7", "1"));
        assert_eq!(level.default, "0.0");
        assert_eq!(def.columns[4].default, "'active'");
        assert_eq!(def.columns[0].options, "AUTOINCREMENT");
        assert_eq!(
            def.columns[6].default,
            "generated always as (code || ' ' || name) virtual"
        );
        let kinds: Vec<ConstraintKind> = def.constraints.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            [
                ConstraintKind::PrimaryKey,
                ConstraintKind::ForeignKey,
                ConstraintKind::Unique,
                ConstraintKind::Check
            ]
        );
        let key = &def.constraints[1];
        assert_eq!(
            (key.ref_table.as_str(), key.on_delete.as_str()),
            ("rivers", "CASCADE")
        );
        assert_eq!(def.constraints[3].check, "status in ('active', 'retired')");
    }

    #[test]
    fn writes_it_back() {
        let created = create(&stations(), "stations", Quote::Needed);
        assert!(
            created.starts_with(
                "CREATE TABLE stations (\n  station_id integer PRIMARY KEY AUTOINCREMENT,"
            ),
            "{created}"
        );
        assert!(
            created.contains("name varchar(60) NOT NULL COLLATE nocase,"),
            "{created}"
        );
        assert!(
            created.contains("label text generated always as (code || ' ' || name) virtual,"),
            "{created}"
        );
        assert!(
            created
                .contains("FOREIGN KEY (river_id) REFERENCES rivers (river_id) ON DELETE CASCADE"),
            "{created}"
        );
        assert!(created.ends_with(") strict"), "{created}");
        assert!(!created.contains("PRIMARY KEY (station_id)"), "{created}");
    }

    #[test]
    fn keeps_a_virtual_table_as_written() {
        let statement =
            "CREATE VIRTUAL TABLE station_search USING fts5(code, name, tokenize = 'unicode61')";
        let def = parse("main", "station_search", statement, Vec::new());
        assert_eq!(
            def.elements,
            ["USING fts5(code, name, tokenize = 'unicode61')"]
        );
        assert_eq!(create(&def, "station_search", Quote::Needed), statement);
        let renamed = TableDef {
            name: "search".into(),
            ..def.clone()
        };
        assert_eq!(
            alter(&def, &renamed, Quote::Needed),
            ["ALTER TABLE station_search RENAME TO search"]
        );
    }

    #[test]
    fn alters_what_alter_table_can() {
        let old = stations();
        let mut new = old.clone();
        new.columns[1].name = "station_code".into();
        new.columns.push(ColumnDef {
            name: "note".into(),
            data_type: "text".into(),
            nullable: true,
            ..ColumnDef::default()
        });
        new.constraints[2].columns = vec!["station_code".into()];
        assert_eq!(
            alter(&old, &new, Quote::Needed),
            [
                "ALTER TABLE stations RENAME COLUMN code TO station_code",
                "ALTER TABLE stations ADD COLUMN note text",
            ]
        );
    }

    #[test]
    fn makes_the_table_again_for_the_rest() {
        let old = stations();
        let mut new = old.clone();
        new.columns[2].length = "80".into();
        new.columns[1].name = "station_code".into();
        new.constraints[2].columns = vec!["station_code".into()];
        let statements = alter(&old, &new, Quote::Needed);
        assert_eq!(
            statements[0],
            "ALTER TABLE stations RENAME COLUMN code TO station_code"
        );
        assert!(
            statements[1].starts_with("CREATE TABLE wds_new_stations ("),
            "{statements:?}"
        );
        assert!(statements[1].contains("name varchar(80)"), "{statements:?}");
        assert_eq!(
            statements[2],
            "INSERT INTO wds_new_stations (station_id, station_code, name, level, status, river_id)\nSELECT station_id, station_code, name, level, status, river_id FROM stations"
        );
        assert_eq!(
            statements[3..7],
            [
                "DROP TABLE stations".to_owned(),
                "PRAGMA legacy_alter_table = ON".into(),
                "ALTER TABLE wds_new_stations RENAME TO stations".into(),
                "PRAGMA legacy_alter_table = OFF".into(),
            ]
        );
        assert_eq!(
            statements[7],
            "CREATE INDEX stations_name on stations (lower(name))"
        );
    }
}
