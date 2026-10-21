//! The object forms for Oracle. Its drops are made here; the table, index,
//! view, trigger and database forms are still to come, so
//! [`Forms::has_form`] keeps them from opening.

use super::{Oracle, ddl};
use crate::forms::{
    DatabaseFeatures, DatabaseReads, Forms, IndexFeatures, NewDatabase, TableFeatures, TriggerDef,
    TypeModifiers, ViewDef,
};
use crate::index::IndexDef;
use crate::scripts::Reads;
use crate::table::{ColumnGrant, ConstraintKind, Privilege, TableDef, privilege_lists};
use crate::{Folder, Kind, Quote, Row};

const TABLE_PRIVILEGES: [Privilege; 7] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::Alter,
    Privilege::Index,
    Privilege::References,
];

const VIEW_PRIVILEGES: [Privilege; 5] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::References,
];

const SEQUENCE_PRIVILEGES: [Privilege; 2] = [Privilege::Select, Privilege::Alter];

const ROUTINE_PRIVILEGES: [Privilege; 1] = [Privilege::Execute];

const COLUMN_PRIVILEGES: [Privilege; 3] =
    [Privilege::Insert, Privilege::Update, Privilege::References];

/// One grantee's privileges on a table's columns: (column, privilege,
/// grantable). Takes the schema, table and grantee.
const COLUMN_GRANTS: &str = "\
select column_name, privilege, case grantable when 'YES' then '1' else '0' end
from all_col_privs
where table_schema = ? and table_name = ? and grantee = ?
order by column_name, privilege";

/// The columns of a table: (name, type). Takes the schema and table.
const TABLE_COLUMNS: &str = "\
select column_name, data_type from all_tab_columns
where owner = ? and table_name = ?
order by column_id";

const TABLES: &str = "select table_name from all_tables where owner = ? order by 1";

impl Forms for Oracle {
    fn has_form(&self, _kind: Folder) -> bool {
        false
    }

    fn prelude(&self, schema: &str) -> Option<String> {
        Some(format!(
            "ALTER SESSION SET CURRENT_SCHEMA = {}",
            ddl::name(schema, Quote::Needed)
        ))
    }

    /// A pluggable database is dropped from the one it is registered with.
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
        format!(
            "CREATE PLUGGABLE DATABASE {} ADMIN USER <admin> IDENTIFIED BY <password>",
            ddl::name(&database.name, quote)
        )
    }

    fn drop_database(&self, database: &str, quote: Quote) -> String {
        ddl::drop_database(database, quote)
    }

    fn create_schema(&self, schema: &str, quote: Quote) -> String {
        ddl::create_schema(schema, quote)
    }

    fn drop_schema(&self, schema: &str, quote: Quote) -> String {
        ddl::drop_schema(schema, quote)
    }

    fn table_features(&self) -> TableFeatures {
        TableFeatures {
            new_column_type: "VARCHAR2",
            column_collation: false,
            identity: true,
            row_guid: false,
            rules: false,
            extended_properties: false,
            tablespace: Some("Tablespace"),
            moves: true,
            storage_parameters: false,
            temporary: true,
            arrays: false,
            constraint_kinds: &[
                ConstraintKind::PrimaryKey,
                ConstraintKind::Unique,
                ConstraintKind::ForeignKey,
                ConstraintKind::Check,
            ],
            actions: &["NO ACTION", "CASCADE", "SET NULL"],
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

    fn drop_constraint(&self, schema: &str, table: &str, name: &str, quote: Quote) -> String {
        format!(
            "ALTER TABLE {} DROP CONSTRAINT {}",
            ddl::qualified(schema, table, quote),
            ddl::name(name, quote)
        )
    }

    fn index_features(&self) -> IndexFeatures {
        IndexFeatures {
            method: "Type",
            method_hint: "",
            default_method: "NORMAL",
            tablespace: Some("Tablespace"),
            include: false,
            comment: false,
            predicate: false,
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

    /// An index's name is its schema's, whatever its table.
    fn drop_index(&self, schema: &str, _table: &str, name: &str, quote: Quote) -> String {
        format!("DROP INDEX {}", ddl::qualified(schema, name, quote))
    }

    fn new_view_source(&self) -> &'static str {
        "SELECT * FROM DUAL"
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

    fn drop_view(&self, schema: &str, name: &str, materialized: bool, quote: Quote) -> String {
        let kind = if materialized {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        format!("DROP {kind} {}", ddl::qualified(schema, name, quote))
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

    fn drop_routine(&self, folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
        format!(
            "DROP {} {}",
            self.routine_kind(folder),
            ddl::qualified(schema, name, quote)
        )
    }

    fn privileges(&self, folder: Folder) -> &'static [Privilege] {
        match folder {
            Folder::Views => &VIEW_PRIVILEGES,
            Folder::Procedures | Folder::Functions | Folder::Packages | Folder::Datatypes => {
                &ROUTINE_PRIVILEGES
            }
            Folder::Sequences => &SEQUENCE_PRIVILEGES,
            _ => &TABLE_PRIVILEGES,
        }
    }

    fn column_privileges(&self) -> &'static [Privilege] {
        &COLUMN_PRIVILEGES
    }

    fn column_grants(&self) -> &'static str {
        COLUMN_GRANTS
    }

    fn column_grant_list(&self, rows: &[Row]) -> Vec<ColumnGrant> {
        privilege_lists(rows, &COLUMN_PRIVILEGES)
            .into_iter()
            .map(|(column, privileges)| ColumnGrant { column, privileges })
            .collect()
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
