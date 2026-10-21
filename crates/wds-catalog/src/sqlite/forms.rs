//! The object forms for SQLite. Its views and triggers cannot be altered:
//! Alter makes them again, a view with its triggers, which dropping it
//! drops. The table and index forms are still to come, so
//! [`Forms::has_form`] keeps them from opening. SQLite has no privileges.

use super::{Sqlite, ddl};
use crate::forms::{
    DatabaseFeatures, DatabaseReads, Forms, IndexFeatures, NewDatabase, SyntaxCheck,
    TABLE_PLACEHOLDER, TableFeatures, TriggerDef, TypeModifiers, ViewDef,
};
use crate::index::IndexDef;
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
fn renamed(statement: &str, span: Option<(usize, usize)>, name: &str, quote: Quote) -> String {
    match span {
        Some((start, end)) => format!(
            "{}{}{}",
            &statement[..start],
            ddl::name(name, quote),
            &statement[end..]
        ),
        None => statement.to_owned(),
    }
}

impl Forms for Sqlite {
    fn has_form(&self, kind: Folder) -> bool {
        matches!(kind, Folder::Views | Folder::Triggers)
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

    fn database_pages(&self, registered: &str, _database: &str) -> DatabaseReads {
        DatabaseReads {
            pages: &[],
            run_in: registered.to_owned(),
            reads: Vec::new(),
            local: Vec::new(),
        }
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

    fn table_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }

    fn table_def(&self, schema: &str, name: &str, _rows: &[Vec<Row>]) -> TableDef {
        TableDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            ..TableDef::default()
        }
    }

    fn table_columns(&self) -> &'static str {
        TABLE_COLUMNS
    }

    fn type_modifiers(&self, _data_type: &str) -> TypeModifiers {
        TypeModifiers::default()
    }

    fn create_table(&self, _def: &TableDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    fn alter_table(&self, _old: &TableDef, _new: &TableDef, _quote: Quote) -> Vec<String> {
        Vec::new()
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

    fn index_lists(&self, _schema: &str) -> Reads {
        Vec::new()
    }

    fn index_tables(&self) -> &'static str {
        TABLES
    }

    fn index_reads(&self, _schema: &str, _table: &str, _name: &str) -> Reads {
        Vec::new()
    }

    fn index_def(
        &self,
        _schema: &str,
        _table: &str,
        _name: &str,
        _rows: &[Vec<Row>],
    ) -> Option<IndexDef> {
        None
    }

    fn create_index(&self, _def: &IndexDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    fn alter_index(
        &self,
        _old: &IndexDef,
        _new: &IndexDef,
        _default_tablespace: &str,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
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
        _schema: &str,
        name: &str,
        source: &str,
        _comment: &str,
        _materialized: bool,
        quote: Quote,
    ) -> Vec<String> {
        vec![format!("CREATE VIEW {}\n{source}", ddl::name(name, quote))]
    }

    /// Made again, named as the form says, and its triggers with it.
    fn alter_view(&self, old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
        if old.name == new.name && old.source.trim() == new.source.trim() {
            return Vec::new();
        }
        let source = new.source.trim();
        let mut statements = vec![
            self.drop_view(&old.schema, &old.name, false, quote),
            renamed(source, ddl::created_name(source), &new.name, quote),
        ];
        statements.extend(old.dependents.iter().map(|trigger| {
            if old.name == new.name {
                trigger.clone()
            } else {
                renamed(trigger, ddl::trigger_table(trigger), &new.name, quote)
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
