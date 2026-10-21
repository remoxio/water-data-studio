//! The object forms for SQLite. Its drops are made here; the table, index,
//! view and trigger forms are still to come, so [`Forms::has_forms`] keeps
//! them from opening. SQLite has no privileges.

use super::{Sqlite, ddl};
use crate::forms::{
    DatabaseFeatures, DatabaseReads, Forms, IndexFeatures, NewDatabase, TableFeatures, TriggerDef,
    TypeModifiers, ViewDef,
};
use crate::index::IndexDef;
use crate::scripts::Reads;
use crate::table::{ColumnGrant, ConstraintKind, Privilege, TableDef};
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

impl Forms for Sqlite {
    fn has_forms(&self) -> bool {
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

    fn table_lists(&self, _schema: &str) -> Reads {
        Vec::new()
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
        "SELECT 1"
    }

    fn view_reads(&self, _schema: &str, _name: &str) -> Reads {
        Vec::new()
    }

    fn view_def(
        &self,
        _schema: &str,
        _name: &str,
        _rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Option<ViewDef> {
        None
    }

    fn create_view(
        &self,
        _schema: &str,
        _name: &str,
        _source: &str,
        _comment: &str,
        _materialized: bool,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
    }

    fn alter_view(&self, _old: &ViewDef, _new: &ViewDef, _quote: Quote) -> Vec<String> {
        Vec::new()
    }

    fn drop_view(&self, schema: &str, name: &str, _materialized: bool, quote: Quote) -> String {
        format!("DROP VIEW {}", ddl::qualified(schema, name, quote))
    }

    fn drop_table(&self, schema: &str, name: &str, quote: Quote) -> String {
        format!("DROP TABLE {}", ddl::qualified(schema, name, quote))
    }

    fn new_trigger_body(&self, _kind: Kind, _schema: &str, _table: &str, _quote: Quote) -> String {
        String::new()
    }

    fn trigger_reads(&self, _kind: Kind, _schema: &str, _table: &str, _name: &str) -> Reads {
        Vec::new()
    }

    fn trigger_def(
        &self,
        _kind: Kind,
        _schema: &str,
        _table: &str,
        _name: &str,
        _rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Option<TriggerDef> {
        None
    }

    fn create_trigger(&self, _kind: Kind, _def: &TriggerDef, _quote: Quote) -> String {
        String::new()
    }

    fn alter_trigger(
        &self,
        _kind: Kind,
        _old: &TriggerDef,
        _new: &TriggerDef,
        _quote: Quote,
    ) -> Vec<String> {
        Vec::new()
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
