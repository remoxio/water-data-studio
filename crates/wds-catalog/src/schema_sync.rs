//! Schema Compare and Database Synchronization: the objects of two
//! databases matched by kind, schema and name, their differences, and the
//! script that makes the target like the source.
//!
//! Tables are changed in place from their definitions; other objects are
//! dropped and made again, or replaced where their CREATE replaces. What in
//! the target depends on an object that is dropped or whose columns change
//! is dropped first and made again after it.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::schema_script::{self, Phase};
use crate::scripts::Scripted;
use crate::table::{ConstraintDef, ConstraintKind, TableDef};
use crate::{Dialect, Folder, Quote};

/// An object as read from one database.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Defined {
    pub object: Scripted,
    /// Its CREATE statements, as Script Object writes them.
    pub create: Vec<String>,
    /// What drops it.
    pub drop: Vec<String>,
    /// A table's definition, which changes it in place.
    pub table: Option<TableDef>,
}

/// What the comparison looks at besides the definitions themselves.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub ignore_whitespace: bool,
    pub ignore_case: bool,
    pub grants: bool,
    pub comments: bool,
    pub owners: bool,
    pub storage: bool,
    /// Tables whose columns are in another order differ.
    pub column_order: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ignore_whitespace: true,
            ignore_case: false,
            grants: false,
            comments: true,
            owners: false,
            storage: false,
            column_order: false,
        }
    }
}

/// Each compared schema of the source, with the target's schema it is
/// compared with.
pub type Schemas = [(String, String)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Status {
    Different,
    OnlyInSource,
    OnlyInTarget,
    Identical,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Different => "Different",
            Status::OnlyInSource => "Only in source",
            Status::OnlyInTarget => "Only in target",
            Status::Identical => "Identical",
        }
    }
}

/// An object of either side or both, by its place among their objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub folder: Folder,
    pub source: Option<usize>,
    pub target: Option<usize>,
    pub status: Status,
}

/// Names match in any case where the server's do.
fn folds(dialect: Dialect) -> bool {
    matches!(
        dialect,
        Dialect::SqlServer | Dialect::MySql | Dialect::MariaDb
    )
}

fn fold(dialect: Dialect, name: &str) -> String {
    match folds(dialect) {
        true => name.to_lowercase(),
        false => name.to_owned(),
    }
}

/// The target schema `schema` of the source is compared with.
fn mapped<'a>(schemas: &'a Schemas, schema: &'a str) -> &'a str {
    schemas
        .iter()
        .find(|(source, _)| source == schema)
        .map_or(schema, |(_, target)| target)
}

type Key = (Folder, String, String, String);

fn key(dialect: Dialect, object: &Scripted, schema: &str) -> Key {
    (
        object.folder.unwrap_or(Folder::Tables),
        fold(dialect, schema),
        fold(dialect, &object.name),
        fold(dialect, &object.table),
    )
}

/// The objects of both sides, matched, in the source's order with those
/// only in the target after them.
pub fn compare(
    dialect: Dialect,
    source: &[Defined],
    target: &[Defined],
    schemas: &Schemas,
    options: &Options,
) -> Vec<Difference> {
    let mut targets: HashMap<Key, usize> = HashMap::new();
    for (ix, defined) in target.iter().enumerate() {
        targets.insert(key(dialect, &defined.object, &defined.object.schema), ix);
    }
    let mut matched = HashSet::new();
    let mut differences = Vec::new();
    for (ix, defined) in source.iter().enumerate() {
        let object = &defined.object;
        let schema = mapped(schemas, &object.schema);
        let folder = object.folder.unwrap_or(Folder::Tables);
        let found = targets.get(&key(dialect, object, schema)).copied();
        let status = match found {
            None => Status::OnlyInSource,
            Some(t) if same(dialect, defined, &target[t], schemas, options) => Status::Identical,
            Some(_) => Status::Different,
        };
        if let Some(t) = found {
            matched.insert(t);
        }
        differences.push(Difference {
            folder,
            source: Some(ix),
            target: found,
            status,
        });
    }
    for (ix, defined) in target.iter().enumerate() {
        if !matched.contains(&ix) {
            differences.push(Difference {
                folder: defined.object.folder.unwrap_or(Folder::Tables),
                source: None,
                target: Some(ix),
                status: Status::OnlyInTarget,
            });
        }
    }
    differences
}

fn same(
    dialect: Dialect,
    source: &Defined,
    target: &Defined,
    schemas: &Schemas,
    options: &Options,
) -> bool {
    let schema = mapped(schemas, &source.object.schema);
    if let (Some(s), Some(t)) = (&source.table, &target.table) {
        return normal_table(dialect, s, schema, schemas, options)
            == normal_table(dialect, t, &t.schema, &[], options);
    }
    let source_text = compared_text(&source.create, &source.object.schema, schema, options);
    let target_text = compared_text(&target.create, schema, schema, options);
    source_text == target_text
}

/// The statements as compared: without what the options leave out, with
/// the source's schema named as the target's.
fn compared_text(statements: &[String], from: &str, to: &str, options: &Options) -> String {
    let kept: Vec<String> = statements
        .iter()
        .filter(|sql| kept_statement(sql, options))
        .map(|sql| renamed(sql, from, to))
        .collect();
    let mut text = kept.join("\n");
    if options.ignore_whitespace {
        text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    if options.ignore_case {
        text = text.to_lowercase();
    }
    text
}

/// A statement the comparison looks at.
fn kept_statement(sql: &str, options: &Options) -> bool {
    let words: Vec<String> = schema_script::leading(sql)
        .split_whitespace()
        .take(6)
        .map(str::to_ascii_uppercase)
        .collect();
    let first = words.first().map(String::as_str).unwrap_or_default();
    let grant = matches!(first, "GRANT" | "REVOKE" | "DENY");
    let comment = (first == "COMMENT" && words.get(1).is_some_and(|w| w == "ON"))
        || words.iter().take(2).any(|w| w.contains("EXTENDEDPROPERTY"));
    let owner = first == "ALTER"
        && (sql.to_ascii_uppercase().contains(" OWNER TO ")
            || words.get(1).is_some_and(|w| w == "AUTHORIZATION"));
    !(grant && !options.grants || comment && !options.comments || owner && !options.owners)
}

/// `sql` with `from.` written as `to.`, as names may be quoted.
fn renamed(sql: &str, from: &str, to: &str) -> String {
    if from == to {
        return sql.to_owned();
    }
    let mut out = sql.to_owned();
    for (open, close) in [("\"", "\""), ("[", "]"), ("`", "`"), ("", "")] {
        out = out.replace(
            &format!("{open}{from}{close}."),
            &format!("{open}{to}{close}."),
        );
    }
    out
}

/// A table as compared: in the target's schema, without what the options
/// leave out, its columns by name unless their order counts.
fn normal_table(
    dialect: Dialect,
    def: &TableDef,
    schema: &str,
    schemas: &Schemas,
    options: &Options,
) -> TableDef {
    let mut def = def.clone();
    let from = def.schema.clone();
    def.schema = schema.to_owned();
    def.name = fold(dialect, &def.name);
    def.dependents.clear();
    if !options.owners {
        def.owner.clear();
    }
    if !options.grants {
        def.grants.clear();
    }
    if !options.comments {
        def.comment.clear();
    }
    if !options.storage {
        def.tablespace.clear();
        def.storage_parameters.clear();
        def.lob_tablespace.clear();
    }
    for column in &mut def.columns {
        column.original = None;
        column.name = fold(dialect, &column.name);
        if !options.comments {
            column.comment.clear();
            column.extended_properties.clear();
        }
        column.sequence = renamed(&column.sequence, &from, schema);
        if column.type_schema == from {
            column.type_schema = schema.to_owned();
        }
    }
    for constraint in &mut def.constraints {
        constraint.original = None;
        constraint.name = fold(dialect, &constraint.name);
        constraint.ref_schema = mapped(schemas, &constraint.ref_schema).to_owned();
        if !options.comments {
            constraint.comment.clear();
        }
        if !options.storage {
            constraint.tablespace.clear();
        }
        constraint.definition = renamed(&constraint.definition, &from, schema);
    }
    if !options.column_order {
        def.columns.sort_by(|a, b| a.name.cmp(&b.name));
    }
    def.constraints.sort_by(|a, b| a.name.cmp(&b.name));
    def
}

/// A difference's name as the grids and warnings show it.
pub fn label(defined: &Defined) -> String {
    let object = &defined.object;
    let name = match object.schema.is_empty() {
        true => object.name.clone(),
        false => format!("{}.{}", object.schema, object.name),
    };
    match object.table.is_empty() {
        true => name,
        false => format!("{name} [{}]", object.table),
    }
}

/// What to do with a column that becomes NOT NULL where rows may have no
/// value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fill {
    /// Rows with none get this SQL value first.
    Value(String),
    /// The column stays nullable in the target.
    AllowNull,
    /// As it is; the change fails when a row has no value.
    Leave,
}

/// A column that becomes NOT NULL in the target: an existing one, or a new
/// one without a default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotNull {
    /// The table's place among the target's objects.
    pub table: usize,
    pub column: String,
    pub added: bool,
}

/// The NOT NULL columns the chosen table changes make.
pub fn not_null(
    dialect: Dialect,
    chosen: &[Difference],
    source: &[Defined],
    target: &[Defined],
) -> Vec<NotNull> {
    let mut found = Vec::new();
    for difference in chosen.iter().filter(|d| d.status == Status::Different) {
        let (Some(s), Some(t)) = (difference.source, difference.target) else {
            continue;
        };
        let (Some(new), Some(old)) = (&source[s].table, &target[t].table) else {
            continue;
        };
        for column in new.columns.iter().filter(|c| !c.nullable) {
            match old
                .columns
                .iter()
                .find(|o| fold(dialect, &o.name) == fold(dialect, &column.name))
            {
                Some(o) if o.nullable => found.push(NotNull {
                    table: t,
                    column: column.name.clone(),
                    added: false,
                }),
                None if column.default.trim().is_empty() && column.identity.is_none() => found
                    .push(NotNull {
                        table: t,
                        column: column.name.clone(),
                        added: true,
                    }),
                _ => {}
            }
        }
    }
    found
}

/// A target object made again because of what it depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependent {
    pub target: usize,
    /// The target object it depends on that goes or changes.
    pub because: usize,
}

/// The kinds that are made again rather than dropped with what they read.
fn rebuilt_kind(folder: Option<Folder>) -> bool {
    matches!(
        folder,
        Some(Folder::Views | Folder::MaterializedViews | Folder::Rules)
    )
}

/// Routines whose CREATE replaces the one there, without a DROP first.
fn replaces(defined: &Defined) -> bool {
    let routine = matches!(
        defined.object.folder,
        Some(Folder::Functions | Folder::Procedures | Folder::Packages)
    );
    let first = defined
        .create
        .iter()
        .map(|sql| schema_script::leading(sql))
        .find(|sql| !sql.trim().is_empty())
        .unwrap_or_default()
        .to_ascii_uppercase();
    let words: Vec<&str> = first.split_whitespace().take(3).collect();
    routine && matches!(words[..], ["CREATE", "OR", "REPLACE" | "ALTER"])
}

/// A table change that leaves what reads the table broken: a column
/// dropped, renamed or of another type.
fn breaks_readers(dialect: Dialect, old: &TableDef, new: &TableDef) -> bool {
    old.columns.iter().any(|o| {
        new.columns
            .iter()
            .find(|c| fold(dialect, &c.name) == fold(dialect, &o.name))
            .is_none_or(|c| {
                (
                    &c.data_type,
                    &c.length,
                    &c.precision,
                    &c.scale,
                    &c.array_dimensions,
                ) != (
                    &o.data_type,
                    &o.length,
                    &o.precision,
                    &o.scale,
                    &o.array_dimensions,
                )
            })
    })
}

/// The target objects the chosen changes drop or make again.
fn dropped(
    dialect: Dialect,
    chosen: &[Difference],
    source: &[Defined],
    target: &[Defined],
) -> BTreeSet<usize> {
    let mut gone = BTreeSet::new();
    for difference in chosen {
        let Some(t) = difference.target else { continue };
        match (difference.status, difference.source) {
            (Status::OnlyInTarget, _) => {
                gone.insert(t);
            }
            (Status::Different, Some(s)) => match (&source[s].table, &target[t].table) {
                (Some(new), Some(old)) => {
                    if breaks_readers(dialect, old, new) {
                        gone.insert(t);
                    }
                }
                _ if !replaces(&source[s]) => {
                    gone.insert(t);
                }
                _ => {}
            },
            _ => {}
        }
    }
    gone
}

/// The target's views, materialized views and rules that read what the
/// chosen changes drop or change, and the indexes and triggers of those
/// made again; each once, with what it is made again for.
pub fn dependents(
    dialect: Dialect,
    chosen: &[Difference],
    source: &[Defined],
    target: &[Defined],
    target_edges: &[(usize, usize)],
) -> Vec<Dependent> {
    let chosen_targets: HashSet<usize> = chosen.iter().filter_map(|d| d.target).collect();
    let gone = dropped(dialect, chosen, source, target);
    let mut found: Vec<Dependent> = Vec::new();
    let mut queue: Vec<usize> = gone.iter().copied().collect();
    let mut seen: HashSet<usize> = gone.clone().into_iter().collect();
    while let Some(used) = queue.pop() {
        let readers = target_edges
            .iter()
            .filter(|(_, needed)| *needed == used)
            .map(|(user, _)| *user)
            .filter(|user| rebuilt_kind(target[*user].object.folder));
        // A view's indexes and triggers go with it.
        let parts = (0..target.len()).filter(|ix| {
            rebuilt_kind(target[used].object.folder)
                && matches!(
                    target[*ix].object.folder,
                    Some(Folder::Indexes | Folder::Triggers)
                )
                && target[*ix].object.schema == target[used].object.schema
                && fold(dialect, &target[*ix].object.table)
                    == fold(dialect, &target[used].object.name)
        });
        for user in readers.chain(parts).collect::<Vec<_>>() {
            if seen.insert(user) {
                if !chosen_targets.contains(&user) {
                    found.push(Dependent {
                        target: user,
                        because: used,
                    });
                }
                queue.push(user);
            }
        }
    }
    found
}

/// One statement of the script, and what it is part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub sql: String,
    /// "Alter table hydro.rivers": the comment over the statements of one
    /// object's change.
    pub about: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    High,
    Medium,
    Low,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::High => "High",
            Level::Medium => "Medium",
            Level::Low => "Low",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub level: Level,
    pub object: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    pub warnings: Vec<Warning>,
}

/// What the plan is made from.
pub struct Sync<'a> {
    pub dialect: Dialect,
    pub quote: Quote,
    pub source: &'a [Defined],
    pub target: &'a [Defined],
    /// (object, what it needs), by their places on each side.
    pub source_edges: &'a [(usize, usize)],
    pub target_edges: &'a [(usize, usize)],
    pub schemas: &'a Schemas,
    pub options: &'a Options,
    /// The target schemas the source has and the target lacks.
    pub new_schemas: &'a [String],
}

/// A table definition whose columns and constraints name the ones of
/// `old` they are, by name.
fn linked(dialect: Dialect, new: &TableDef, old: &TableDef) -> TableDef {
    let mut new = new.clone();
    for column in &mut new.columns {
        column.original = old
            .columns
            .iter()
            .find(|o| fold(dialect, &o.name) == fold(dialect, &column.name))
            .map(|o| o.name.clone());
    }
    for constraint in &mut new.constraints {
        constraint.original = old
            .constraints
            .iter()
            .find(|o| fold(dialect, &o.name) == fold(dialect, &constraint.name))
            .map(|o| o.name.clone());
    }
    new
}

fn foreign_key(constraint: &ConstraintDef) -> bool {
    constraint.kind == ConstraintKind::ForeignKey
}

/// Two constraints alike but for what loading them sets.
fn same_constraint(a: &ConstraintDef, b: &ConstraintDef) -> bool {
    let plain = |c: &ConstraintDef| ConstraintDef {
        original: None,
        comment: String::new(),
        ..c.clone()
    };
    plain(a) == plain(b)
}

impl Sync<'_> {
    fn label(&self, defined: &Defined) -> String {
        label(defined)
    }

    /// The source table as the target gets it: in the target's schema and
    /// name, keeping what the options leave out as the target has it.
    fn wanted_table(&self, new: &TableDef, old: &TableDef) -> TableDef {
        let mut def = new.clone();
        let from = def.schema.clone();
        def.schema = old.schema.clone();
        def.name = old.name.clone();
        if !self.options.owners {
            def.owner = old.owner.clone();
        }
        if !self.options.grants {
            def.grants = old.grants.clone();
        }
        if !self.options.comments {
            def.comment = old.comment.clone();
        }
        if !self.options.storage {
            def.tablespace = old.tablespace.clone();
            def.storage_parameters = old.storage_parameters.clone();
            def.lob_tablespace = old.lob_tablespace.clone();
        }
        for column in &mut def.columns {
            column.sequence = renamed(&column.sequence, &from, &old.schema);
            if column.type_schema == from {
                column.type_schema = old.schema.clone();
            }
            if !self.options.comments {
                let kept = old
                    .columns
                    .iter()
                    .find(|o| fold(self.dialect, &o.name) == fold(self.dialect, &column.name));
                column.comment = kept.map(|o| o.comment.clone()).unwrap_or_default();
            }
        }
        for constraint in &mut def.constraints {
            constraint.ref_schema = mapped(self.schemas, &constraint.ref_schema).to_owned();
            constraint.definition = renamed(&constraint.definition, &from, &old.schema);
        }
        def
    }

    /// The statements of `defined`'s CREATE in the target's schema.
    fn created(&self, defined: &Defined, from_source: bool) -> Vec<String> {
        let schema = &defined.object.schema;
        let to = match from_source {
            true => mapped(self.schemas, schema),
            false => schema,
        };
        defined
            .create
            .iter()
            .filter(|sql| kept_statement(sql, &self.options_for_create()))
            .map(|sql| renamed(sql, schema, to))
            .collect()
    }

    /// What a made object keeps: its grants and comments as the options
    /// say; owners only when compared.
    fn options_for_create(&self) -> Options {
        Options {
            comments: true,
            ..self.options.clone()
        }
    }

    /// The script that makes the target like the source for `chosen`, the
    /// `dependents` made again with them and `fills` of NOT NULL columns.
    pub fn plan(
        &self,
        chosen: &[Difference],
        dependents: &[Dependent],
        fills: &[(NotNull, Fill)],
    ) -> Plan {
        let d = self.dialect;
        let forms = d.forms();
        let mut plan = Plan::default();
        let push = |plan: &mut Plan, about: &str, statements: Vec<String>| {
            plan.steps.extend(statements.into_iter().map(|sql| Step {
                sql,
                about: about.to_owned(),
            }));
        };

        // What goes: the target's objects dropped, or made again.
        let mut gone: BTreeSet<usize> = dropped(d, chosen, self.source, self.target)
            .into_iter()
            .filter(|t| self.target[*t].table.is_none())
            .collect();
        gone.extend(dependents.iter().map(|dep| dep.target));
        let dropped_tables: Vec<usize> = chosen
            .iter()
            .filter(|c| c.status == Status::OnlyInTarget)
            .filter_map(|c| c.target)
            .filter(|t| self.target[*t].table.is_some())
            .collect();

        // Tables changed in place, as (target, wanted).
        let altered: Vec<(usize, TableDef, TableDef)> = chosen
            .iter()
            .filter(|c| c.status == Status::Different)
            .filter_map(|c| {
                let (s, t) = (c.source?, c.target?);
                let (new, old) = (
                    self.source[s].table.as_ref()?,
                    self.target[t].table.as_ref()?,
                );
                Some((t, old.clone(), self.wanted_table(new, old)))
            })
            .collect();

        // 1. Foreign keys that go or change, before the tables they name.
        let mut without_keys = Vec::new();
        for (t, old, wanted) in &altered {
            let kept: Vec<ConstraintDef> =
                old.constraints
                    .iter()
                    .filter(|o| {
                        !foreign_key(o)
                            || wanted.constraints.iter().any(|n| {
                                fold(d, &n.name) == fold(d, &o.name) && same_constraint(n, o)
                            })
                    })
                    .cloned()
                    .collect();
            let fewer = TableDef {
                constraints: kept,
                ..old.clone()
            };
            let about = format!("Drop foreign keys of {}", self.label(&self.target[*t]));
            push(
                &mut plan,
                &about,
                forms.alter_table(old, &linked(d, &fewer, old), self.quote),
            );
            without_keys.push(fewer);
        }

        // 2. Objects that go or are made again, readers first.
        let target_objects: Vec<Scripted> = self.target.iter().map(|o| o.object.clone()).collect();
        let order = schema_script::order(d, &target_objects, self.target_edges);
        for &t in order.iter().rev().filter(|t| gone.contains(t)) {
            let about = format!("Drop {}", self.kind_name(&self.target[t]));
            push(&mut plan, &about, self.target[t].drop.clone());
        }
        // 3. Tables only in the target.
        for &t in order.iter().rev().filter(|t| dropped_tables.contains(t)) {
            let defined = &self.target[t];
            plan.warnings.push(Warning {
                level: Level::High,
                object: self.label(defined),
                text: "The table is dropped, and its rows with it.".into(),
            });
            let about = format!("Drop table {}", self.label(defined));
            push(&mut plan, &about, defined.drop.clone());
        }

        // What is made, from the source or, for a dependent only there,
        // from the target.
        let mut made: Vec<(Scripted, Vec<String>, String)> = Vec::new();
        let mut made_edges: Vec<(usize, usize)> = Vec::new();
        let mut from_source: HashMap<usize, usize> = HashMap::new();
        for c in chosen {
            let (Some(s), status) = (c.source, c.status) else {
                continue;
            };
            let is_table = self.source[s].table.is_some();
            let needs = match status {
                Status::OnlyInSource => true,
                Status::Different => !is_table,
                _ => false,
            };
            if needs {
                from_source.insert(s, made.len());
                made.push((
                    self.source[s].object.clone(),
                    self.created(&self.source[s], true),
                    format!("Create {}", self.kind_name(&self.source[s])),
                ));
            }
        }
        for dep in dependents {
            let defined = &self.target[dep.target];
            let in_source = self.source.iter().position(|s| {
                key(d, &s.object, mapped(self.schemas, &s.object.schema))
                    == key(d, &defined.object, &defined.object.schema)
            });
            let about = format!("Create {} again", self.kind_name(defined));
            match in_source {
                Some(s) if !from_source.contains_key(&s) => {
                    from_source.insert(s, made.len());
                    made.push((
                        self.source[s].object.clone(),
                        self.created(&self.source[s], true),
                        about,
                    ));
                }
                Some(_) => {}
                None => made.push((defined.object.clone(), self.created(defined, false), about)),
            }
        }
        for &(user, needed) in self.source_edges {
            if let (Some(&u), Some(&n)) = (from_source.get(&user), from_source.get(&needed)) {
                made_edges.push((u, n));
            }
        }
        let made_objects: Vec<Scripted> = made.iter().map(|m| m.0.clone()).collect();
        let made_order = schema_script::order(d, &made_objects, &made_edges);
        let early = |o: &Scripted| {
            matches!(
                o.folder,
                Some(Folder::Datatypes | Folder::Domains | Folder::Sequences)
            ) || d
                .scripts()
                .generator_first()
                .contains(&o.folder.unwrap_or(Folder::Tables))
        };

        // 4. Schemas, types and sequences before the tables use them.
        for schema in self.new_schemas {
            push(
                &mut plan,
                &format!("Create schema {schema}"),
                vec![forms.create_schema(schema, self.quote)],
            );
        }
        let (mut linked_steps, mut trigger_steps) = (Vec::new(), Vec::new());
        let make = |plan: &mut Plan,
                    ix: usize,
                    linked_steps: &mut Vec<Step>,
                    trigger_steps: &mut Vec<Step>| {
            let (object, statements, about) = &made[ix];
            for sql in statements {
                let step = |about: String| Step {
                    sql: sql.clone(),
                    about,
                };
                match schema_script::phase(sql) {
                    Phase::Object => plan.steps.push(step(about.clone())),
                    Phase::Linked => {
                        let name = format!("{}.{}", object.schema, object.name);
                        linked_steps.push(step(format!("Add foreign keys of {name}")))
                    }
                    Phase::Trigger => trigger_steps.push(step(about.clone())),
                }
            }
        };
        for &ix in made_order.iter().filter(|ix| early(&made_objects[**ix])) {
            make(&mut plan, ix, &mut linked_steps, &mut trigger_steps);
        }

        // 5. Tables changed in place: NOT NULL columns filled, then the
        // columns and constraints but foreign keys added.
        let mut with_keys = Vec::new();
        for ((t, old, wanted), fewer) in altered.iter().zip(&without_keys) {
            let defined = &self.target[*t];
            let table = d.qualified(&old.schema, &old.name, self.quote);
            let mut step_one = wanted.clone();
            let mut wanted = wanted.clone();
            let mut later = None;
            for (issue, fill) in fills.iter().filter(|(i, _)| i.table == *t) {
                match fill {
                    Fill::AllowNull => {
                        for def in [&mut step_one, &mut wanted] {
                            if let Some(c) = def
                                .columns
                                .iter_mut()
                                .find(|c| fold(d, &c.name) == fold(d, &issue.column))
                            {
                                c.nullable = true;
                            }
                        }
                    }
                    Fill::Value(value) if !issue.added => {
                        let name = d.name(&issue.column, self.quote);
                        push(
                            &mut plan,
                            &format!("Fill {}.{}", self.label(defined), issue.column),
                            vec![format!(
                                "UPDATE {table} SET {name} = {value} WHERE {name} IS NULL"
                            )],
                        );
                    }
                    Fill::Value(value) => {
                        // Added with the value as its default, which goes after.
                        if let Some(c) = step_one
                            .columns
                            .iter_mut()
                            .find(|c| fold(d, &c.name) == fold(d, &issue.column))
                        {
                            c.default = value.clone();
                            later = Some(());
                        }
                    }
                    Fill::Leave => plan.warnings.push(Warning {
                        level: Level::High,
                        object: format!("{}.{}", self.label(defined), issue.column),
                        text: "Becomes NOT NULL as it is: a row without a value makes it fail."
                            .into(),
                    }),
                }
            }
            for o in &old.columns {
                match wanted.columns.iter().find(|c| fold(d, &c.name) == fold(d, &o.name)) {
                    None => plan.warnings.push(Warning {
                        level: Level::High,
                        object: format!("{}.{}", self.label(defined), o.name),
                        text: "The column is dropped, and its values with it.".into(),
                    }),
                    Some(c)
                        if (&c.data_type, &c.length, &c.precision, &c.scale)
                            != (&o.data_type, &o.length, &o.precision, &o.scale) =>
                    {
                        plan.warnings.push(Warning {
                            level: Level::Medium,
                            object: format!("{}.{}", self.label(defined), o.name),
                            text: format!(
                                "Its type changes ({} to {}): values that do not fit fail or are cut.",
                                type_text(o),
                                type_text(c)
                            ),
                        })
                    }
                    _ => {}
                }
            }
            let new_keys: Vec<ConstraintDef> = wanted
                .constraints
                .iter()
                .filter(|n| foreign_key(n))
                .filter(|n| {
                    !fewer
                        .constraints
                        .iter()
                        .any(|o| fold(d, &o.name) == fold(d, &n.name))
                })
                .cloned()
                .collect();
            let strip = |def: &TableDef| TableDef {
                constraints: def
                    .constraints
                    .iter()
                    .filter(|c| {
                        !new_keys
                            .iter()
                            .any(|k| fold(d, &k.name) == fold(d, &c.name))
                    })
                    .cloned()
                    .collect(),
                ..def.clone()
            };
            let (step_one, done) = (strip(&step_one), strip(&wanted));
            let about = format!("Alter table {}", self.label(defined));
            push(
                &mut plan,
                &about,
                forms.alter_table(fewer, &linked(d, &step_one, fewer), self.quote),
            );
            if later.is_some() {
                push(
                    &mut plan,
                    &about,
                    forms.alter_table(&step_one, &linked(d, &done, &step_one), self.quote),
                );
            }
            with_keys.push((defined, done, wanted));
        }

        // 6. Tables, routines, views, indexes made.
        for &ix in made_order.iter().filter(|ix| !early(&made_objects[**ix])) {
            make(&mut plan, ix, &mut linked_steps, &mut trigger_steps);
        }

        // 7. Foreign keys, once every table they name is there; triggers last.
        for (defined, done, wanted) in with_keys {
            let about = format!("Add foreign keys of {}", self.label(defined));
            push(
                &mut plan,
                &about,
                forms.alter_table(&done, &linked(d, &wanted, &done), self.quote),
            );
        }
        plan.steps.extend(linked_steps);
        plan.steps.extend(trigger_steps);
        // What two objects both make, such as a materialized view's index,
        // is made once.
        let mut seen = HashSet::new();
        plan.steps.retain(|step| {
            let words = step.sql.split_whitespace().collect::<Vec<_>>().join(" ");
            let key = made_object(&step.sql).unwrap_or(words);
            !key.is_empty() && seen.insert(key)
        });
        plan
    }

    fn kind_name(&self, defined: &Defined) -> String {
        let kind = defined
            .object
            .folder
            .map_or("object", |f| f.singular())
            .to_lowercase();
        format!("{kind} {}", self.label(defined))
    }
}

/// The index, trigger or rule a statement makes, by kind and name, which
/// another statement may make in other words.
fn made_object(sql: &str) -> Option<String> {
    let words: Vec<String> = schema_script::leading(sql)
        .split_whitespace()
        .take(8)
        .map(str::to_ascii_uppercase)
        .collect();
    if words.first()? != "CREATE" {
        return None;
    }
    let at = words
        .iter()
        .position(|w| matches!(w.as_str(), "INDEX" | "TRIGGER" | "RULE"))?;
    let raw: Vec<&str> = schema_script::leading(sql).split_whitespace().collect();
    let mut name = raw.get(at + 1)?.to_string();
    if name.eq_ignore_ascii_case("IF") || name.eq_ignore_ascii_case("CONCURRENTLY") {
        name = raw.get(at + 4).or(raw.get(at + 2))?.to_string();
    }
    let name = name
        .rsplit('.')
        .next()?
        .trim_matches(['"', '[', ']', '`'])
        .to_lowercase();
    Some(format!("{} {name}", words[at]))
}

fn type_text(column: &crate::table::ColumnDef) -> String {
    let mut text = column.data_type.clone();
    match (
        column.length.as_str(),
        column.precision.as_str(),
        column.scale.as_str(),
    ) {
        ("", "", _) => {}
        (length, "", _) if !length.is_empty() => text.push_str(&format!("({length})")),
        (_, precision, "") => text.push_str(&format!("({precision})")),
        (_, precision, scale) => text.push_str(&format!("({precision},{scale})")),
    }
    text
}

/// (object, what it needs) among `objects`, from the rows of the dialect's
/// dependency reads; and the objects that come with another, such as an
/// identity column's sequence.
pub fn dependencies(
    objects: &[Scripted],
    rows: &[Vec<crate::Row>],
) -> (Vec<(usize, usize)>, BTreeSet<usize>) {
    let (mut edges, parts) = schema_script::edges(objects, rows);
    // An index or a trigger needs its table.
    for (ix, object) in objects.iter().enumerate() {
        if object.table.is_empty() {
            continue;
        }
        if let Some(table) = objects
            .iter()
            .position(|o| o.table.is_empty() && o.schema == object.schema && o.name == object.table)
        {
            edges.push((ix, table));
        }
    }
    (edges, parts)
}

/// `objects` without `parts`, and `edges` among those left.
pub fn without_parts<T: Clone>(
    objects: &[T],
    edges: &[(usize, usize)],
    parts: &BTreeSet<usize>,
) -> (Vec<T>, Vec<(usize, usize)>) {
    let mut places = vec![None; objects.len()];
    let mut kept = Vec::new();
    for (ix, object) in objects.iter().enumerate() {
        if !parts.contains(&ix) {
            places[ix] = Some(kept.len());
            kept.push(object.clone());
        }
    }
    let edges = edges
        .iter()
        .filter_map(|&(a, b)| Some((places[a]?, places[b]?)))
        .collect();
    (kept, edges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::ColumnDef;

    fn column(name: &str, data_type: &str, nullable: bool) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            ..ColumnDef::default()
        }
    }

    fn table(name: &str, columns: Vec<ColumnDef>) -> Defined {
        Defined {
            object: Scripted {
                folder: Some(Folder::Tables),
                schema: "hydro".into(),
                name: name.into(),
                table: String::new(),
            },
            create: vec![format!("CREATE TABLE hydro.{name} (...)")],
            drop: vec![format!("DROP TABLE hydro.{name}")],
            table: Some(TableDef {
                schema: "hydro".into(),
                name: name.into(),
                columns,
                ..TableDef::default()
            }),
        }
    }

    fn view(name: &str, sql: &str) -> Defined {
        Defined {
            object: Scripted {
                folder: Some(Folder::Views),
                schema: "hydro".into(),
                name: name.into(),
                table: String::new(),
            },
            create: vec![format!("CREATE VIEW hydro.{name} AS {sql}")],
            drop: vec![format!("DROP VIEW hydro.{name}")],
            table: None,
        }
    }

    fn schemas() -> Vec<(String, String)> {
        vec![("hydro".into(), "hydro".into())]
    }

    #[test]
    fn objects_match_by_kind_schema_and_name() {
        let source = [
            table("rivers", vec![column("name", "text", false)]),
            view("v", "SELECT 1"),
            table("gone", vec![]),
        ];
        let target = [
            table("rivers", vec![column("name", "varchar", false)]),
            view("v", "SELECT   1"),
            table("extra", vec![]),
        ];
        let differences = compare(
            Dialect::Postgres,
            &source,
            &target,
            &schemas(),
            &Options::default(),
        );
        let statuses: Vec<Status> = differences.iter().map(|d| d.status).collect();
        assert_eq!(
            statuses,
            [
                Status::Different,
                Status::Identical,
                Status::OnlyInSource,
                Status::OnlyInTarget
            ]
        );
        // Whitespace counts when asked to.
        let strict = Options {
            ignore_whitespace: false,
            ..Options::default()
        };
        let differences = compare(Dialect::Postgres, &source, &target, &schemas(), &strict);
        assert_eq!(differences[1].status, Status::Different);
    }

    #[test]
    fn column_order_and_owners_count_when_asked() {
        let mut a = table(
            "t",
            vec![column("a", "int", true), column("b", "int", true)],
        );
        let mut b = table(
            "t",
            vec![column("b", "int", true), column("a", "int", true)],
        );
        a.table.as_mut().unwrap().owner = "x".into();
        b.table.as_mut().unwrap().owner = "y".into();
        let d = |o: &Options| {
            compare(Dialect::Postgres, &[a.clone()], &[b.clone()], &schemas(), o)[0].status
        };
        assert_eq!(d(&Options::default()), Status::Identical);
        let ordered = Options {
            column_order: true,
            ..Options::default()
        };
        assert_eq!(d(&ordered), Status::Different);
        let owners = Options {
            owners: true,
            ..Options::default()
        };
        assert_eq!(d(&owners), Status::Different);
    }

    #[test]
    fn schemas_map_to_the_targets() {
        let source = [view("v", "SELECT * FROM hydro.t")];
        let mut target = [view("v", "SELECT * FROM hydro2.t")];
        target[0].object.schema = "hydro2".into();
        target[0].create = vec!["CREATE VIEW hydro2.v AS SELECT * FROM hydro2.t".into()];
        let map = vec![("hydro".to_owned(), "hydro2".to_owned())];
        let differences = compare(
            Dialect::Postgres,
            &source,
            &target,
            &map,
            &Options::default(),
        );
        assert_eq!(differences.len(), 1);
        assert_eq!(differences[0].status, Status::Identical);
    }

    #[test]
    fn views_on_a_changed_column_are_made_again_around_it() {
        let source = [
            table("rivers", vec![column("name", "text", false)]),
            view("names", "SELECT name FROM hydro.rivers"),
        ];
        let target = [
            table("rivers", vec![column("name", "varchar", false)]),
            view("names", "SELECT name FROM hydro.rivers"),
        ];
        let differences = compare(
            Dialect::Postgres,
            &source,
            &target,
            &schemas(),
            &Options::default(),
        );
        let chosen: Vec<Difference> = differences
            .into_iter()
            .filter(|d| d.status != Status::Identical)
            .collect();
        assert_eq!(chosen.len(), 1);
        let edges = [(1, 0)];
        let deps = dependents(Dialect::Postgres, &chosen, &source, &target, &edges);
        assert_eq!(
            deps,
            [Dependent {
                target: 1,
                because: 0
            }]
        );
        let options = Options::default();
        let sync = Sync {
            dialect: Dialect::Postgres,
            quote: Quote::Needed,
            source: &source,
            target: &target,
            source_edges: &edges,
            target_edges: &edges,
            schemas: &schemas(),
            options: &options,
            new_schemas: &[],
        };
        let plan = sync.plan(&chosen, &deps, &[]);
        let sql: Vec<&str> = plan.steps.iter().map(|s| s.sql.as_str()).collect();
        let at = |prefix: &str| sql.iter().position(|s| s.starts_with(prefix)).unwrap();
        assert!(at("DROP VIEW hydro.names") < at("ALTER TABLE hydro.rivers"));
        assert!(at("ALTER TABLE hydro.rivers") < at("CREATE VIEW hydro.names"));
        assert!(plan.warnings.iter().any(|w| w.level == Level::Medium));
    }

    #[test]
    fn not_null_columns_are_filled_first() {
        let source = [table(
            "t",
            vec![column("a", "integer", false), column("b", "integer", false)],
        )];
        let target = [table("t", vec![column("a", "integer", true)])];
        let chosen = compare(
            Dialect::Postgres,
            &source,
            &target,
            &schemas(),
            &Options::default(),
        );
        let issues = not_null(Dialect::Postgres, &chosen, &source, &target);
        assert_eq!(issues.len(), 2);
        assert!(!issues[0].added && issues[1].added);
        let options = Options::default();
        let sync = Sync {
            dialect: Dialect::Postgres,
            quote: Quote::Needed,
            source: &source,
            target: &target,
            source_edges: &[],
            target_edges: &[],
            schemas: &schemas(),
            options: &options,
            new_schemas: &[],
        };
        let fills = vec![
            (issues[0].clone(), Fill::Value("0".into())),
            (issues[1].clone(), Fill::Value("7".into())),
        ];
        let plan = sync.plan(&chosen, &[], &fills);
        let sql: Vec<&str> = plan.steps.iter().map(|s| s.sql.as_str()).collect();
        assert_eq!(sql[0], "UPDATE hydro.t SET a = 0 WHERE a IS NULL");
        assert!(
            sql.iter()
                .any(|s| s.contains("ADD COLUMN b integer DEFAULT 7 NOT NULL")),
            "{sql:#?}"
        );
        assert!(
            sql.iter()
                .any(|s| s.contains("ALTER COLUMN b DROP DEFAULT")),
            "{sql:#?}"
        );
    }

    #[test]
    fn dropped_tables_lose_their_foreign_keys_first() {
        let mut child = table("child", vec![column("p", "integer", true)]);
        child
            .table
            .as_mut()
            .unwrap()
            .constraints
            .push(ConstraintDef {
                name: "child_p_fkey".into(),
                kind: ConstraintKind::ForeignKey,
                columns: vec!["p".into()],
                ref_schema: "hydro".into(),
                ref_table: "parent".into(),
                ref_columns: vec!["id".into()],
                ..ConstraintDef::default()
            });
        let source = [table("child", vec![column("p", "integer", true)])];
        let target = [child, table("parent", vec![column("id", "integer", false)])];
        let chosen = compare(
            Dialect::Postgres,
            &source,
            &target,
            &schemas(),
            &Options::default(),
        );
        let options = Options::default();
        let sync = Sync {
            dialect: Dialect::Postgres,
            quote: Quote::Needed,
            source: &source,
            target: &target,
            source_edges: &[],
            target_edges: &[(0, 1)],
            schemas: &schemas(),
            options: &options,
            new_schemas: &[],
        };
        let plan = sync.plan(&chosen, &[], &[]);
        let sql: Vec<&str> = plan.steps.iter().map(|s| s.sql.as_str()).collect();
        let at = |prefix: &str| sql.iter().position(|s| s.contains(prefix)).unwrap();
        assert!(
            at("DROP CONSTRAINT child_p_fkey") < at("DROP TABLE hydro.parent"),
            "{sql:#?}"
        );
        assert!(plan.warnings.iter().any(|w| w.level == Level::High));
    }
}
