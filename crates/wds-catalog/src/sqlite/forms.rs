//! The object forms for SQLite. Its views, indexes and triggers cannot be
//! altered: Alter makes them again, a view with its triggers, which
//! dropping it drops. Tables are in [`table`]. SQLite has no privileges, and
//! no Create Database: a database is a file.

use super::{Sqlite, ddl, table};
use crate::forms::{
    DatabaseFeatures, DatabaseReads, Forms, IndexFeatures, NewDatabase, SampleType, SyntaxCheck,
    TABLE_PLACEHOLDER, TableFeatures, TriggerDef, TypeModifiers, ViewDef, sample, sized, timed,
};
use crate::index::{IndexColumn, IndexDef};
use crate::scripts::Reads;
use crate::table::{ColumnGrant, ConstraintKind, Privilege, TableDef};
use crate::tree::text;
use crate::{Folder, Kind, Quote, Row};

/// The columns of a table: (name, type). Takes the database and table.
const TABLE_COLUMNS: &str = "\
select name, type from pragma_table_xinfo(?2, ?1) where hidden <> 1 order by cid";

/// Takes the database.
const TABLES: &str = "\
select name from pragma_table_list where schema = ? and type = 'table'
and name not like 'sqlite\\_%' escape '\\'
order by 1";

const NO_GRANTS: &str = "select '', '', '' where 1 = 0";

const DATABASES: &str = "\
select name from pragma_database_list where name <> 'temp' order by seq";

const NONE: &str = "select '', '' where 1 = 0";

/// The types SQLite gives a column's values, then other names it reads as
/// those.
const DATA_TYPES: &str = "\
select column1 from (values ('INTEGER'), ('REAL'), ('TEXT'), ('BLOB'), ('NUMERIC'), ('ANY'),
  ('BOOLEAN'), ('DATE'), ('DATETIME'), ('DECIMAL'), ('VARCHAR'))";

/// One row: NOT NULL constraints have no names.
const SERVER: &str = "select '0'";

/// One row: whether the index is unique, and the statement that made it,
/// NULL for one SQLite makes for a key. Takes the database, the table and
/// the index.
const INDEX: &str = "\
select i.\"unique\", s.sql from pragma_index_list(?2, ?1) i
left join sqlite_schema s on ?1 = 'main' and s.type = 'index' and s.name = i.name
where i.name = ?3";

/// A key index's columns: (name, '1' when descending). Takes the database,
/// the table and the index.
const INDEX_COLUMNS: &str = "\
select name, \"desc\" from pragma_index_xinfo(?3, ?1) where key = 1 and ?2 is not null
order by seqno";

/// One row: the statement that made the view or trigger. Takes the
/// database and its name.
const DEFINITION: &str = "\
select sql from sqlite_schema where ?1 = 'main' and type in ('view', 'trigger') and name = ?2";

/// The statements of a view's triggers. Takes the database and the view.
const VIEW_TRIGGERS: &str = "\
select sql from sqlite_schema where ?1 = 'main' and type = 'trigger' and tbl_name = ?2
order by name";

/// `statement` with what it makes, or a trigger's table (`span`), named
/// `name` instead.
fn renamed(statement: &str, span: Option<(usize, usize)>, text: &str) -> String {
    match span {
        Some((start, end)) => format!("{}{text}{}", &statement[..start], &statement[end..]),
        None => statement.to_owned(),
    }
}

impl Forms for Sqlite {
    fn has_form(&self, kind: Folder) -> bool {
        matches!(
            kind,
            Folder::Tables | Folder::Views | Folder::Indexes | Folder::Triggers
        )
    }

    /// SQLite's DDL is transactional.
    fn syntax_check(&self) -> Option<SyntaxCheck> {
        Some(SyntaxCheck::RolledBack)
    }

    fn has_comments(&self) -> bool {
        false
    }

    fn prelude(&self, _schema: &str) -> Option<String> {
        None
    }

    fn other_database(&self, registered: &str, _database: &str) -> String {
        registered.to_owned()
    }

    fn database_features(&self) -> DatabaseFeatures {
        DatabaseFeatures {
            template: false,
            tablespace: None,
            charset: false,
        }
    }

    fn database_lists(&self) -> Reads {
        Vec::new()
    }

    fn database_pages(&self, registered: &str, database: &str) -> DatabaseReads {
        super::database::pages(registered, database)
    }

    fn create_database(&self, database: &NewDatabase, quote: Quote) -> String {
        ddl::create_schema(&database.name, quote)
    }

    fn drop_database(&self, database: &str, quote: Quote) -> String {
        ddl::drop_schema(database, quote)
    }

    fn create_schema(&self, schema: &str, quote: Quote) -> String {
        ddl::create_schema(schema, quote)
    }

    fn drop_schema(&self, schema: &str, quote: Quote) -> String {
        ddl::drop_schema(schema, quote)
    }

    fn table_features(&self) -> TableFeatures {
        TableFeatures {
            new_column_type: "TEXT",
            column_collation: true,
            identity: false,
            row_guid: false,
            rules: false,
            extended_properties: false,
            tablespace: None,
            moves: false,
            storage_parameters: false,
            temporary: true,
            arrays: false,
            constraint_kinds: &[
                ConstraintKind::PrimaryKey,
                ConstraintKind::Unique,
                ConstraintKind::ForeignKey,
                ConstraintKind::Check,
            ],
            actions: &[
                "NO ACTION",
                "RESTRICT",
                "SET NULL",
                "SET DEFAULT",
                "CASCADE",
            ],
            match_types: &[],
            deferrable: true,
            key_index_types: &[],
            owner: false,
            constraint_comments: false,
            key_tablespace: false,
        }
    }

    /// No tablespaces or roles.
    fn table_lists(&self, _schema: &str) -> Reads {
        vec![
            (DATABASES, vec![]),
            (NONE, vec![]),
            (NONE, vec![]),
            (DATA_TYPES, vec![]),
            (SERVER, vec![]),
        ]
    }

    fn collations(&self) -> Option<&'static str> {
        Some("select name from pragma_collation_list order by 1")
    }

    fn table_reads(&self, schema: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), name.to_owned()];
        vec![(table::TABLE, named.clone()), (table::DEPENDENTS, named)]
    }

    fn table_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> TableDef {
        let statement = rows
            .first()
            .and_then(|rows| rows.first())
            .map(|row| text(row, 0))
            .unwrap_or_default();
        let dependents = rows
            .get(1)
            .into_iter()
            .flatten()
            .map(|row| text(row, 0))
            .collect();
        table::parse(schema, name, &statement, dependents)
    }

    fn table_columns(&self) -> &'static str {
        TABLE_COLUMNS
    }

    fn sample_types(&self) -> &'static [SampleType] {
        const TYPES: [SampleType; 5] = [
            sample("INTEGER"),
            sample("REAL"),
            sized("VARCHAR", "40"),
            sample("TEXT"),
            timed("DATE"),
        ];
        &TYPES
    }

    /// What other databases' types take, which SQLite reads but ignores.
    fn type_modifiers(&self, data_type: &str) -> TypeModifiers {
        let upper = data_type.to_ascii_uppercase();
        let numeric = matches!(upper.as_str(), "DECIMAL" | "NUMERIC");
        TypeModifiers {
            length: upper.contains("CHAR"),
            precision: numeric,
            scale: numeric,
            collation: !numeric,
            ..TypeModifiers::default()
        }
    }

    fn create_table(&self, def: &TableDef, quote: Quote) -> Vec<String> {
        vec![table::create(def, &def.name, quote)]
    }

    fn alter_table(&self, old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
        table::alter(old, new, quote)
    }

    /// SQLite drops no constraint but by making its table again.
    fn drop_constraint(&self, _schema: &str, _table: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }

    fn index_features(&self) -> IndexFeatures {
        IndexFeatures {
            method: "",
            method_hint: "",
            default_method: "",
            tablespace: None,
            include: false,
            comment: false,
            predicate: true,
        }
    }

    /// No tablespaces or kinds of index.
    fn index_lists(&self, schema: &str) -> Reads {
        vec![
            (DATABASES, vec![]),
            (TABLES, vec![schema.to_owned()]),
            (NONE, vec![]),
            (NONE, vec![]),
            ("select ''", vec![]),
        ]
    }

    fn index_tables(&self) -> &'static str {
        TABLES
    }

    fn index_reads(&self, schema: &str, table: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), table.to_owned(), name.to_owned()];
        vec![(INDEX, named.clone()), (INDEX_COLUMNS, named)]
    }

    /// Its columns and condition as its statement writes them; those of an
    /// index SQLite makes for a key, as SQLite tells them.
    fn index_def(
        &self,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
    ) -> Option<IndexDef> {
        let row = rows.first()?.first()?;
        let definition = text(row, 1);
        let (columns, predicate) = match ddl::index_parts(&definition) {
            Some((columns, predicate)) => (
                columns
                    .into_iter()
                    .map(|(column, descending)| {
                        let expression = !ddl::is_name(&column);
                        IndexColumn {
                            name: if expression {
                                column
                            } else {
                                ddl::unquoted(&column)
                            },
                            expression,
                            descending,
                        }
                    })
                    .collect(),
                predicate,
            ),
            None => (
                rows.get(1)
                    .into_iter()
                    .flatten()
                    .map(|row| IndexColumn {
                        name: text(row, 0),
                        expression: false,
                        descending: text(row, 1) == "1",
                    })
                    .collect(),
                String::new(),
            ),
        };
        Some(IndexDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            table: table.to_owned(),
            unique: text(row, 0) == "1",
            columns,
            predicate,
            definition,
            ..IndexDef::default()
        })
    }

    fn create_index(&self, def: &IndexDef, quote: Quote) -> Vec<String> {
        let columns: Vec<String> = def
            .columns
            .iter()
            .map(|column| {
                let name = if column.expression {
                    column.name.clone()
                } else {
                    ddl::name(&column.name, quote)
                };
                if column.descending {
                    format!("{name} DESC")
                } else {
                    name
                }
            })
            .collect();
        let unique = if def.unique { "UNIQUE " } else { "" };
        let mut statement = format!(
            "CREATE {unique}INDEX {} ON {} ({})",
            ddl::name(&def.name, quote),
            ddl::name(&def.table, quote),
            columns.join(", ")
        );
        if !def.predicate.trim().is_empty() {
            statement.push_str(&format!("\nWHERE {}", def.predicate.trim()));
        }
        vec![statement]
    }

    /// SQLite alters no index: it is made again.
    fn alter_index(
        &self,
        old: &IndexDef,
        new: &IndexDef,
        _default_tablespace: &str,
        quote: Quote,
    ) -> Vec<String> {
        fn kept(def: &IndexDef) -> (&String, bool, &Vec<IndexColumn>, &str) {
            (&def.name, def.unique, &def.columns, def.predicate.trim())
        }
        if kept(old) == kept(new) {
            return Vec::new();
        }
        let mut statements = vec![self.drop_index(&old.schema, &old.table, &old.name, quote)];
        statements.extend(self.create_index(new, quote));
        statements
    }

    fn drop_index(&self, schema: &str, _table: &str, name: &str, quote: Quote) -> String {
        format!("DROP INDEX {}", ddl::qualified(schema, name, quote))
    }

    fn new_view_source(&self) -> &'static str {
        "AS\nSELECT "
    }

    fn view_reads(&self, schema: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), name.to_owned()];
        vec![(DEFINITION, named.clone()), (VIEW_TRIGGERS, named)]
    }

    fn view_def(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Option<ViewDef> {
        let source = text(rows.first()?.first()?, 0);
        Some(ViewDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            source,
            dependents: rows
                .get(1)
                .into_iter()
                .flatten()
                .map(|row| text(row, 0))
                .collect(),
            ..ViewDef::default()
        })
    }

    fn create_view(
        &self,
        schema: &str,
        name: &str,
        source: &str,
        _comment: &str,
        _materialized: bool,
        quote: Quote,
    ) -> Vec<String> {
        vec![format!(
            "CREATE VIEW {}\n{source}",
            ddl::qualified(schema, name, quote)
        )]
    }

    /// Made again, named as the form says, and its triggers with it.
    fn alter_view(&self, old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
        if old.name == new.name && old.source.trim() == new.source.trim() {
            return Vec::new();
        }
        let source = new.source.trim();
        // SQLite keeps no database in the CREATEs: an attached one's is put back.
        let view = ddl::qualified(&old.schema, &new.name, quote);
        let mut statements = vec![
            self.drop_view(&old.schema, &old.name, false, quote),
            renamed(source, ddl::created_name(source), &view),
        ];
        statements.extend(old.dependents.iter().map(|trigger| {
            let trigger = match old.name == new.name {
                true => trigger.clone(),
                false => renamed(
                    trigger,
                    ddl::trigger_table(trigger),
                    &ddl::name(&new.name, quote),
                ),
            };
            match ddl::created_name(&trigger) {
                Some((start, end))
                    if !old.schema.is_empty() && !trigger[start..end].contains('.') =>
                {
                    let name =
                        format!("{}.{}", ddl::name(&old.schema, quote), &trigger[start..end]);
                    renamed(&trigger, Some((start, end)), &name)
                }
                _ => trigger,
            }
        }));
        statements
    }

    fn drop_view(&self, schema: &str, name: &str, _materialized: bool, quote: Quote) -> String {
        format!("DROP VIEW {}", ddl::qualified(schema, name, quote))
    }

    fn drop_table(&self, schema: &str, name: &str, quote: Quote) -> String {
        format!("DROP TABLE {}", ddl::qualified(schema, name, quote))
    }

    fn new_trigger_body(&self, _kind: Kind, _schema: &str, table: &str, quote: Quote) -> String {
        let table = if table.is_empty() {
            TABLE_PLACEHOLDER.to_owned()
        } else {
            ddl::name(table, quote)
        };
        format!("AFTER INSERT ON {table}\nFOR EACH ROW\nBEGIN\n  SELECT 1;\nEND")
    }

    fn trigger_reads(&self, _kind: Kind, schema: &str, _table: &str, name: &str) -> Reads {
        vec![(DEFINITION, vec![schema.to_owned(), name.to_owned()])]
    }

    /// What follows its name in the statement that made it.
    fn trigger_def(
        &self,
        _kind: Kind,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Option<TriggerDef> {
        let statement = text(rows.first()?.first()?, 0);
        let (_, end) = ddl::created_name(&statement)?;
        Some(TriggerDef {
            schema: schema.to_owned(),
            table: table.to_owned(),
            name: name.to_owned(),
            body: statement[end..].trim().to_owned(),
        })
    }

    fn create_trigger(&self, _kind: Kind, def: &TriggerDef, quote: Quote) -> String {
        format!(
            "CREATE TRIGGER {} {}",
            ddl::name(&def.name, quote),
            def.body.trim()
        )
    }

    fn alter_trigger(
        &self,
        kind: Kind,
        old: &TriggerDef,
        new: &TriggerDef,
        quote: Quote,
    ) -> Vec<String> {
        if old.name == new.name && old.body.trim() == new.body.trim() {
            return Vec::new();
        }
        vec![
            self.drop_trigger(kind, &old.schema, &old.table, &old.name, quote),
            self.create_trigger(kind, new, quote),
        ]
    }

    fn drop_trigger(
        &self,
        _kind: Kind,
        schema: &str,
        _table: &str,
        name: &str,
        quote: Quote,
    ) -> String {
        format!("DROP TRIGGER {}", ddl::qualified(schema, name, quote))
    }

    fn drop_routine(&self, _folder: Folder, _schema: &str, _name: &str, _quote: Quote) -> String {
        String::new()
    }

    fn privileges(&self, _folder: Folder) -> &'static [Privilege] {
        &[]
    }

    fn column_privileges(&self) -> &'static [Privilege] {
        &[]
    }

    fn column_grants(&self) -> &'static str {
        NO_GRANTS
    }

    fn column_grant_list(&self, _rows: &[Row]) -> Vec<ColumnGrant> {
        Vec::new()
    }

    fn alter_column_grants(
        &self,
        _schema: &str,
        _table: &str,
        _grantee: &str,
        _old: &[ColumnGrant],
        _new: &[ColumnGrant],
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod view_tests {
    use crate::forms::{Forms, ViewDef};
    use crate::{Quote, sqlite::Sqlite};

    #[test]
    fn an_attached_databases_view_stays_there() {
        let old = ViewDef {
            schema: "aux".into(),
            name: "v".into(),
            source: "CREATE VIEW v AS SELECT 1".into(),
            dependents: vec!["CREATE TRIGGER t INSTEAD OF DELETE ON v BEGIN SELECT 1; END".into()],
            ..ViewDef::default()
        };
        let new = ViewDef {
            name: "w".into(),
            ..old.clone()
        };
        assert_eq!(
            Sqlite.alter_view(&old, &new, Quote::Needed),
            [
                "DROP VIEW aux.v",
                "CREATE VIEW aux.w AS SELECT 1",
                "CREATE TRIGGER aux.t INSTEAD OF DELETE ON w BEGIN SELECT 1; END",
            ]
        );
    }
}
