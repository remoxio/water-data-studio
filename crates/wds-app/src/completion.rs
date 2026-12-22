//! Auto completion in query windows: the server's SQL keywords, schemas,
//! their tables, views, functions and types, and the columns of tables. The
//! lists are read when first needed and kept until the database changes or
//! Refresh Auto Complete.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::input::{CompletionProvider, Rope, RopeExt};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, Range, TextEdit,
};
use wds_catalog::completion::{
    Context, TableRef, context_at, expects_table, in_literal_or_comment, table_refs,
};
use wds_catalog::{Dialect, Quote};

use crate::connections::Connections;
use crate::options::{self, Options};
use crate::servers::ServerId;

const LIMIT: usize = 300;

/// A list read from the server.
#[derive(Clone, PartialEq, Eq, Hash)]
enum List {
    Keywords,
    Schemas,
    CurrentSchema,
    Objects(String),
    Columns(String, String),
}

impl List {
    fn query(&self, dialect: Dialect) -> (&'static str, Vec<String>) {
        let queries = dialect.completion();
        match self {
            List::Keywords => (queries.keywords, vec![]),
            List::Schemas => (queries.schemas, vec![]),
            List::CurrentSchema => (queries.current_schema.unwrap_or_default(), vec![]),
            List::Objects(schema) => (
                queries.objects,
                vec![schema.clone(); queries.objects_params],
            ),
            List::Columns(schema, table) => (queries.columns, vec![schema.clone(), table.clone()]),
        }
    }
}

/// Names, each with what it is: "table", a column's type, …
type Names = Rc<Vec<(String, String)>>;

/// Where the window's queries run.
pub struct Location {
    pub server: ServerId,
    pub database: String,
    pub schema: Option<String>,
}

struct Inner {
    servers: WeakEntity<Connections>,
    dialect: Dialect,
    location: RefCell<Location>,
    lists: RefCell<HashMap<List, Names>>,
}

pub struct SqlCompletions(Rc<Inner>);

/// A table's columns, (name, type), and what qualifies them in the statement.
pub struct TableColumns {
    pub qualifier: String,
    pub columns: Vec<(String, String)>,
}

impl SqlCompletions {
    pub fn new(servers: WeakEntity<Connections>, dialect: Dialect, location: Location) -> Self {
        Self(Rc::new(Inner {
            servers,
            dialect,
            location: RefCell::new(location),
            lists: RefCell::default(),
        }))
    }

    /// Reads what every completion needs, ahead of the first one.
    pub fn preload(&self, cx: &mut App) {
        let inner = self.0.clone();
        cx.spawn(async move |cx| {
            inner.load(inner.base_lists(), cx).await;
            // The session's schema is known now: its objects.
            inner.load(inner.base_lists(), cx).await
        })
        .detach();
    }

    pub fn set_database(&self, database: String, cx: &mut App) {
        {
            let mut location = self.0.location.borrow_mut();
            location.database = database;
            location.schema = None;
        }
        self.refresh(cx);
    }

    /// Forgets the lists, and reads them again.
    pub fn refresh(&self, cx: &mut App) {
        self.0.lists.borrow_mut().clear();
        self.preload(cx);
    }

    pub fn dialect(&self) -> Dialect {
        self.0.dialect
    }

    /// The columns of the tables `refs` name; names that are not tables or
    /// views are left out.
    pub fn columns_of(&self, refs: Vec<TableRef>, cx: &mut App) -> Task<Vec<TableColumns>> {
        let inner = self.0.clone();
        cx.spawn(async move |cx| {
            inner.load(inner.base_lists(), cx).await;
            for _ in 0..3 {
                let mut wanted = Vec::new();
                for r in &refs {
                    if let Some((schema, table)) = inner.table(&r.name, &mut wanted) {
                        wanted.push(List::Columns(schema, table));
                    }
                }
                let mut seen = HashSet::new();
                wanted.retain(|list| inner.list(list).is_none() && seen.insert(list.clone()));
                if wanted.is_empty() {
                    break;
                }
                inner.load(wanted, cx).await;
            }
            refs.iter()
                .filter_map(|r| {
                    let (schema, table) = inner.table(&r.name, &mut Vec::new())?;
                    let columns = inner.list(&List::Columns(schema, table))?;
                    let qualifier = r.alias.clone().or_else(|| r.name.last().cloned())?;
                    (!columns.is_empty()).then(|| TableColumns {
                        qualifier,
                        columns: columns.to_vec(),
                    })
                })
                .collect()
        })
    }

    /// What `name` stands for in a statement naming `refs`: (schema, name,
    /// kind) of a table, a view, a routine, … or `None`. An alias stands
    /// for its table, and so does a column's qualifier.
    pub fn object_at(
        &self,
        name: Vec<String>,
        refs: Vec<TableRef>,
        cx: &mut App,
    ) -> Task<Option<(String, String, String)>> {
        let inner = self.0.clone();
        cx.spawn(async move |cx| {
            inner.load(inner.base_lists(), cx).await;
            // Read every list a reading of the name needs, then pick.
            for _ in 0..3 {
                let mut wanted = Vec::new();
                let found = inner.object_at(&name, &refs, &mut wanted);
                wanted.retain(|list| inner.list(list).is_none());
                if wanted.is_empty() {
                    return found;
                }
                inner.load(wanted, cx).await;
            }
            inner.object_at(&name, &refs, &mut Vec::new())
        })
    }

    /// A column's name as auto completion writes it.
    pub fn name_text(&self, name: &str, cx: &App) -> String {
        let style = Style::new(cx.global::<Options>(), self.0.dialect);
        style.name(name, style.quote_columns)
    }
}

impl Inner {
    /// The schemas whose objects need no schema: the window's, then the
    /// dialect's default one; the window's database where databases are
    /// schemas.
    fn search_schemas(&self) -> Vec<String> {
        let default = self.dialect.completion().default_schema;
        if !self.dialect.has_schemas() {
            // SQLite's database is a file; its schema is "main".
            return match default {
                "" => vec![self.location.borrow().database.clone()],
                default => vec![default.into()],
            };
        }
        let current = self.location.borrow().schema.clone().or_else(|| {
            self.list(&List::CurrentSchema)?
                .first()
                .map(|(schema, _)| schema.clone())
        });
        let mut schemas = vec![current.unwrap_or_else(|| default.into())];
        if schemas[0] != default {
            schemas.push(default.into());
        }
        schemas
    }

    fn base_lists(&self) -> Vec<List> {
        let mut lists = vec![List::Keywords, List::Schemas];
        if self.dialect.completion().current_schema.is_some() {
            lists.push(List::CurrentSchema);
        }
        lists.extend(self.search_schemas().into_iter().map(List::Objects));
        lists
    }

    fn list(&self, list: &List) -> Option<Names> {
        self.lists.borrow().get(list).cloned()
    }

    /// Reads the lists not read yet; a list that fails stays unread.
    async fn load(self: &Rc<Self>, lists: Vec<List>, cx: &mut AsyncApp) {
        let missing: Vec<List> = lists
            .into_iter()
            .filter(|list| self.list(list).is_none())
            .collect();
        if missing.is_empty() {
            return;
        }
        let (server, database) = {
            let location = self.location.borrow();
            (location.server.clone(), location.database.clone())
        };
        let read = |queries, cx: &mut AsyncApp| {
            self.servers
                .update(cx, |servers, _| {
                    servers.query_all(&server, &database, queries)
                })
                .ok()
        };
        let queries = missing
            .iter()
            .map(|list| list.query(self.dialect))
            .collect();
        let Some(done) = read(queries, cx) else {
            return;
        };
        let results: Vec<Option<Vec<wds_catalog::Row>>> = match done.await {
            Ok(results) => results.into_iter().map(Some).collect(),
            // One list the server cannot give must not cost the others.
            Err(_) if missing.len() > 1 => {
                let mut results = Vec::new();
                for list in &missing {
                    let Some(done) = read(vec![list.query(self.dialect)], cx) else {
                        return;
                    };
                    results.push(done.await.ok().and_then(|mut rows| rows.pop()));
                }
                results
            }
            Err(_) => return,
        };
        if self.location.borrow().database != database {
            return;
        }
        let text = wds_catalog::tree::text;
        let mut lists = self.lists.borrow_mut();
        for (list, rows) in missing
            .into_iter()
            .zip(results)
            .filter_map(|(list, rows)| Some((list, rows?)))
        {
            let names = rows
                .iter()
                .map(|row| (text(row, 0), text(row, 1)))
                .collect();
            lists.insert(list, Rc::new(names));
        }
    }

    fn schema_named(&self, name: &str) -> Option<String> {
        self.list(&List::Schemas)?
            .iter()
            .map(|(schema, _)| schema)
            .find(|schema| schema.eq_ignore_ascii_case(name))
            .cloned()
    }

    fn object_named(&self, schema: &str, name: &str) -> Option<String> {
        self.list(&List::Objects(schema.to_owned()))?
            .iter()
            .map(|(object, _)| object)
            .find(|object| object.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// The schema and name of a table written as `name`, with or without its
    /// schema. Lists not read yet are added to `wanted`.
    fn table(&self, name: &[String], wanted: &mut Vec<List>) -> Option<(String, String)> {
        match name {
            [table] => {
                let schemas = self.search_schemas();
                wanted.extend(schemas.iter().cloned().map(List::Objects));
                schemas.into_iter().find_map(|schema| {
                    let table = self.object_named(&schema, table)?;
                    Some((schema, table))
                })
            }
            [schema, table] => {
                let schema = self.schema_named(schema)?;
                wanted.push(List::Objects(schema.clone()));
                let table = self.object_named(&schema, table)?;
                Some((schema, table))
            }
            _ => None,
        }
    }

    /// The table `qualifier` stands for: an alias, a table the statement
    /// names, or a table of the search schemas.
    fn qualified_table(
        &self,
        qualifier: &str,
        refs: &[TableRef],
        wanted: &mut Vec<List>,
    ) -> Option<(String, String)> {
        let named = refs
            .iter()
            .find(|r| {
                r.alias
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(qualifier))
            })
            .or_else(|| {
                refs.iter().find(|r| {
                    r.alias.is_none()
                        && r.name
                            .last()
                            .is_some_and(|n| n.eq_ignore_ascii_case(qualifier))
                })
            });
        match named {
            Some(r) => self.table(&r.name, wanted),
            None => self.table(&[qualifier.to_owned()], wanted),
        }
    }

    /// See [`SqlCompletions::object_at`].
    fn object_at(
        &self,
        name: &[String],
        refs: &[TableRef],
        wanted: &mut Vec<List>,
    ) -> Option<(String, String, String)> {
        let named = refs
            .iter()
            .find(|r| {
                r.alias
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&name[0]))
            })
            .or_else(|| {
                refs.iter().find(|r| {
                    r.alias.is_none()
                        && r.name
                            .last()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&name[0]))
                })
            });
        let mut readings: Vec<&[String]> = Vec::new();
        if let Some(r) = named.filter(|_| name.len() <= 2) {
            readings.push(&r.name);
        }
        // schema.table, database.schema.table, then table.column and
        // schema.table.column.
        match name.len() {
            1 => readings.push(name),
            2 => readings.extend([name, &name[..1]]),
            _ => readings.extend([&name[name.len() - 2..], &name[..2]]),
        }
        let (schema, object) = readings
            .into_iter()
            .find_map(|reading| self.table(reading, wanted))?;
        let kind = self
            .list(&List::Objects(schema.clone()))?
            .iter()
            .find(|(name, _)| *name == object)
            .map(|(_, kind)| kind.clone())?;
        Some((schema, object, kind))
    }

    /// The offers for `context`, and the lists they need that are not read.
    fn offers(
        &self,
        context: &Context,
        refs: &[TableRef],
        tables_only: bool,
    ) -> (Vec<Offer>, Vec<List>) {
        let mut wanted = Vec::new();
        let mut offers = Vec::new();
        let mut add = |list: &List, kind: Kind, wanted: &mut Vec<List>| {
            wanted.push(list.clone());
            if let Some(names) = self.list(list) {
                let schema = match (list, context.qualifiers.is_empty()) {
                    (List::Objects(schema), true) => schema.clone(),
                    _ => String::new(),
                };
                offers.extend(names.iter().map(|(name, detail)| Offer {
                    name: name.clone(),
                    detail: match kind {
                        Kind::Keyword => "keyword".into(),
                        Kind::Schema => "schema".into(),
                        _ => detail.clone(),
                    },
                    kind,
                    schema: schema.clone(),
                }));
            }
        };
        match context.qualifiers.as_slice() {
            [] => {
                if !tables_only {
                    add(&List::Keywords, Kind::Keyword, &mut wanted);
                    // The columns of the statement's tables.
                    for table_ref in refs {
                        if let Some((schema, table)) = self.table(&table_ref.name, &mut wanted) {
                            add(&List::Columns(schema, table), Kind::Column, &mut wanted);
                        }
                    }
                }
                add(&List::Schemas, Kind::Schema, &mut wanted);
                for schema in self.search_schemas() {
                    add(&List::Objects(schema), Kind::Object, &mut wanted);
                }
            }
            [qualifier] => {
                if let Some(schema) = self.schema_named(qualifier) {
                    add(&List::Objects(schema), Kind::Object, &mut wanted);
                }
                if let Some((schema, table)) = self.qualified_table(qualifier, refs, &mut wanted) {
                    add(&List::Columns(schema, table), Kind::Column, &mut wanted);
                }
            }
            [schema, table] => {
                if let Some((schema, table)) =
                    self.table(&[schema.clone(), table.clone()], &mut wanted)
                {
                    add(&List::Columns(schema, table), Kind::Column, &mut wanted);
                }
            }
            _ => {}
        }
        wanted.retain(|list| self.list(list).is_none());
        (offers, wanted)
    }
}

/// In the order offers of the same name are listed.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Column,
    Keyword,
    Schema,
    Object,
}

struct Offer {
    name: String,
    detail: String,
    kind: Kind,
    /// The schema of an object offered without one.
    schema: String,
}

/// How a name is inserted, by the dialect's Scripts options.
struct Style {
    dialect: Dialect,
    quote_tables: Quote,
    quote_columns: Quote,
    case: String,
    with_schema: bool,
}

impl Style {
    fn new(options: &Options, dialect: Dialect) -> Self {
        let keys = options::script_keys(dialect);
        Self {
            dialect,
            quote_tables: options.quoting(keys.quote_table_completion),
            quote_columns: options.quoting(keys.quote_column_completion),
            case: options.text(keys.completion_case),
            with_schema: keys.completion_schema.is_some_and(|key| options.check(key)),
        }
    }

    fn text(&self, offer: &Offer) -> String {
        let quote = match offer.kind {
            Kind::Keyword => return offer.name.clone(),
            Kind::Column => self.quote_columns,
            Kind::Schema | Kind::Object => self.quote_tables,
        };
        let name = self.name(&offer.name, quote);
        if self.with_schema && offer.kind == Kind::Object && !offer.schema.is_empty() {
            format!("{}.{name}", self.name(&offer.schema, quote))
        } else {
            name
        }
    }

    fn name(&self, name: &str, quote: Quote) -> String {
        let quoted = self.dialect.name(name, quote);
        // A name that needs no quotes may change case: the server folds it.
        if quoted != name {
            return quoted;
        }
        match self.case.as_str() {
            "Upper" => name.to_uppercase(),
            "Lower" => name.to_lowercase(),
            _ => name.to_owned(),
        }
    }
}

impl CompletionProvider for SqlCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let none = || Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        let source = text.to_string();
        let context = context_at(&source, offset);
        let invoked = trigger.trigger_kind == CompletionTriggerKind::INVOKED;
        if (context.qualifiers.is_empty() && context.word.is_empty() && !invoked)
            || context.word.starts_with(|c: char| c.is_ascii_digit())
            || in_literal_or_comment(&source, offset)
        {
            return none();
        }
        let refs = table_refs(&source, offset);
        let tables_only = expects_table(&source, offset);
        let range = Range::new(
            text.offset_to_position(context.start),
            text.offset_to_position(offset),
        );
        let style = Style::new(cx.global::<Options>(), self.0.dialect);
        let inner = self.0.clone();
        cx.spawn(async move |cx| {
            inner.load(inner.base_lists(), cx).await;
            // Each list read can resolve a name that needs another one.
            let mut offers = Vec::new();
            for _ in 0..3 {
                let (found, wanted) = inner.offers(&context, &refs, tables_only);
                offers = found;
                if wanted.is_empty() {
                    break;
                }
                inner.load(wanted, cx).await;
            }
            Ok(CompletionResponse::Array(items(
                offers, &context, range, &style,
            )))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, cx: &mut App) -> bool {
        !new_text.is_empty() && cx.global::<Options>().check(options::AUTO_COMPLETE)
    }
}

/// Completes a statement's part, as if `prefix` came before it: a WHERE
/// condition after `SELECT * FROM table WHERE `. The prefix is one line.
pub struct PartCompletions {
    pub inner: Rc<SqlCompletions>,
    pub prefix: String,
}

impl CompletionProvider for PartCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let whole = Rope::from_str(&format!("{}{}", self.prefix, text));
        let shift = whole.offset_to_position(self.prefix.len()).character;
        let found = (self.inner.clone() as Rc<dyn CompletionProvider>).completions(
            &whole,
            offset + self.prefix.len(),
            trigger,
            window,
            cx,
        );
        cx.spawn(async move |_| {
            let CompletionResponse::Array(mut items) = found.await? else {
                return Ok(CompletionResponse::Array(Vec::new()));
            };
            for item in &mut items {
                if let Some(CompletionTextEdit::Edit(edit)) = &mut item.text_edit {
                    for at in [&mut edit.range.start, &mut edit.range.end] {
                        if at.line == 0 {
                            at.character = at.character.saturating_sub(shift);
                        }
                    }
                }
            }
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
        self.inner.is_completion_trigger(offset, new_text, cx)
    }
}

fn items(
    mut offers: Vec<Offer>,
    context: &Context,
    range: Range,
    style: &Style,
) -> Vec<CompletionItem> {
    let word = context.word.to_lowercase();
    offers.retain(|offer| offer.name.to_lowercase().starts_with(&word));
    offers.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then((a.kind as u8).cmp(&(b.kind as u8)))
    });
    offers.dedup_by(|a, b| a.name == b.name && a.detail == b.detail);
    offers.truncate(LIMIT);
    offers
        .into_iter()
        .map(|offer| CompletionItem {
            label: offer.name.clone(),
            kind: Some(match offer.kind {
                Kind::Keyword => CompletionItemKind::KEYWORD,
                Kind::Schema => CompletionItemKind::MODULE,
                Kind::Object => CompletionItemKind::CLASS,
                Kind::Column => CompletionItemKind::FIELD,
            }),
            detail: Some(offer.detail.clone()),
            filter_text: Some(context.word.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range,
                new_text: style.text(&offer),
            })),
            ..Default::default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{Dialect, Kind, Offer, Options, Style};

    fn table(name: &str, schema: &str) -> Offer {
        Offer {
            name: name.into(),
            detail: String::new(),
            kind: Kind::Object,
            schema: schema.into(),
        }
    }

    #[test]
    fn inserted_names_follow_the_scripts_options() {
        let mut options = Options::default();
        let style = Style::new(&options, Dialect::SqlServer);
        assert_eq!(style.text(&table("stations", "hydro")), "stations");
        assert_eq!(style.text(&table("two words", "hydro")), "[two words]");
        options.set("sqlserver.completion_schema", Value::Bool(true));
        options.set(
            "sqlserver.quote_table_completion",
            Value::String("[name]".into()),
        );
        let style = Style::new(&options, Dialect::SqlServer);
        assert_eq!(
            style.text(&table("stations", "hydro")),
            "[hydro].[stations]"
        );
        assert_eq!(style.text(&table("stations", "")), "[stations]");
    }
}
