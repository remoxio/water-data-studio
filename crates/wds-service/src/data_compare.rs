//! Data Compare's reads, and the script that makes a database's rows like
//! another's: each table's rows matched by its primary key, the statements
//! in the order the target's foreign keys need.

use std::collections::{HashMap, HashSet};

use futures::future;
use wds_catalog::data_compare::{
    self, Comparison, DataColumn, DataSide, Direction, Renumber, RowStatus, Statements,
    TableColumn, ValueKind, primary_key, table_columns,
};
use wds_catalog::schema_sync::fold;
use wds_catalog::scripts::Scripted;
use wds_catalog::{Dialect, Folder, Quote, schema_script};

use crate::reader::Reader;
use crate::schema_compare::{self, Heading, Side};

/// One side's rows as read.
#[derive(Clone)]
pub struct Read {
    pub side: DataSide,
    /// More rows were there than the maximum let in.
    pub truncated: bool,
}

/// A table's columns, as [`Dialect::data_columns`] describes them.
pub async fn described(
    reader: &mut dyn Reader,
    dialect: Dialect,
    database: &str,
    schema: &str,
    table: &str,
) -> Result<Vec<TableColumn>, String> {
    let reads = vec![(
        dialect.data_columns(),
        vec![schema.to_owned(), table.to_owned()],
    )];
    Ok(table_columns(&reader.rows(database, reads).await?[0]))
}

/// The rows of `sql`, at most `max_rows`; `described` tells the table's
/// binary values, read as hexadecimal, and the generated ones scripts leave
/// out.
pub async fn read(
    reader: &mut dyn Reader,
    database: &str,
    sql: String,
    described: &[TableColumn],
    max_rows: Option<usize>,
) -> Result<Read, String> {
    let table = reader.table(database, sql, max_rows).await?;
    let columns = table
        .columns
        .iter()
        .map(|column| {
            let about = described
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(&column.name));
            DataColumn {
                name: column.name.clone(),
                kind: if about.is_some_and(|c| c.hex) {
                    ValueKind::Binary
                } else {
                    ValueKind::of_sql_type(column.sql_type)
                },
                identity: column.auto_increment,
                generated: about.is_some_and(|c| c.generated),
            }
        })
        .collect();
    Ok(Read {
        side: DataSide {
            columns,
            rows: table.rows,
        },
        truncated: table.truncated,
    })
}

/// One side of a table-or-query compare as headings name it: `schema.table`,
/// `database.schema.table`, or `database (query)`.
pub fn side_label(database: &str, table: Option<(&str, &str)>, query: bool) -> String {
    match (query, table) {
        (true, _) => format!("{database} (query)"),
        (false, Some((schema, table))) if schema == database => format!("{schema}.{table}"),
        (false, Some((schema, table))) => format!("{database}.{schema}.{table}"),
        (false, None) => database.to_owned(),
    }
}

/// The script that makes the `changed` table's rows like the other side's,
/// headed by what it makes like what; `labels` are (changed, other).
#[allow(clippy::too_many_arguments)]
pub fn pair_script(
    comparison: &Comparison,
    source: &Read,
    target: &Read,
    direction: Direction,
    statements: Statements,
    changed: &str,
    dialect: Dialect,
    quote: Quote,
    separator: &str,
    labels: (&str, &str),
) -> String {
    let statements = data_compare::script(
        comparison,
        &source.side,
        &target.side,
        direction,
        statements,
        changed,
        dialect,
        quote,
    );
    let mut text = format!("-- Makes {} like {}\n", labels.0, labels.1);
    if source.truncated || target.truncated {
        text.push_str("-- Only the first rows were compared: rows past them are not here.\n");
    }
    match statements.is_empty() {
        true => text.push_str("-- Nothing to change.\n"),
        false => text.push_str(&wds_catalog::script(&statements, separator)),
    }
    text
}

/// What a database's data compare looks at.
#[derive(Debug, Clone)]
pub struct Options {
    pub statements: Statements,
    /// Letter case in values does not count.
    pub ignore_case: bool,
    /// Only these of the source's tables, as `table` or `schema.table`;
    /// none for every table.
    pub tables: Vec<String>,
}

/// A table both sides have, compared.
#[derive(Debug, Clone)]
pub struct Table {
    /// `schema.table` of each side.
    pub source: String,
    pub target: String,
    /// The target's, as SQL names it.
    pub name: String,
    /// The target's has triggers.
    pub triggers: bool,
    /// Rows only the source has, only the target has, and of both that
    /// differ.
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    /// The INSERTs and the UPDATEs, which need what the table references.
    pub upserts: Vec<String>,
    /// The DELETEs, which need what references the table gone first.
    pub deletes: Vec<String>,
    /// What the script's header tells of it: columns not compared,
    /// numbering not moved.
    pub notes: Vec<String>,
}

/// The tables compared, in the order the target's foreign keys need:
/// referenced tables first; and those not compared, with why.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub tables: Vec<Table>,
    pub skipped: Vec<(String, String)>,
}

fn label(object: &Scripted) -> String {
    format!("{}.{}", object.schema, object.name)
}

/// Compares the rows of every table both sides have in their schemas;
/// `progress` hears of each table as it is read, and how many there are.
#[allow(clippy::too_many_arguments)]
pub async fn compare(
    source_reader: &mut dyn Reader,
    target_reader: &mut dyn Reader,
    dialect: Dialect,
    quote: Quote,
    source: &Side,
    target: &Side,
    options: &Options,
    progress: &mut dyn FnMut(&str, usize, usize),
) -> Result<Plan, String> {
    let map = schema_compare::schema_map(dialect, source, target);
    let target = &Side {
        schemas: map.iter().map(|(_, t)| t.clone()).collect(),
        ..target.clone()
    };
    let (source_tables, target_objects) = future::join(
        schema_compare::listed(
            source_reader,
            source,
            dialect,
            &[Folder::Tables],
            &mut |_, _| {},
        ),
        schema_compare::listed(
            target_reader,
            target,
            dialect,
            &[Folder::Tables, Folder::Triggers],
            &mut |_, _| {},
        ),
    )
    .await;
    let (source_tables, target_objects) = (source_tables?, target_objects?);
    let key = |schema: &str, name: &str| (fold(dialect, schema), fold(dialect, name));
    let triggered: HashSet<(String, String)> = target_objects
        .iter()
        .filter(|o| o.folder == Some(Folder::Triggers))
        .map(|o| key(&o.schema, &o.table))
        .collect();
    let target_tables: Vec<Scripted> = target_objects
        .into_iter()
        .filter(|o| o.folder == Some(Folder::Tables))
        .collect();
    let edges = schema_compare::edges(target_reader, target, dialect, &target_tables).await?;
    let order = schema_script::order(dialect, &target_tables, &edges);

    let wanted = |object: &Scripted| {
        options.tables.is_empty()
            || options.tables.iter().any(|name| {
                name.eq_ignore_ascii_case(&object.name) || name.eq_ignore_ascii_case(&label(object))
            })
    };
    for name in &options.tables {
        let known = source_tables
            .iter()
            .any(|o| name.eq_ignore_ascii_case(&o.name) || name.eq_ignore_ascii_case(&label(o)));
        if !known {
            return Err(format!("The source has no table {name}."));
        }
    }
    let mapped = |schema: &str| {
        map.iter()
            .find(|(s, _)| s == schema)
            .map_or(schema.to_owned(), |(_, t)| t.clone())
    };
    // The target's tables by their names, and the source's by the target's
    // names for them.
    let in_target: HashMap<(String, String), usize> = target_tables
        .iter()
        .enumerate()
        .map(|(ix, o)| (key(&o.schema, &o.name), ix))
        .collect();
    let mut from_source: HashMap<(String, String), &Scripted> = HashMap::new();
    let mut plan = Plan::default();
    for object in source_tables.iter().filter(|o| wanted(o)) {
        let place = key(&mapped(&object.schema), &object.name);
        if in_target.contains_key(&place) {
            from_source.insert(place, object);
        } else {
            plan.skipped
                .push((label(object), "only the source has it.".to_owned()));
        }
    }
    let pairs: Vec<(&Scripted, &Scripted)> = order
        .iter()
        .filter_map(|&ix| {
            let t = &target_tables[ix];
            Some((*from_source.get(&key(&t.schema, &t.name))?, t))
        })
        .collect();
    for (ix, (s, t)) in pairs.iter().enumerate() {
        progress(&label(s), ix, pairs.len());
        let triggers = triggered.contains(&key(&t.schema, &t.name));
        match table(
            source_reader,
            target_reader,
            dialect,
            quote,
            source,
            target,
            (s, t, triggers),
            options,
        )
        .await?
        {
            Ok(compared) => plan.tables.push(compared),
            Err(why) => plan.skipped.push((label(s), why)),
        }
    }
    Ok(plan)
}

/// One table pair compared; `Ok(Err(why))` when it cannot be.
#[allow(clippy::too_many_arguments)]
async fn table(
    source_reader: &mut dyn Reader,
    target_reader: &mut dyn Reader,
    dialect: Dialect,
    quote: Quote,
    source: &Side,
    target: &Side,
    (s, t, triggers): (&Scripted, &Scripted, bool),
    options: &Options,
) -> Result<Result<Table, String>, String> {
    let (source_columns, target_columns) = future::join(
        described(source_reader, dialect, &source.database, &s.schema, &s.name),
        described(target_reader, dialect, &target.database, &t.schema, &t.name),
    )
    .await;
    let (source_columns, target_columns) = (source_columns?, target_columns?);
    let key = primary_key(&source_columns);
    if key.is_empty() {
        return Ok(Err("it has no primary key to match its rows by.".into()));
    }
    if let Some(missing) = key.iter().find(|k| {
        !target_columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(k))
    }) {
        return Ok(Err(format!(
            "the target's has no column {missing}, which its key has."
        )));
    }
    let select = |object: &Scripted, columns: &[TableColumn]| {
        data_compare::select(
            dialect,
            &object.schema,
            &object.name,
            columns,
            &[],
            &key,
            "",
            quote,
        )
    };
    let (source_sql, target_sql) = (select(s, &source_columns)?, select(t, &target_columns)?);
    let (source_rows, target_rows) = future::join(
        read(
            source_reader,
            &source.database,
            source_sql,
            &source_columns,
            None,
        ),
        read(
            target_reader,
            &target.database,
            target_sql,
            &target_columns,
            None,
        ),
    )
    .await;
    let (source_rows, target_rows) = (source_rows?.side, target_rows?.side);
    let comparison =
        match data_compare::compare(&source_rows, &target_rows, &key, options.ignore_case) {
            Ok(comparison) => comparison,
            Err(err) => return Ok(Err(err)),
        };
    let name = dialect.qualified(&t.schema, &t.name, quote);
    let statements = |insert: bool, update: bool, delete: bool| {
        written(
            &comparison,
            &source_rows,
            &target_rows,
            Statements {
                insert: insert && options.statements.insert,
                update: update && options.statements.update,
                delete: delete && options.statements.delete,
            },
            &name,
            dialect,
            quote,
        )
    };
    let mut upserts = statements(true, false, false);
    let mut notes = Vec::new();
    if !upserts.is_empty() {
        // Inserted with their numbers, which the numbering does not see.
        for column in target_rows.columns.iter().filter(|c| c.identity) {
            match data_compare::renumber(dialect, &name, &column.name, quote) {
                Renumber::Itself => {}
                Renumber::Statement(sql) => upserts.push(sql),
                Renumber::Stays => notes.push(format!(
                    "{}'s numbering is not moved past the rows added: new rows may be given \
                     their numbers.",
                    column.name
                )),
            }
        }
    }
    upserts.extend(statements(false, true, false));
    let left_out: Vec<String> = comparison
        .source_only
        .iter()
        .map(|c| format!("{c} (only the source's)"))
        .chain(
            comparison
                .target_only
                .iter()
                .map(|c| format!("{c} (only the target's)")),
        )
        .collect();
    if !left_out.is_empty() {
        notes.insert(0, format!("compared without {}.", left_out.join(", ")));
    }
    Ok(Ok(Table {
        source: label(s),
        target: label(t),
        triggers,
        added: comparison.count(RowStatus::OnlySource),
        removed: comparison.count(RowStatus::OnlyTarget),
        changed: comparison.count(RowStatus::Different),
        deletes: statements(false, false, true),
        upserts,
        notes,
        name,
    }))
}

fn written(
    comparison: &Comparison,
    source: &DataSide,
    target: &DataSide,
    statements: Statements,
    table: &str,
    dialect: Dialect,
    quote: Quote,
) -> Vec<String> {
    if !(statements.insert || statements.update || statements.delete) {
        return Vec::new();
    }
    data_compare::script(
        comparison,
        source,
        target,
        Direction::TargetLikeSource,
        statements,
        table,
        dialect,
        quote,
    )
}

/// The script of `plan`: its header when `heading`, the rows added and
/// changed with referenced tables first, then those removed with
/// referencing tables first; batches ended by `separator`. The target's
/// triggers are off meanwhile unless `fire_triggers`, where the server
/// can turn them off.
pub fn script(
    dialect: Dialect,
    plan: &Plan,
    separator: &str,
    heading: Option<&Heading>,
    fire_triggers: bool,
) -> String {
    let changing = |t: &&Table| !t.upserts.is_empty() || !t.deletes.is_empty();
    let triggered: Vec<&Table> = plan
        .tables
        .iter()
        .filter(changing)
        .filter(|t| t.triggers)
        .collect();
    let switches: Vec<[String; 2]> = match fire_triggers {
        true => Vec::new(),
        false => triggered
            .iter()
            .filter_map(|t| data_compare::triggers_off(dialect, &t.name))
            .collect(),
    };
    let mut text = String::new();
    if let Some(heading) = heading {
        text.push_str(&schema_compare::heading_lines("the rows of ", heading));
        text.push_str(
            "-- Run it on the target, in one transaction where the server has them: \
             wds run --transaction.\n",
        );
        for (table, why) in &plan.skipped {
            text.push_str(&format!("-- Not compared: {table}: {why}\n"));
        }
        for table in &plan.tables {
            for note in &table.notes {
                text.push_str(&format!("-- {}: {note}\n", table.target));
            }
        }
        if switches.is_empty() {
            for table in &triggered {
                text.push_str(&format!(
                    "-- {}: its triggers run for these rows.\n",
                    table.target
                ));
            }
        }
        text.push('\n');
    }
    let mut sections = Vec::new();
    if !switches.is_empty() {
        let off: Vec<String> = switches.iter().map(|[off, _]| off.clone()).collect();
        sections.push(format!(
            "-- Triggers off while the rows change\n{}",
            wds_catalog::script(&off, separator)
        ));
    }
    let tables = |upserts: bool| -> String {
        let mut text = String::new();
        let ordered: Box<dyn Iterator<Item = &Table>> = match upserts {
            true => Box::new(plan.tables.iter()),
            false => Box::new(plan.tables.iter().rev()),
        };
        for table in ordered {
            let (statements, counts) = match upserts {
                true => (
                    &table.upserts,
                    format!("{} added, {} changed", table.added, table.changed),
                ),
                false => (&table.deletes, format!("{} removed", table.removed)),
            };
            if !statements.is_empty() {
                text.push_str(&format!("\n-- {}: {counts}\n", table.target));
                text.push_str(&wds_catalog::script(statements, separator));
            }
        }
        text
    };
    for (heading, body) in [
        (
            "Rows added and changed, referenced tables first",
            tables(true),
        ),
        ("Rows removed, referencing tables first", tables(false)),
    ] {
        if !body.is_empty() {
            sections.push(format!("-- {heading}\n{body}"));
        }
    }
    if !switches.is_empty() {
        let on: Vec<String> = switches.iter().map(|[_, on]| on.clone()).collect();
        sections.push(format!(
            "-- Triggers on again\n{}",
            wds_catalog::script(&on, separator)
        ));
    }
    match plan.tables.iter().any(|t| changing(&t)) {
        true => text.push_str(&sections.join("\n")),
        false => text.push_str("-- Nothing to change.\n"),
    }
    text
}
