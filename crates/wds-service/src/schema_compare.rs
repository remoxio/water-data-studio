//! Schema Compare's reads and script: each side's objects of the compared
//! kinds with their definitions and what they need of each other, and the
//! script that makes the target like the source.

use std::collections::HashSet;

use wds_catalog::schema_script;
use wds_catalog::schema_sync::{self, Defined, Dependent, Difference, Fill, Level, NotNull, Plan};
use wds_catalog::scripts::{Reads, ScriptOptions, Scripted, Verb};
use wds_catalog::table::ConstraintKind;
use wds_catalog::tree::Layout;
use wds_catalog::{Dialect, Expand, Folder, Node, Quote, Row};
use wds_servers::ServerId;

use crate::reader::Reader;

/// Definitions read per round trip, between progress reports.
pub const READS_AT_ONCE: usize = 8;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Side {
    pub server: ServerId,
    pub database: String,
    /// The schemas compared; for the target, the one a single source
    /// schema is compared with, else none: the source's names.
    pub schemas: Vec<String>,
}

/// Each source schema with the target schema it is compared with; where
/// the database is the schema, the databases.
pub fn schema_map(dialect: Dialect, source: &Side, target: &Side) -> Vec<(String, String)> {
    if dialect.layout() == Layout::DatabaseIsSchema {
        return vec![(source.database.clone(), target.database.clone())];
    }
    match (source.schemas.as_slice(), target.schemas.as_slice()) {
        ([one], [other]) => vec![(one.clone(), other.clone())],
        (all, _) => all.iter().map(|s| (s.clone(), s.clone())).collect(),
    }
}

/// The kinds compared: the generator's, but constraints, which come with
/// their tables.
pub fn folders(dialect: Dialect) -> Vec<Folder> {
    schema_script::folders(dialect)
        .into_iter()
        .filter(|f| *f != Folder::Constraints)
        .collect()
}

/// A kind as `wds compare schema --kinds` and task files name it: `tables`,
/// `materialized-views`.
pub fn kind_name(folder: Folder) -> String {
    folder.label().to_lowercase().replace(' ', "-")
}

/// The kinds `names` name, as [`kind_name`] does or nearly; none for all.
pub fn kinds(dialect: Dialect, names: &[String]) -> Result<Vec<Folder>, String> {
    let all = folders(dialect);
    if names.is_empty() {
        return Ok(all);
    }
    let plain = |text: &str| text.to_lowercase().replace(['-', '_', ' '], "");
    names
        .iter()
        .map(|name| {
            all.iter()
                .copied()
                .find(|f| plain(f.label()) == plain(name))
                .ok_or_else(|| {
                    let known: Vec<String> = all.iter().map(|f| kind_name(*f)).collect();
                    format!(
                        "No kind \"{name}\" is compared here; the kinds are {}.",
                        known.join(", ")
                    )
                })
        })
        .collect()
}

/// One database's objects as read, what they need of each other, and its
/// schemas.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub defined: Vec<Defined>,
    pub edges: Vec<(usize, usize)>,
    pub schemas: Vec<String>,
}

fn text(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

/// The database's schemas but the system's.
pub async fn schemas(
    reader: &mut dyn Reader,
    dialect: Dialect,
    database: &str,
) -> Result<Vec<String>, String> {
    let rows = reader
        .rows(database, vec![(dialect.catalog().schemas(), vec![])])
        .await?;
    let system = dialect.catalog().system_schemas();
    Ok(rows[0]
        .iter()
        .map(|row| text(row, 0))
        .filter(|schema| !system.contains(&schema.as_str()))
        .collect())
}

/// The objects of `folders` in `chosen`, or `None`, every schema, as the
/// tree lists them; `listing` hears of each folder read, and how many there
/// are.
pub async fn objects(
    reader: &mut dyn Reader,
    dialect: Dialect,
    database: &str,
    chosen: Option<&str>,
    folders: &[Folder],
    listing: &mut dyn FnMut(usize, usize),
) -> Result<Vec<Scripted>, String> {
    let schemas = match (dialect.layout(), chosen) {
        (Layout::DatabaseIsSchema, _) => vec![database.to_owned()],
        (Layout::Folders, _) => vec![dialect.completion().default_schema.to_owned()],
        (_, Some(schema)) => vec![schema.to_owned()],
        (_, None) => schemas(reader, dialect, database).await?,
    };
    let mut objects = Vec::new();
    let total = schemas.len() * folders.len();
    for (ix, (schema, &folder)) in schemas
        .iter()
        .flat_map(|schema| folders.iter().map(move |folder| (schema, folder)))
        .enumerate()
    {
        listing(ix, total);
        let node = Node::Folder {
            db: database.to_owned(),
            schema: schema.clone(),
            folder,
        };
        let Expand::Query(query) = dialect.expand(&node) else {
            continue;
        };
        let db = query
            .database
            .clone()
            .unwrap_or_else(|| database.to_owned());
        let rows = reader
            .rows(&db, vec![(query.sql, query.params.clone())])
            .await?;
        for child in query.children.list(&node, &rows[0]) {
            if let Node::Object {
                schema: of,
                name,
                table,
                ..
            } = child.node
            {
                // SQL Server's folders list every schema.
                if chosen.is_some_and(|c| c != of) && dialect.layout() == Layout::Folders {
                    continue;
                }
                objects.push(Scripted {
                    folder: Some(folder),
                    schema: of,
                    name,
                    table,
                });
            }
        }
    }
    Ok(objects)
}

/// The side's objects of `folders` in its schemas, without those the server
/// made, such as extensions' objects, and what is on them.
pub async fn listed(
    reader: &mut dyn Reader,
    side: &Side,
    dialect: Dialect,
    folders: &[Folder],
    listing: &mut dyn FnMut(usize, usize),
) -> Result<Vec<Scripted>, String> {
    let single = match side.schemas.as_slice() {
        [one] => Some(one.as_str()),
        _ => None,
    };
    let listed = objects(reader, dialect, &side.database, single, folders, listing).await?;
    let members: HashSet<(String, String)> = match dialect.scripts().member_objects() {
        Some(sql) => reader.rows(&side.database, vec![(sql, vec![])]).await?[0]
            .iter()
            .map(|row| (text(row, 0), text(row, 1)))
            .collect(),
        None => HashSet::new(),
    };
    let base = |name: &str| {
        name.split_once('(')
            .map_or(name, |(b, _)| b)
            .trim()
            .to_owned()
    };
    let wanted: HashSet<&str> = side.schemas.iter().map(String::as_str).collect();
    let layout = dialect.layout();
    Ok(listed
        .into_iter()
        .filter(|o| layout == Layout::DatabaseIsSchema || wanted.contains(o.schema.as_str()))
        .filter(|o| !members.contains(&(o.schema.clone(), base(&o.name))))
        .filter(|o| !members.contains(&(o.schema.clone(), o.table.clone())))
        .collect())
}

/// (object, what it needs) among `objects` of the side's database.
pub async fn edges(
    reader: &mut dyn Reader,
    side: &Side,
    dialect: Dialect,
    objects: &[Scripted],
) -> Result<Vec<(usize, usize)>, String> {
    let single = match side.schemas.as_slice() {
        [one] => Some(one.as_str()),
        _ => None,
    };
    let reads = dialect.scripts().dependency_reads(&side.database, single);
    if reads.is_empty() {
        return Ok(Vec::new());
    }
    let rows = reader.rows(&side.database, reads).await?;
    Ok(schema_sync::dependencies(objects, &rows).0)
}

/// The objects of `folders` in the side's schemas, with their definitions
/// written with `options`; `progress` hears how far it is, 0 to 100.
pub async fn snapshot(
    reader: &mut dyn Reader,
    side: &Side,
    dialect: Dialect,
    folders: &[Folder],
    compared: &schema_sync::Options,
    options: &ScriptOptions,
    progress: &mut dyn FnMut(f32),
) -> Result<Snapshot, String> {
    let o = ScriptOptions {
        qualify: true,
        grants: compared.grants,
        drop_first: false,
        conditional_drop: false,
        ..options.clone()
    };
    let database = side.database.as_str();
    let single = match side.schemas.as_slice() {
        [one] => Some(one.as_str()),
        _ => None,
    };
    let objects = {
        let mut listing =
            |done: usize, total: usize| progress(10. * done as f32 / total.max(1) as f32);
        listed(reader, side, dialect, folders, &mut listing).await?
    };
    let scripts = dialect.scripts();
    let forms = dialect.forms();
    // Each object's reads: CREATE, DROP, and a table's definition.
    let create_verb = |o: &Scripted| {
        let replace = matches!(o.folder, Some(Folder::Functions | Folder::Procedures))
            && scripts.scripted(o.folder).contains(&Verb::CreateOrReplace);
        if replace {
            Verb::CreateOrReplace
        } else {
            Verb::Create
        }
    };
    let mut reads: Reads = Vec::new();
    let mut parts = Vec::with_capacity(objects.len());
    for object in &objects {
        let start = reads.len();
        reads.extend(scripts.reads(object, create_verb(object), &o));
        let create = start..reads.len();
        reads.extend(scripts.reads(object, Verb::Drop, &o));
        let drop = create.end..reads.len();
        let table_start = reads.len();
        if object.folder == Some(Folder::Tables) {
            reads.extend(forms.table_reads(&object.schema, &object.name));
        }
        parts.push((create, drop, table_start..reads.len()));
    }
    let total = reads.len().max(1) as f32;
    let mut rows: Vec<Vec<Row>> = Vec::with_capacity(reads.len());
    for chunk in reads.chunks(READS_AT_ONCE) {
        progress(10. + 85. * rows.len() as f32 / total);
        rows.extend(reader.rows(database, chunk.to_vec()).await?);
    }
    let mut defined: Vec<Defined> = objects
        .iter()
        .zip(&parts)
        .map(|(object, (create, drop, table))| {
            let script = |verb: Verb, range: &std::ops::Range<usize>| {
                scripts
                    .script(object, verb, &rows[range.clone()], &o)
                    .unwrap_or_else(|err| vec![format!("-- {err}")])
            };
            Defined {
                object: object.clone(),
                create: script(create_verb(object), create),
                drop: script(Verb::Drop, drop),
                table: (object.folder == Some(Folder::Tables))
                    .then(|| forms.table_def(&object.schema, &object.name, &rows[table.clone()])),
            }
        })
        .collect();
    // The indexes of primary keys and unique constraints come with them.
    let keys: HashSet<(String, String)> = defined
        .iter()
        .filter_map(|d| d.table.as_ref())
        .flat_map(|t| {
            t.constraints
                .iter()
                .filter(|c| {
                    matches!(
                        c.kind,
                        ConstraintKind::PrimaryKey
                            | ConstraintKind::Unique
                            | ConstraintKind::Exclusion
                    )
                })
                .map(|c| (t.schema.to_lowercase(), c.name.to_lowercase()))
        })
        .collect();
    defined.retain(|d| {
        d.object.folder != Some(Folder::Indexes)
            || !keys.contains(&(d.object.schema.to_lowercase(), d.object.name.to_lowercase()))
    });
    progress(95.);
    let objects: Vec<Scripted> = defined.iter().map(|d| d.object.clone()).collect();
    let dependency_reads = scripts.dependency_reads(database, single);
    let (defined, edges) = if dependency_reads.is_empty() {
        (defined, Vec::new())
    } else {
        let rows = reader.rows(database, dependency_reads).await?;
        let (edges, parts) = schema_sync::dependencies(&objects, &rows);
        // Sequences of identity and serial columns come with their tables.
        schema_sync::without_parts(&defined, &edges, &parts)
    };
    let schemas = match dialect.layout() {
        Layout::DatabaseIsSchema => vec![database.to_owned()],
        _ => {
            let rows = reader
                .rows(database, vec![(dialect.catalog().schemas(), vec![])])
                .await?;
            rows[0].iter().map(|row| text(row, 0)).collect()
        }
    };
    progress(100.);
    Ok(Snapshot {
        defined,
        edges,
        schemas,
    })
}

/// The script's statements for `chosen`, with the `dependents` made again
/// and the NOT NULL columns filled as `fills` say.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    dialect: Dialect,
    quote: Quote,
    source: &Snapshot,
    target: &Snapshot,
    schemas: &schema_sync::Schemas,
    options: &schema_sync::Options,
    chosen: &[Difference],
    dependents: &[Dependent],
    fills: &[(NotNull, Fill)],
) -> Plan {
    let new_schemas: Vec<String> = match dialect.has_schemas() {
        true => schemas
            .iter()
            .map(|(_, t)| t.clone())
            .filter(|t| !target.schemas.iter().any(|s| s == t))
            .collect(),
        false => Vec::new(),
    };
    schema_sync::Sync {
        dialect,
        quote,
        source: &source.defined,
        target: &target.defined,
        source_edges: &source.edges,
        target_edges: &target.edges,
        schemas,
        options,
        new_schemas: &new_schemas,
    }
    .plan(chosen, dependents, fills)
}

/// What a script's header names: each side as `server › database`, and the
/// schemas compared.
pub struct Heading<'a> {
    pub source: &'a str,
    pub target: &'a str,
    pub schemas: &'a schema_sync::Schemas,
}

/// The header's first lines, each a comment.
pub fn heading_lines(what: &str, heading: &Heading) -> String {
    let schemas: Vec<String> = heading
        .schemas
        .iter()
        .map(|(s, t)| match s == t {
            true => s.clone(),
            false => format!("{s} → {t}"),
        })
        .collect();
    let mut text = format!(
        "-- Makes {what}{} like {}\n",
        heading.target, heading.source
    );
    if !schemas.is_empty() {
        text.push_str(&format!("-- Schemas: {}\n", schemas.join(", ")));
    }
    text.push_str(&format!(
        "-- Made by Water Data Studio on {}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    ));
    text
}

/// The script of `plan`: its header when `heading`, each object's
/// statements under a comment when `comments`, batches ended by
/// `separator`.
pub fn script(
    dialect: Dialect,
    plan: &Plan,
    separator: &str,
    heading: Option<&Heading>,
    comments: bool,
) -> String {
    let mut text = String::new();
    if let Some(heading) = heading {
        text.push_str(&heading_lines("", heading));
        text.push_str(
            "-- Run it on the target. It runs without a transaction: back the database up \
             first, and stop the run at its first error.\n",
        );
        for warning in plan.warnings.iter().filter(|w| w.level == Level::High) {
            text.push_str(&format!("-- {}: {}\n", warning.object, warning.text));
        }
        text.push('\n');
    }
    let preamble: Vec<String> = dialect
        .scripts()
        .generator_preamble()
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    text.push_str(&wds_catalog::script(&preamble, separator));
    // Comments not yet in a batch with a statement.
    let mut loose = heading.is_some() && preamble.is_empty();
    let mut about = "";
    for step in &plan.steps {
        if comments && step.about != about {
            text.push_str(&format!("\n-- {}\n", step.about));
            loose = true;
        }
        about = &step.about;
        if loose && !separator.is_empty() && schema_sync::keeps_comments(dialect, &step.sql) {
            text.push_str(&format!("{separator}\n"));
        }
        loose = false;
        text.push_str(&wds_catalog::script(
            std::slice::from_ref(&step.sql),
            separator,
        ));
    }
    text
}
