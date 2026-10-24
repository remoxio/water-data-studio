//! The object forms for SQL Server.

use super::table::{self, TABLE_PRIVILEGES};
use super::{
    SqlServer, alter, bound, database, datatype, ddl, fields, routine, script, sequence, synonym,
    trigger,
};
use crate::forms::{
    BoundDef, DatabaseFeatures, DatabaseReads, Forms, IndexFeatures, NewDatabase, RoutineDef,
    SampleType, SequenceDef, SequenceFeatures, SynonymDef, SyntaxCheck, TableFeatures, TriggerDef,
    TypeDef, TypeKind, TypeLists, TypeModifiers, ViewDef, exact, sample, sized, timed,
};
use crate::index::IndexDef;
use crate::scripts::Reads;
use crate::table::{ColumnGrant, ConstraintKind, Privilege, TableDef, grant_list, privilege_lists};
use crate::tree::text;
use crate::{Folder, Kind, Quote, Row};

const SCHEMAS: &str = "\
select name from sys.schemas
where schema_id < 16384 or schema_id > 16399
order by name";

const FILEGROUPS: &str = "select name from sys.filegroups where type = 'FG' order by name";

const DEFAULT_FILEGROUP: &str = "select name from sys.filegroups where is_default = 1";

/// Users and roles that can own and be granted: (name, "1" for users).
const PRINCIPALS: &str = "\
select name, case when type = 'R' then '0' else '1' end
from sys.database_principals
where type in ('S', 'U', 'G', 'E', 'X', 'C', 'K', 'R')
and name not in ('INFORMATION_SCHEMA', 'sys')
order by name";

/// System types, then alias types with their schema. Takes the schema, so
/// it reads like PostgreSQL's.
/// (schema, name) of the database's bound defaults (CREATE DEFAULT), not
/// default constraints.
const BOUND_DEFAULTS: &str = "\
select s.name, o.name from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
where o.type = 'D' and o.parent_object_id = 0
order by s.name, o.name";

/// (schema, name) of the database's rules, which columns can be bound to.
const RULES: &str = "\
select s.name, o.name from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
where o.type = 'R'
order by s.name, o.name";

const DATA_TYPES: &str = "\
select x.name from (
  select case when t.is_user_defined = 1 then schema_name(t.schema_id) + '.' + t.name
    else t.name end as name, t.is_user_defined
  from sys.types t
  where t.is_table_type = 0 and (? is not null)
) x
order by x.is_user_defined, x.name";

/// NOT NULL constraints have no names.
const SERVER: &str = "select '0'";

/// Tables and views of a schema. Takes the schema.
const TABLES: &str = "\
select name from sys.objects
where schema_id = schema_id(?) and type in ('U', 'V') and is_ms_shipped = 0
order by name";

const INDEX_TYPES: &str = "\
select v from (values ('CLUSTERED'), ('NONCLUSTERED'), ('CLUSTERED COLUMNSTORE'),
  ('NONCLUSTERED COLUMNSTORE')) as t(v)";

/// One grantee's privileges on the columns of a table: (column, privilege,
/// grantable). Takes the schema, table and grantee.
const COLUMN_GRANTS: &str = "\
select c.name, pe.permission_name, case when pe.state = 'W' then '1' else '0' end
from sys.database_permissions pe
join sys.database_principals pr on pr.principal_id = pe.grantee_principal_id
join sys.columns c on c.object_id = pe.major_id and c.column_id = pe.minor_id
where pe.class = 1 and pe.major_id = object_id(quotename(?) + '.' + quotename(?))
  and pe.minor_id > 0 and pe.state in ('G', 'W') and pr.name = ?
order by c.column_id, 2";

const COLUMN_PRIVILEGES: [Privilege; 3] =
    [Privilege::Select, Privilege::Update, Privilege::References];

impl Forms for SqlServer {
    fn keys_hold_columns(&self) -> bool {
        true
    }

    fn prelude(&self, _: &str) -> Option<String> {
        None
    }

    fn other_database(&self, registered: &str, database: &str) -> String {
        if registered != database {
            registered.to_owned()
        } else {
            "master".to_owned()
        }
    }

    fn database_features(&self) -> DatabaseFeatures {
        DatabaseFeatures {
            template: false,
            tablespace: None,
            charset: false,
        }
    }

    fn database_lists(&self) -> Reads {
        vec![]
    }

    fn database_pages(&self, _: &str, database: &str) -> DatabaseReads {
        database::pages(database)
    }

    fn create_database(&self, database: &NewDatabase, quote: Quote) -> String {
        format!("CREATE DATABASE {}", ddl::name(&database.name, quote))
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
            new_column_type: "varchar",
            column_collation: true,
            identity: true,
            row_guid: true,
            rules: true,
            extended_properties: true,
            tablespace: Some("Filegroup"),
            moves: false,
            storage_parameters: false,
            temporary: false,
            arrays: false,
            constraint_kinds: &ConstraintKind::EDITABLE,
            actions: &["NO ACTION", "CASCADE", "SET NULL", "SET DEFAULT"],
            match_types: &[],
            deferrable: false,
            key_index_types: &["CLUSTERED", "NONCLUSTERED"],
            owner: true,
            constraint_comments: true,
            key_tablespace: true,
        }
    }

    fn table_lists(&self, schema: &str) -> Reads {
        vec![
            (SCHEMAS, vec![]),
            (FILEGROUPS, vec![]),
            (PRINCIPALS, vec![]),
            (DATA_TYPES, vec![schema.to_owned()]),
            (SERVER, vec![]),
            (RULES, vec![]),
            (BOUND_DEFAULTS, vec![]),
        ]
    }

    fn collations(&self) -> Option<&'static str> {
        Some("select name from sys.fn_helpcollations() order by name")
    }

    fn table_reads(&self, schema: &str, name: &str) -> Reads {
        [
            table::TABLE,
            table::COLUMNS,
            table::CONSTRAINTS,
            table::GRANTS,
            table::EXTENDED_PROPERTIES,
        ]
        .into_iter()
        .map(|sql| (sql, vec![schema.to_owned(), name.to_owned()]))
        .collect()
    }

    fn table_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> TableDef {
        let mut def = table::table_def(schema, name, &rows[0], &rows[1], &rows[2], &rows[3]);
        table::add_extended_properties(&mut def, &rows[4]);
        def
    }

    fn table_columns(&self) -> &'static str {
        table::COLUMNS
    }

    fn sample_types(&self) -> &'static [SampleType] {
        const TYPES: [SampleType; 7] = [
            sample("int"),
            sample("bigint"),
            exact("decimal", "10", "2"),
            sized("nvarchar", "40"),
            sample("bit"),
            timed("date"),
            timed("datetime2"),
        ];
        &TYPES
    }

    fn user_types(&self) -> Option<&'static str> {
        Some(USER_TYPES)
    }

    /// An xml column's length is its schema collection.
    fn type_modifiers(&self, data_type: &str) -> TypeModifiers {
        const TYPES: TypeLists = TypeLists {
            length: &[
                "char",
                "varchar",
                "nchar",
                "nvarchar",
                "binary",
                "varbinary",
                "xml",
            ],
            precision: &[
                "decimal",
                "numeric",
                "float",
                "datetime2",
                "time",
                "datetimeoffset",
            ],
            scale: &["decimal", "numeric"],
            collation: &[
                "char", "varchar", "nchar", "nvarchar", "text", "ntext", "sysname",
            ],
            identity: &["tinyint", "smallint", "int", "bigint", "decimal", "numeric"],
            row_guid: &["uniqueidentifier"],
        };
        TypeModifiers::of(data_type, &TYPES)
    }

    fn create_table(&self, def: &TableDef, quote: Quote) -> Vec<String> {
        alter::create_table(def, quote)
    }

    fn alter_table(&self, old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
        alter::alter_table(old, new, quote)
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
            method_hint: "How the index is stored: a clustered index holds the table's rows in \
                          its key order, one per table; a nonclustered one points to them. \
                          Columnstore indexes keep each column apart, for scans of many rows.",
            default_method: "NONCLUSTERED",
            tablespace: Some("Filegroup"),
            include: true,
            comment: true,
            predicate: true,
        }
    }

    fn index_lists(&self, schema: &str) -> Reads {
        vec![
            (SCHEMAS, vec![]),
            (TABLES, vec![schema.to_owned()]),
            (FILEGROUPS, vec![]),
            (INDEX_TYPES, vec![]),
            (DEFAULT_FILEGROUP, vec![]),
        ]
    }

    fn index_tables(&self) -> &'static str {
        TABLES
    }

    fn index_reads(&self, schema: &str, table: &str, name: &str) -> Reads {
        let params = vec![schema.to_owned(), table.to_owned(), name.to_owned()];
        vec![
            (table::INDEXES, params.clone()),
            (table::INDEX_KEYS, params),
        ]
    }

    fn index_def(
        &self,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
    ) -> Option<IndexDef> {
        table::indexes(schema, table, &rows[0], &rows[1])
            .into_iter()
            .find(|index| index.def.name == name)
            .map(|index| index.def)
    }

    fn create_index(&self, def: &IndexDef, quote: Quote) -> Vec<String> {
        alter::create_index(def, quote)
    }

    fn alter_index(
        &self,
        old: &IndexDef,
        new: &IndexDef,
        default_tablespace: &str,
        quote: Quote,
    ) -> Vec<String> {
        alter::alter_index(old, new, default_tablespace, quote)
    }

    fn drop_index(&self, schema: &str, table: &str, name: &str, quote: Quote) -> String {
        alter::drop_index(schema, table, name, quote)
    }

    fn new_view_source(&self) -> &'static str {
        "AS\nSELECT * FROM "
    }

    fn view_reads(&self, schema: &str, name: &str) -> Reads {
        let params = vec![schema.to_owned(), name.to_owned()];
        vec![
            (table::DEFINITION, params.clone()),
            (table::TABLE, params.clone()),
            (table::GRANTS, params.clone()),
            (table::OBJECT_PROPERTIES, params),
        ]
    }

    /// The source opens with ALTER VIEW and the view's name as it is now:
    /// a renamed view's text still has its old one.
    fn view_def(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Option<ViewDef> {
        let source = text(rows[0].first()?, 0);
        let view = ddl::qualified(schema, name, quote);
        Some(ViewDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            source: script::view_statement(&source, "ALTER", &view),
            comment: rows[1].first().map(|row| text(row, 4)).unwrap_or_default(),
            grants: grant_list(&rows[2], &TABLE_PRIVILEGES),
            extended_properties: rows[3]
                .iter()
                .map(|row| (text(row, 0), text(row, 1)))
                .collect(),
            dependents: Vec::new(),
        })
    }

    fn create_view(
        &self,
        schema: &str,
        name: &str,
        source: &str,
        comment: &str,
        _: bool,
        quote: Quote,
    ) -> Vec<String> {
        let mut statements = vec![format!(
            "CREATE VIEW {}\n{source}",
            ddl::qualified(schema, name, quote)
        )];
        if !comment.is_empty() {
            statements.push(script::description(
                "add",
                (schema, "VIEW", name),
                None,
                Some(comment),
                "    ",
            ));
        }
        statements
    }

    fn alter_view(&self, old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
        alter::alter_view(old, new, quote)
    }

    fn drop_view(&self, schema: &str, name: &str, _: bool, quote: Quote) -> String {
        format!("DROP VIEW {}", ddl::qualified(schema, name, quote))
    }

    fn drop_table(&self, schema: &str, name: &str, quote: Quote) -> String {
        format!("DROP TABLE {}", ddl::qualified(schema, name, quote))
    }

    fn fields(&self, folder: Folder) -> &'static [crate::accounts::Setting] {
        fields::fields(folder)
    }

    fn renames_with_fields(&self, folder: Folder) -> bool {
        matches!(
            folder,
            Folder::AgentOperators | Folder::AgentAlerts | Folder::Jobs | Folder::ServerAudits
        )
    }

    fn fixed_fields(&self, folder: Folder) -> &'static [&'static str] {
        match folder {
            Folder::LinkedServers => fields::LINKED_SERVER_FIXED,
            Folder::BackupDevices => fields::BACKUP_DEVICE_FIXED,
            _ => &[],
        }
    }

    /// A database's audit specification, switched off first; the server's
    /// objects drop with their commands.
    fn drop_with_fields(&self, folder: Folder, _schema: &str, name: &str, quote: Quote) -> String {
        if folder != Folder::AuditSpecifications {
            return String::new();
        }
        let name = ddl::name(name, quote);
        format!(
            "ALTER DATABASE AUDIT SPECIFICATION {name} WITH (STATE = OFF);\n\
             DROP DATABASE AUDIT SPECIFICATION {name}"
        )
    }

    fn fields_autocommit(&self, folder: Folder) -> bool {
        fields::autocommit(folder)
    }

    fn field_reads(&self, folder: Folder, _schema: &str, name: Option<&str>) -> Reads {
        fields::reads(folder, name)
    }

    fn create_with_fields(
        &self,
        folder: Folder,
        _schema: &str,
        name: &str,
        values: &std::collections::BTreeMap<String, String>,
        _quote: Quote,
    ) -> Vec<String> {
        fields::create(folder, name, values)
    }

    fn alter_with_fields(
        &self,
        folder: Folder,
        _schema: &str,
        old_name: &str,
        name: &str,
        old: &std::collections::BTreeMap<String, String>,
        new: &std::collections::BTreeMap<String, String>,
        _quote: Quote,
    ) -> Vec<String> {
        fields::alter(folder, old_name, name, old, new)
    }

    fn has_bound(&self) -> bool {
        true
    }

    fn bound_reads(&self, folder: Folder, schema: &str, name: &str) -> Reads {
        bound::reads(folder, schema, name)
    }

    fn bound_def(
        &self,
        _folder: Folder,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
    ) -> Option<BoundDef> {
        bound::def(schema, name, rows)
    }

    fn create_bound(&self, folder: Folder, def: &BoundDef, quote: Quote) -> Vec<String> {
        bound::create(folder, def, quote)
    }

    fn alter_bound(
        &self,
        folder: Folder,
        old: &BoundDef,
        new: &BoundDef,
        _quote: Quote,
    ) -> Vec<String> {
        bound::alter(folder, old, new)
    }

    fn drop_bound(&self, folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
        bound::drop(folder, schema, name, quote)
    }

    fn synonym_parts(&self) -> &'static [&'static str] {
        synonym::PARTS
    }

    fn synonym_reads(&self, schema: &str, name: &str) -> Reads {
        synonym::reads(schema, name)
    }

    fn synonym_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SynonymDef> {
        synonym::def(schema, name, rows)
    }

    fn create_synonym(&self, def: &SynonymDef, quote: Quote) -> Vec<String> {
        synonym::create(def, quote)
    }

    fn alter_synonym(&self, old: &SynonymDef, new: &SynonymDef, quote: Quote) -> Vec<String> {
        synonym::alter(old, new, quote)
    }

    fn drop_synonym(&self, schema: &str, name: &str, quote: Quote) -> String {
        synonym::drop(schema, name, quote)
    }

    fn has_datatypes(&self) -> bool {
        true
    }

    fn datatype_kinds(&self) -> &'static [TypeKind] {
        &[TypeKind::Alias, TypeKind::Table]
    }

    fn datatype_reads(&self, schema: &str, name: &str) -> Reads {
        datatype::reads(schema, name)
    }

    fn datatype_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<TypeDef> {
        datatype::def(schema, name, rows)
    }

    fn create_datatype(&self, def: &TypeDef, quote: Quote) -> Vec<String> {
        datatype::create(def, quote)
    }

    fn alter_datatype(
        &self,
        old: &TypeDef,
        new: &TypeDef,
        quote: Quote,
    ) -> Result<Vec<String>, String> {
        Ok(datatype::alter(old, new, quote))
    }

    fn drop_datatype(&self, schema: &str, name: &str, quote: Quote) -> String {
        datatype::drop(schema, name, quote)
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
        sequence::alter(old, new, quote)
    }

    fn drop_sequence(&self, schema: &str, name: &str, quote: Quote) -> String {
        sequence::drop(schema, name, quote)
    }

    fn extended_property_changes(
        &self,
        kind: &str,
        schema: &str,
        name: &str,
        before: &[(String, String)],
        after: &[(String, String)],
    ) -> Vec<String> {
        alter::property_changes((schema, kind, name), None, before, after)
    }

    fn syntax_check(&self) -> Option<SyntaxCheck> {
        Some(SyntaxCheck::Around("SET NOEXEC ON", "SET NOEXEC OFF"))
    }

    fn new_trigger_body(&self, _: Kind, schema: &str, table: &str, quote: Quote) -> String {
        trigger::new_body(schema, table, quote)
    }

    fn trigger_reads(&self, _: Kind, schema: &str, table: &str, name: &str) -> Reads {
        trigger::reads(schema, table, name)
    }

    fn trigger_def(
        &self,
        _: Kind,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Option<TriggerDef> {
        trigger::trigger_def(schema, table, name, rows, quote)
    }

    fn create_trigger(&self, _: Kind, def: &TriggerDef, quote: Quote) -> String {
        trigger::create(def, quote)
    }

    fn alter_trigger(
        &self,
        _: Kind,
        old: &TriggerDef,
        new: &TriggerDef,
        quote: Quote,
    ) -> Vec<String> {
        trigger::alter(old, new, quote)
    }

    fn drop_trigger(&self, _: Kind, schema: &str, _: &str, name: &str, quote: Quote) -> String {
        trigger::drop(schema, name, quote)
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
        alter::alter_routine(old, new, quote)
    }

    fn drop_routine(&self, folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
        routine::drop(folder, schema, name, quote)
    }

    fn privileges(&self, folder: Folder) -> &'static [Privilege] {
        match folder {
            Folder::Sequences => &sequence::PRIVILEGES,
            Folder::Datatypes => &datatype::PRIVILEGES,
            Folder::Synonyms => &synonym::PRIVILEGES,
            _ => &TABLE_PRIVILEGES,
        }
    }

    fn column_privileges(&self) -> &'static [Privilege] {
        &COLUMN_PRIVILEGES
    }

    fn column_grants(&self) -> &'static str {
        COLUMN_GRANTS
    }

    fn all_column_grants(&self) -> Option<&'static str> {
        Some(table::COLUMN_PRIVILEGES)
    }

    fn column_grant_list(&self, rows: &[Row]) -> Vec<ColumnGrant> {
        privilege_lists(rows, &COLUMN_PRIVILEGES)
            .into_iter()
            .map(|(column, privileges)| ColumnGrant { column, privileges })
            .collect()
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
        alter::alter_column_grants(schema, table, grantee, old, new, quote)
    }
}

/// Alias types with their base types and rules, then the rules.
const USER_TYPES: &str = concat!(
    "select schema_name(t.schema_id), t.name, type_name(t.system_type_id) +\n",
    "  case when type_name(t.system_type_id) in ('varchar', 'char', 'varbinary', 'binary')\n",
    "    then '(' + case when t.max_length = -1 then 'max' else cast(t.max_length as varchar(10)) end + ')'\n",
    "  when type_name(t.system_type_id) in ('nvarchar', 'nchar')\n",
    "    then '(' + case when t.max_length = -1 then 'max' else cast(t.max_length / 2 as varchar(10)) end + ')'\n",
    "  when type_name(t.system_type_id) in ('decimal', 'numeric')\n",
    "    then '(' + cast(t.precision as varchar(10)) + ',' + cast(t.scale as varchar(10)) + ')'\n",
    "  else '' end, '',\n",
    "  coalesce(substring(object_definition(t.rule_object_id),\n",
    "    charindex(' as ', object_definition(t.rule_object_id)) + 4, 4000), '')\n",
    "from sys.types t\n",
    "where t.is_user_defined = 1 and t.is_table_type = 0 and t.is_assembly_type = 0\n",
    "union all\n",
    "select schema_name(o.schema_id), o.name, '', '',\n",
    "  substring(object_definition(o.object_id), charindex(' as ', object_definition(o.object_id)) + 4, 4000)\n",
    "from sys.objects o where o.type = 'R'",
);
