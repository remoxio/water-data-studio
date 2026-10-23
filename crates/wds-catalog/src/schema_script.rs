//! Schema Script Generator: chosen objects of a database scripted in an
//! order that runs. What an object needs comes before it: by kind first
//! (types, sequences, tables, routines, views, …), then by what the server
//! records each object uses. Foreign keys follow every table and triggers
//! come last; the DROPs, when asked for, go first in the reverse order.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use crate::scripts::{Reads, ScriptOptions, Scripted, Verb};
use crate::tree::text;
use crate::{Dialect, Folder, Row};

/// What the script holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub create: bool,
    /// DROP each object first, in the reverse order.
    pub drop: bool,
    /// Tables with their indexes and triggers.
    pub full_tables: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            create: true,
            drop: false,
            full_tables: true,
        }
    }
}

/// The folders whose objects the generator scripts, in the tree's order.
pub fn folders(dialect: Dialect) -> Vec<Folder> {
    let scripts = dialect.scripts();
    dialect
        .catalog()
        .folders()
        .iter()
        .copied()
        .filter(|f| !f.is_system() && scripts.scripted(Some(*f)).contains(&Verb::Create))
        .collect()
}

/// Where a kind of object goes among the others.
fn rank(dialect: Dialect, folder: Folder) -> u8 {
    if dialect.scripts().generator_first().contains(&folder) {
        return 0;
    }
    match folder {
        Folder::Datatypes | Folder::Domains => 0,
        Folder::Sequences => 1,
        Folder::Tables => 2,
        Folder::Functions | Folder::Procedures | Folder::Packages => 3,
        Folder::Aggregates | Folder::Operators => 4,
        Folder::Views => 5,
        Folder::MaterializedViews => 6,
        Folder::Synonyms => 7,
        Folder::Indexes | Folder::Constraints => 8,
        Folder::Rules | Folder::Defaults => 9,
        Folder::Events => 10,
        Folder::Triggers => 11,
        _ => 7,
    }
}

/// Where a statement goes: with its object, after every table (foreign
/// keys, a sequence's owning column), or last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Object,
    Linked,
    Trigger,
}

pub(crate) fn phase(sql: &str) -> Phase {
    let words: Vec<String> = leading(sql)
        .split_whitespace()
        .take(8)
        .map(str::to_ascii_uppercase)
        .collect();
    let starts = |prefix: &[&str]| words.iter().zip(prefix).all(|(w, p)| w == p);
    let has = |word: &str| words.iter().any(|w| w == word);
    let upper = sql.to_ascii_uppercase();
    if (starts(&["ALTER", "TABLE"])
        && (upper.contains("FOREIGN KEY") || upper.contains(" CONNECTION (")))
        || (starts(&["ALTER", "SEQUENCE"]) && upper.contains("OWNED BY"))
        || words
            .iter()
            .take(2)
            .any(|w| w == "SP_BINDEFAULT" || w == "SP_BINDRULE")
    {
        Phase::Linked
    } else if (words.first().is_some_and(|w| w == "CREATE") && trigger_created(&words))
        || starts(&["ALTER", "TRIGGER"])
        || starts(&["ENABLE", "TRIGGER"])
        || starts(&["DISABLE", "TRIGGER"])
        || (starts(&["ALTER", "TABLE"]) && has("TRIGGER"))
    {
        Phase::Trigger
    } else {
        Phase::Object
    }
}

/// A GRANT or DENY, which a full table brings even when the options leave
/// them out.
pub(crate) fn granted(sql: &str) -> bool {
    let first = leading(sql).split_whitespace().next().unwrap_or_default();
    first.eq_ignore_ascii_case("GRANT") || first.eq_ignore_ascii_case("DENY")
}

/// CREATE [OR REPLACE | OR ALTER] [EDITIONABLE] [CONSTRAINT] [DEFINER = …]
/// TRIGGER: the object made is a trigger.
fn trigger_created(words: &[String]) -> bool {
    words
        .iter()
        .skip(1)
        .find(|w| {
            !matches!(
                w.as_str(),
                "OR" | "REPLACE" | "ALTER" | "EDITIONABLE" | "NONEDITIONABLE" | "CONSTRAINT"
            ) && !w.starts_with("DEFINER")
                && !w.starts_with('`')
                && !w.starts_with('\'')
                && *w != "="
        })
        .is_some_and(|w| w == "TRIGGER")
}

/// The statement after its comments.
pub(crate) fn leading(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        if let Some(line) = rest.strip_prefix("--") {
            rest = line
                .split_once('\n')
                .map_or("", |(_, next)| next)
                .trim_start();
        } else if let Some(block) = rest.strip_prefix("/*") {
            rest = block
                .split_once("*/")
                .map_or("", |(_, next)| next)
                .trim_start();
        } else {
            return rest;
        }
    }
}

/// The reads of a script and which object and verb each serves.
pub struct Plan {
    pub reads: Reads,
    objects: Vec<Scripted>,
    parts: Vec<(usize, Verb, Range<usize>)>,
    dependencies: Range<usize>,
}

/// The objects scripted: a chosen table brings its own constraints, and
/// in full its indexes and triggers; a materialized view its indexes. Those
/// of theirs are left out.
fn chosen(objects: &[Scripted], settings: &Settings) -> Vec<Scripted> {
    let of = |folder: Folder| -> BTreeSet<(&str, &str)> {
        objects
            .iter()
            .filter(|o| o.folder == Some(folder))
            .map(|o| (o.schema.as_str(), o.name.as_str()))
            .collect()
    };
    let (tables, materialized) = (of(Folder::Tables), of(Folder::MaterializedViews));
    objects
        .iter()
        .filter(|o| {
            let owner = (o.schema.as_str(), o.table.as_str());
            let full = settings.full_tables && tables.contains(&owner);
            !match o.folder {
                Some(Folder::Constraints) => tables.contains(&owner),
                Some(Folder::Indexes) => full || materialized.contains(&owner),
                Some(Folder::Triggers) => full,
                _ => false,
            }
        })
        .cloned()
        .collect()
}

fn create_verb(folder: Option<Folder>, settings: &Settings) -> Verb {
    if folder == Some(Folder::Tables) && settings.full_tables {
        Verb::CreateFull
    } else {
        Verb::Create
    }
}

/// Script Object's options as the generator uses them: it orders the
/// DROPs itself.
fn object_options(options: &ScriptOptions) -> ScriptOptions {
    ScriptOptions {
        drop_first: false,
        ..options.clone()
    }
}

/// What to read for `objects`; `database` and `schema` (none for all of
/// them) bound the dependencies read.
pub fn plan(
    dialect: Dialect,
    objects: &[Scripted],
    settings: &Settings,
    options: &ScriptOptions,
    database: &str,
    schema: Option<&str>,
) -> Plan {
    let scripts = dialect.scripts();
    let o = object_options(options);
    let objects = chosen(objects, settings);
    let mut reads = Reads::new();
    let mut parts = Vec::new();
    for (ix, object) in objects.iter().enumerate() {
        let verbs = [
            settings
                .create
                .then(|| create_verb(object.folder, settings)),
            settings.drop.then_some(Verb::Drop),
        ];
        for verb in verbs.into_iter().flatten() {
            let start = reads.len();
            reads.extend(scripts.reads(object, verb, &o));
            parts.push((ix, verb, start..reads.len()));
        }
    }
    let start = reads.len();
    reads.extend(scripts.dependency_reads(database, schema));
    let dependencies = start..reads.len();
    Plan {
        reads,
        objects,
        parts,
        dependencies,
    }
}

/// One object's statements in a script: its own, and those that need
/// other objects there first (foreign keys, triggers).
pub struct Scripts {
    pub object: Scripted,
    pub own: Vec<String>,
    pub linked: Vec<String>,
}

impl Plan {
    /// Each object's CREATE and DROP statements, and the order they run in.
    fn scripted(
        &self,
        dialect: Dialect,
        options: &ScriptOptions,
        rows: &[Vec<Row>],
    ) -> (Vec<Vec<String>>, Vec<Vec<String>>, Vec<usize>) {
        let objects = &self.objects;
        let scripts = dialect.scripts();
        let o = object_options(options);
        let mut created: Vec<Vec<String>> = vec![Vec::new(); objects.len()];
        let mut dropped: Vec<Vec<String>> = vec![Vec::new(); objects.len()];
        for (ix, verb, range) in &self.parts {
            let object = &objects[*ix];
            let statements = match scripts.script(object, *verb, &rows[range.clone()], &o) {
                Ok(statements) => statements,
                Err(err) => vec![note(object, &err)],
            };
            match verb {
                Verb::Drop => dropped[*ix] = statements,
                _ => created[*ix] = statements,
            }
        }
        let (edges, parts) = edges(objects, &rows[self.dependencies.clone()]);
        let order: Vec<usize> = order(dialect, objects, &edges)
            .into_iter()
            .filter(|ix| !parts.contains(ix))
            .collect();
        (created, dropped, order)
    }

    /// The CREATE statements object by object, in an order that runs, and
    /// the dialect's preamble before them all.
    pub fn by_object(
        &self,
        dialect: Dialect,
        options: &ScriptOptions,
        rows: &[Vec<Row>],
    ) -> (Vec<String>, Vec<Scripts>) {
        let (created, _, order) = self.scripted(dialect, options, rows);
        let preamble = dialect
            .scripts()
            .generator_preamble()
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let objects = order
            .into_iter()
            .map(|ix| {
                let (mut own, mut linked) = (Vec::new(), Vec::new());
                for statement in &created[ix] {
                    if !options.grants && granted(statement) {
                        continue;
                    }
                    match phase(statement) {
                        Phase::Object => own.push(statement.clone()),
                        Phase::Linked | Phase::Trigger => linked.push(statement.clone()),
                    }
                }
                Scripts {
                    object: self.objects[ix].clone(),
                    own,
                    linked,
                }
            })
            .collect();
        (preamble, objects)
    }

    /// The statements, from the rows of [`Plan::reads`]: the dialect's
    /// preamble, the DROPs, then the objects, their foreign keys and
    /// triggers. An object that cannot be scripted gets a comment.
    pub fn statements(
        &self,
        dialect: Dialect,
        options: &ScriptOptions,
        rows: &[Vec<Row>],
    ) -> Vec<String> {
        let scripts = dialect.scripts();
        let (created, dropped, order) = self.scripted(dialect, options, rows);

        let mut out: Vec<String> = scripts
            .generator_preamble()
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let mut seen = BTreeSet::new();
        let mut push = |out: &mut Vec<String>, statement: &String| {
            if seen.insert(statement.trim().to_owned()) {
                out.push(statement.clone());
            }
        };
        for &ix in order.iter().rev() {
            for statement in &dropped[ix] {
                push(&mut out, statement);
            }
        }
        let (mut keys, mut triggers) = (Vec::new(), Vec::new());
        for &ix in &order {
            for statement in &created[ix] {
                if !options.grants && granted(statement) {
                    continue;
                }
                match phase(statement) {
                    Phase::Object => push(&mut out, statement),
                    Phase::Linked => keys.push(statement),
                    Phase::Trigger => triggers.push(statement),
                }
            }
        }
        for statement in keys.into_iter().chain(triggers) {
            push(&mut out, statement);
        }
        out
    }
}

fn note(object: &Scripted, err: &str) -> String {
    let kind = object.folder.map_or("Schema", |f| f.singular());
    let name = if object.schema.is_empty() {
        object.name.clone()
    } else {
        format!("{}.{}", object.schema, object.name)
    };
    format!(
        "-- {kind} {name} is left out: {}",
        err.lines().next().unwrap_or_default()
    )
}

/// A routine's name without its arguments, as dependencies name it.
fn base(name: &str) -> &str {
    name.split_once('(').map_or(name, |(base, _)| base).trim()
}

/// (object, what it needs), both among `objects`, from rows of (schema,
/// name, referenced schema, referenced name, kind); and the objects that
/// come with another of them, with kind `part`.
pub(crate) fn edges(
    objects: &[Scripted],
    rows: &[Vec<Row>],
) -> (Vec<(usize, usize)>, BTreeSet<usize>) {
    let mut named: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (ix, object) in objects.iter().enumerate() {
        let key = (
            object.schema.to_lowercase(),
            base(&object.name).to_lowercase(),
        );
        named.entry(key).or_default().push(ix);
    }
    let find = |schema: String, name: String| {
        named
            .get(&(schema.to_lowercase(), name.to_lowercase()))
            .cloned()
            .unwrap_or_default()
    };
    let (mut edges, mut parts) = (Vec::new(), BTreeSet::new());
    for row in rows.iter().flatten() {
        let users = find(text(row, 0), text(row, 1));
        let used = find(text(row, 2), text(row, 3));
        if text(row, 4) == "part" {
            if !used.is_empty() {
                parts.extend(users);
            }
            continue;
        }
        for &user in &users {
            for &needed in &used {
                if user != needed {
                    edges.push((user, needed));
                }
            }
        }
    }
    (edges, parts)
}

/// The objects in creation order: by kind, then their place in `objects`,
/// moved after what they need. A cycle is broken where the kinds say.
pub(crate) fn order(
    dialect: Dialect,
    objects: &[Scripted],
    edges: &[(usize, usize)],
) -> Vec<usize> {
    let key = |ix: usize| (objects[ix].folder.map_or(7, |f| rank(dialect, f)), ix);
    let mut needs: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); objects.len()];
    for &(user, needed) in edges {
        needs[user].insert(needed);
    }
    let mut placed = vec![false; objects.len()];
    let mut order = Vec::with_capacity(objects.len());
    while order.len() < objects.len() {
        let ready = (0..objects.len())
            .filter(|&ix| !placed[ix] && needs[ix].iter().all(|&n| placed[n]))
            .min_by_key(|&ix| key(ix));
        let next = ready.unwrap_or_else(|| {
            (0..objects.len())
                .filter(|&ix| !placed[ix])
                .min_by_key(|&ix| key(ix))
                .expect("an object is left")
        });
        placed[next] = true;
        order.push(next);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(folder: Folder, name: &str) -> Scripted {
        Scripted {
            folder: Some(folder),
            schema: "s".into(),
            name: name.into(),
            table: String::new(),
        }
    }

    #[test]
    fn statements_find_their_phase() {
        for (sql, expected) in [
            ("CREATE TABLE s.t (a int)", Phase::Object),
            (
                "ALTER TABLE s.t\n    ADD CONSTRAINT f FOREIGN KEY (a) REFERENCES s.u (a)",
                Phase::Linked,
            ),
            ("ALTER SEQUENCE s.q OWNED BY s.t.a", Phase::Linked),
            (
                "ALTER TABLE s.t ADD CONSTRAINT p PRIMARY KEY (a)",
                Phase::Object,
            ),
            ("CREATE TRIGGER tr AFTER INSERT ON s.t", Phase::Trigger),
            ("CREATE OR REPLACE EDITIONABLE TRIGGER tr", Phase::Trigger),
            ("CREATE CONSTRAINT TRIGGER tr AFTER UPDATE", Phase::Trigger),
            ("CREATE DEFINER = `root`@`%` TRIGGER tr", Phase::Trigger),
            ("-- note\nCREATE TRIGGER tr", Phase::Trigger),
            ("ALTER TRIGGER tr ENABLE", Phase::Trigger),
            (
                "ALTER TABLE g.e ADD CONSTRAINT c CONNECTION (g.a TO g.b)",
                Phase::Linked,
            ),
            ("EXEC sp_bindefault N'd', N'[s].[t].[c]'", Phase::Linked),
            ("CREATE VIEW s.trigger_log AS SELECT 1", Phase::Object),
            ("CREATE INDEX i ON s.t (a)", Phase::Object),
        ] {
            assert_eq!(phase(sql), expected, "{sql}");
        }
    }

    #[test]
    fn kinds_then_needs_set_the_order() {
        let objects = vec![
            object(Folder::Views, "v2"),
            object(Folder::Views, "v1"),
            object(Folder::Tables, "t"),
            object(Folder::Functions, "f(integer)"),
            object(Folder::Sequences, "q"),
        ];
        // v2 reads v1; t's default calls f.
        let edges = vec![(0, 1), (2, 3)];
        let names: Vec<&str> = order(Dialect::Postgres, &objects, &edges)
            .into_iter()
            .map(|ix| objects[ix].name.as_str())
            .collect();
        assert_eq!(names, ["q", "f(integer)", "t", "v1", "v2"]);
    }

    #[test]
    fn a_cycle_is_broken() {
        let objects = vec![object(Folder::Tables, "a"), object(Folder::Tables, "b")];
        assert_eq!(
            order(Dialect::Postgres, &objects, &[(0, 1), (1, 0)]).len(),
            2
        );
    }

    #[test]
    fn dependencies_name_routines_without_arguments() {
        let objects = vec![
            object(Folder::Views, "v"),
            object(Folder::Functions, "f(integer)"),
        ];
        let rows = vec![vec![vec![
            Some("s".to_owned()),
            Some("v".to_owned()),
            Some("s".to_owned()),
            Some("f".to_owned()),
        ]]];
        assert_eq!(edges(&objects, &rows).0, [(0, 1)]);
    }
}
