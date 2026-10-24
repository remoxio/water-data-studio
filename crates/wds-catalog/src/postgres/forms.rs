//! The object forms for PostgreSQL.

use super::{
    DATABASE_NAMES, Postgres, aggregate, database, datatype, ddl, domain, index, operator, routine,
    sequence, table, tablespace, trigger, view,
};
use crate::forms::{
    AggregateDef, DatabaseFeatures, DatabaseReads, DomainDef, Forms, IndexFeatures, NewDatabase,
    OperatorDef, RoutineDef, SampleType, SequenceDef, SequenceFeatures, SyntaxCheck, TableFeatures,
    TablespaceDef, TriggerDef, TypeDef, TypeLists, TypeModifiers, ViewDef, exact, sample, sized,
    timed,
};
use crate::index::IndexDef;
use crate::scripts::Reads;
use crate::table::{ColumnDef, ColumnGrant, ConstraintKind, Privilege, TableDef};
use crate::{Folder, Kind, Quote, Row};

impl Forms for Postgres {
    /// The schema first on the search path: the statements name the
    /// schema's own types and tables without it.
    fn prelude(&self, schema: &str) -> Option<String> {
        Some(format!(
            "SET LOCAL search_path TO {}, public",
            ddl::quote_ident(schema)
        ))
    }

    fn other_database(&self, registered: &str, database: &str) -> String {
        if registered != database {
            registered.to_owned()
        } else if database != "postgres" {
            "postgres".to_owned()
        } else {
            "template1".to_owned()
        }
    }

    fn database_features(&self) -> DatabaseFeatures {
        DatabaseFeatures {
            template: true,
            tablespace: Some("TableSpace"),
            charset: false,
        }
    }

    fn database_lists(&self) -> Reads {
        vec![(table::TABLESPACES, vec![]), (DATABASE_NAMES, vec![])]
    }

    fn database_pages(&self, registered: &str, database: &str) -> DatabaseReads {
        database::pages(registered, database)
    }

    fn create_database(&self, database: &NewDatabase, quote: Quote) -> String {
        ddl::create_database(
            &database.name,
            &database.template,
            &database.tablespace,
            quote,
        )
    }

    fn database_settings(&self) -> &'static [crate::accounts::Setting] {
        database::alter::SETTINGS
    }

    fn database_setting_reads(&self, database: &str) -> Reads {
        database::alter::reads(database)
    }

    fn alter_database(
        &self,
        database: &str,
        old: &std::collections::BTreeMap<String, String>,
        new: &std::collections::BTreeMap<String, String>,
        quote: Quote,
    ) -> Vec<String> {
        database::alter::statements(database, old, new, quote)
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
            new_column_type: "character varying",
            column_collation: false,
            identity: false,
            row_guid: false,
            rules: false,
            extended_properties: false,
            tablespace: Some("Tablespace"),
            moves: true,
            storage_parameters: true,
            temporary: true,
            arrays: true,
            constraint_kinds: &ConstraintKind::EDITABLE,
            actions: &[
                "NO ACTION",
                "RESTRICT",
                "CASCADE",
                "SET NULL",
                "SET DEFAULT",
            ],
            match_types: &["SIMPLE", "FULL"],
            deferrable: true,
            key_index_types: &[],
            owner: true,
            constraint_comments: true,
            key_tablespace: true,
        }
    }

    fn table_lists(&self, schema: &str) -> Reads {
        vec![
            (table::SCHEMAS, vec![]),
            (table::TABLESPACES, vec![]),
            (table::ROLES, vec![]),
            (table::DATA_TYPES, vec![schema.to_owned()]),
            (table::SERVER, vec![]),
        ]
    }

    fn table_reads(&self, schema: &str, name: &str) -> Reads {
        [
            table::TABLE,
            table::COLUMNS,
            table::CONSTRAINTS,
            table::GRANTS,
        ]
        .into_iter()
        .map(|sql| (sql, vec![schema.to_owned(), name.to_owned()]))
        .collect()
    }

    fn table_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> TableDef {
        table::table_def(schema, name, &rows[0], &rows[1], &rows[2], &rows[3])
    }

    fn table_columns(&self) -> &'static str {
        table::COLUMNS
    }

    fn type_label(&self, column: &ColumnDef) -> String {
        table::column_type(column)
    }

    fn sample_types(&self) -> &'static [SampleType] {
        const TYPES: [SampleType; 8] = [
            sample("integer"),
            sample("bigint"),
            exact("numeric", "10", "2"),
            sized("character varying", "40"),
            sample("text"),
            sample("boolean"),
            timed("date"),
            timed("timestamp"),
        ];
        &TYPES
    }

    fn user_types(&self) -> Option<&'static str> {
        Some(USER_TYPES)
    }

    /// A time type's precision is its fractional seconds.
    fn type_modifiers(&self, data_type: &str) -> TypeModifiers {
        const TYPES: TypeLists = TypeLists {
            length: &[
                "character varying",
                "character",
                "varchar",
                "char",
                "bpchar",
                "bit varying",
                "bit",
                "varbit",
            ],
            precision: &[
                "numeric",
                "decimal",
                "time without time zone",
                "time with time zone",
                "time",
                "timetz",
                "timestamp without time zone",
                "timestamp with time zone",
                "timestamp",
                "timestamptz",
                "interval",
            ],
            scale: &["numeric", "decimal"],
            ..TypeLists::NONE
        };
        TypeModifiers::of(data_type, &TYPES)
    }

    fn create_table(&self, def: &TableDef, quote: Quote) -> Vec<String> {
        table::create_table(def, quote)
    }

    fn alter_table(&self, old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
        table::alter_table(old, new, quote)
    }

    fn drop_constraint(&self, schema: &str, table: &str, name: &str, quote: Quote) -> String {
        table::drop_constraint(schema, table, name, quote)
    }

    fn index_features(&self) -> IndexFeatures {
        IndexFeatures {
            method: "Method",
            method_hint: "The kind of index: btree for sorting and ranges, hash for equality, \
                          gist, spgist, gin and brin for other searches.",
            default_method: "btree",
            tablespace: Some("Tablespace"),
            include: true,
            comment: true,
            predicate: true,
        }
    }

    fn index_lists(&self, schema: &str) -> Reads {
        vec![
            (table::SCHEMAS, vec![]),
            (index::TABLES, vec![schema.to_owned()]),
            (table::TABLESPACES, vec![]),
            (index::METHODS, vec![]),
            (index::DEFAULT_TABLESPACE, vec![]),
        ]
    }

    fn index_tables(&self) -> &'static str {
        index::TABLES
    }

    fn index_reads(&self, schema: &str, _: &str, name: &str) -> Reads {
        let params = vec![schema.to_owned(), name.to_owned()];
        vec![
            (index::INDEX, params.clone()),
            (index::INDEX_COLUMNS, params),
        ]
    }

    fn index_def(&self, schema: &str, _: &str, name: &str, rows: &[Vec<Row>]) -> Option<IndexDef> {
        index::index_def(schema, name, &rows[0], &rows[1])
    }

    fn create_index(&self, def: &IndexDef, quote: Quote) -> Vec<String> {
        index::create_index(def, quote)
    }

    fn alter_index(
        &self,
        old: &IndexDef,
        new: &IndexDef,
        default_tablespace: &str,
        quote: Quote,
    ) -> Vec<String> {
        index::alter_index(old, new, default_tablespace, quote)
    }

    fn drop_index(&self, schema: &str, _: &str, name: &str, quote: Quote) -> String {
        index::drop_index(schema, name, quote)
    }

    fn new_view_source(&self) -> &'static str {
        "AS\nSELECT * FROM "
    }

    fn view_reads(&self, schema: &str, name: &str) -> Reads {
        let params = vec![schema.to_owned(), name.to_owned()];
        vec![(view::VIEW, params.clone()), (table::GRANTS, params)]
    }

    fn view_def(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Option<ViewDef> {
        view::view_def(schema, name, &rows[0], &rows[1], quote)
    }

    fn create_view(
        &self,
        schema: &str,
        name: &str,
        source: &str,
        comment: &str,
        materialized: bool,
        quote: Quote,
    ) -> Vec<String> {
        let kind = if materialized {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        let view = table::qualified(schema, name, quote);
        let mut statements = vec![format!("CREATE {kind} {view}\n{source}")];
        if !comment.is_empty() {
            statements.push(format!(
                "COMMENT ON {kind} {view} IS {}",
                table::literal(comment)
            ));
        }
        statements
    }

    fn alter_view(&self, old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
        view::alter_view(old, new, quote)
    }

    fn drop_view(&self, schema: &str, name: &str, materialized: bool, quote: Quote) -> String {
        view::drop_view(schema, name, materialized, quote)
    }

    fn drop_table(&self, schema: &str, name: &str, quote: Quote) -> String {
        format!("DROP TABLE {}", table::qualified(schema, name, quote))
    }

    fn has_tablespace_form(&self) -> bool {
        true
    }

    fn tablespace_options(&self) -> &'static [&'static str] {
        tablespace::OPTIONS
    }

    fn tablespace_reads(&self, name: &str) -> Reads {
        tablespace::reads(name)
    }

    fn tablespace_def(&self, name: &str, rows: &[Vec<Row>]) -> Option<TablespaceDef> {
        tablespace::def(name, rows)
    }

    fn create_tablespace(&self, def: &TablespaceDef, quote: Quote) -> Vec<String> {
        tablespace::create(def, quote)
    }

    fn alter_tablespace(
        &self,
        old: &TablespaceDef,
        new: &TablespaceDef,
        quote: Quote,
    ) -> Vec<String> {
        tablespace::alter(old, new, quote)
    }

    fn drop_tablespace(&self, name: &str, quote: Quote) -> String {
        tablespace::drop(name, quote)
    }

    fn has_sequences(&self) -> bool {
        true
    }

    fn sequence_features(&self) -> SequenceFeatures {
        sequence::FEATURES
    }

    fn sequence_reads(&self, schema: &str, name: &str) -> Reads {
        sequence::reads(schema, name)
    }

    fn sequence_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SequenceDef> {
        sequence::def(schema, name, rows)
    }

    fn create_sequence(&self, def: &SequenceDef, quote: Quote) -> Vec<String> {
        sequence::create(def, quote)
    }

    fn alter_sequence(
        &self,
        old: &SequenceDef,
        new: &SequenceDef,
        quote: Quote,
    ) -> Result<Vec<String>, String> {
        Ok(sequence::alter(old, new, quote))
    }

    fn drop_sequence(&self, schema: &str, name: &str, quote: Quote) -> String {
        sequence::drop(schema, name, quote)
    }

    fn has_rules(&self) -> bool {
        true
    }

    fn syntax_check(&self) -> Option<SyntaxCheck> {
        Some(SyntaxCheck::RolledBack)
    }

    fn new_trigger_body(&self, kind: Kind, schema: &str, table: &str, quote: Quote) -> String {
        trigger::new_body(kind, schema, table, quote)
    }

    fn trigger_reads(&self, kind: Kind, schema: &str, table: &str, name: &str) -> Reads {
        trigger::reads(kind, schema, table, name)
    }

    fn trigger_def(
        &self,
        kind: Kind,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
        _: Quote,
    ) -> Option<TriggerDef> {
        trigger::trigger_def(kind, schema, table, name, rows)
    }

    fn create_trigger(&self, kind: Kind, def: &TriggerDef, quote: Quote) -> String {
        trigger::create(kind, def, quote)
    }

    fn alter_trigger(
        &self,
        kind: Kind,
        old: &TriggerDef,
        new: &TriggerDef,
        quote: Quote,
    ) -> Vec<String> {
        trigger::alter(kind, old, new, quote)
    }

    fn drop_trigger(
        &self,
        kind: Kind,
        schema: &str,
        table: &str,
        name: &str,
        quote: Quote,
    ) -> String {
        trigger::drop(kind, schema, table, name, quote)
    }

    fn new_routine_source(&self, folder: Folder) -> Option<&'static str> {
        Some(routine::new_source(folder))
    }

    fn routine_reads(&self, schema: &str, name: &str) -> Reads {
        routine::reads(schema, name)
    }

    fn routine_def(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Result<RoutineDef, String> {
        routine::def(folder, schema, name, rows, quote)
    }

    fn create_routine(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        source: &str,
        quote: Quote,
    ) -> Vec<String> {
        vec![routine::create(folder, schema, name, source, quote)]
    }

    fn alter_routine(&self, old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
        routine::alter(old, new, quote)
    }

    fn drop_routine(&self, folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
        routine::drop(folder, schema, name, quote)
    }

    fn alters_system_functions(&self) -> bool {
        true
    }

    fn has_domains(&self) -> bool {
        true
    }

    fn domain_reads(&self, schema: &str, name: &str) -> Reads {
        domain::reads(schema, name)
    }

    fn domain_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<DomainDef> {
        domain::def(schema, name, rows)
    }

    fn create_domain(&self, def: &DomainDef, quote: Quote) -> Vec<String> {
        domain::create(def, quote)
    }

    fn alter_domain(&self, old: &DomainDef, new: &DomainDef, quote: Quote) -> Vec<String> {
        domain::alter(old, new, quote)
    }

    fn drop_domain(&self, schema: &str, name: &str, quote: Quote) -> String {
        domain::drop(schema, name, quote)
    }

    fn has_operators(&self) -> bool {
        true
    }

    fn operator_reads(&self, schema: &str, listed: &str) -> Reads {
        operator::reads(schema, listed)
    }

    fn operator_def(&self, schema: &str, rows: &[Vec<Row>]) -> Option<OperatorDef> {
        operator::def(schema, rows)
    }

    fn create_operator(&self, def: &OperatorDef, quote: Quote) -> Vec<String> {
        operator::create(def, quote)
    }

    fn alter_operator(
        &self,
        old: &OperatorDef,
        new: &OperatorDef,
        quote: Quote,
    ) -> Result<Vec<String>, String> {
        operator::alter(old, new, quote)
    }

    fn drop_operator(&self, def: &OperatorDef, quote: Quote) -> String {
        operator::drop(def, quote)
    }

    fn has_aggregates(&self) -> bool {
        true
    }

    fn aggregate_reads(&self, schema: &str, listed: &str) -> Reads {
        aggregate::reads(schema, listed)
    }

    fn aggregate_def(&self, schema: &str, rows: &[Vec<Row>]) -> Option<AggregateDef> {
        aggregate::def(schema, rows)
    }

    fn create_aggregate(&self, def: &AggregateDef, quote: Quote) -> Vec<String> {
        aggregate::create(def, quote)
    }

    fn alter_aggregate(
        &self,
        old: &AggregateDef,
        new: &AggregateDef,
        quote: Quote,
    ) -> Result<Vec<String>, String> {
        aggregate::alter(old, new, quote)
    }

    fn drop_aggregate(&self, def: &AggregateDef, quote: Quote) -> String {
        aggregate::drop(def, quote)
    }

    fn has_datatypes(&self) -> bool {
        true
    }

    fn datatype_reads(&self, schema: &str, name: &str) -> Reads {
        datatype::form_reads(schema, name)
    }

    fn datatype_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<TypeDef> {
        datatype::def(schema, name, rows)
    }

    fn create_datatype(&self, def: &TypeDef, quote: Quote) -> Vec<String> {
        datatype::create_def(def, quote)
    }

    fn alter_datatype(
        &self,
        old: &TypeDef,
        new: &TypeDef,
        quote: Quote,
    ) -> Result<Vec<String>, String> {
        datatype::alter_def(old, new, quote)
    }

    fn drop_datatype(&self, schema: &str, name: &str, quote: Quote) -> String {
        datatype::drop_def(schema, name, quote)
    }

    fn privileges(&self, folder: Folder) -> &'static [Privilege] {
        match folder {
            Folder::Tables => &Privilege::ALL,
            Folder::Domains => &domain::PRIVILEGES,
            Folder::Datatypes => &datatype::PRIVILEGES,
            Folder::Aggregates => &aggregate::PRIVILEGES,
            Folder::Sequences => &sequence::PRIVILEGES,
            Folder::Tablespaces => &tablespace::PRIVILEGES,
            _ => &Privilege::VIEW,
        }
    }

    fn column_privileges(&self) -> &'static [Privilege] {
        &Privilege::COLUMN
    }

    fn column_grants(&self) -> &'static str {
        table::COLUMN_GRANTS
    }

    fn all_column_grants(&self) -> Option<&'static str> {
        Some(table::COLUMN_PRIVILEGES)
    }

    fn column_grant_list(&self, rows: &[Row]) -> Vec<ColumnGrant> {
        table::column_grants(rows)
    }

    fn alter_column_grants(
        &self,
        schema: &str,
        table: &str,
        grantee: &str,
        old: &[ColumnGrant],
        new: &[ColumnGrant],
        quote: Quote,
    ) -> Vec<String> {
        table::alter_column_grants(schema, table, grantee, old, new, quote)
    }
}

/// Domains with their base types and CHECKs, enumerations with their
/// values, composite types with their fields' types.
const USER_TYPES: &str = "\
select n.nspname, t.typname,
  case t.typtype
    when 'd' then pg_catalog.format_type(t.typbasetype, t.typtypmod)
    when 'c' then '(' || (select pg_catalog.string_agg(pg_catalog.format_type(a.atttypid, a.atttypmod), ',' order by a.attnum)
      from pg_catalog.pg_attribute a where a.attrelid = t.typrelid and a.attnum > 0 and not a.attisdropped) || ')'
    else '' end,
  case when t.typtype = 'e' then (select pg_catalog.string_agg(e.enumlabel, E'\\n' order by e.enumsortorder)
    from pg_catalog.pg_enum e where e.enumtypid = t.oid) else '' end,
  case when t.typtype = 'd' then (select pg_catalog.string_agg(pg_catalog.pg_get_constraintdef(c.oid), E'\\n')
    from pg_catalog.pg_constraint c where c.contypid = t.oid and c.contype = 'c') else '' end
from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
left join pg_catalog.pg_class r on r.oid = t.typrelid
where (t.typtype in ('d', 'e') or (t.typtype = 'c' and r.relkind = 'c'))
  and n.nspname not in ('pg_catalog', 'information_schema')";
