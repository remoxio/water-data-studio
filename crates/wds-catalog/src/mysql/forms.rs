//! The object forms for MySQL and MariaDB. A database is a schema.

use super::script::{self, ViewSource};
use super::table::{self, COLUMN_PRIVILEGES, VIEW_PRIVILEGES};
use super::{MySql, alter, database, ddl, event, routine, sequence, trigger};
use crate::forms::{
    DatabaseFeatures, DatabaseReads, EventDef, Forms, IndexFeatures, NewDatabase, RoutineDef,
    SampleType, SequenceDef, SequenceFeatures, TableFeatures, TriggerDef, TypeLists, TypeModifiers,
    ViewDef, exact, sample, sized, timed,
};
use crate::index::IndexDef;
use crate::scripts::{ColumnPrivilege, Reads};
use crate::table::{
    ColumnDef, ColumnGrant, ConstraintKind, Privilege, TableDef, grant_list, privilege_lists,
};
use crate::tree::text;
use crate::{Folder, Kind, Quote, Row};

const CHARACTER_SETS: &str =
    "select character_set_name from information_schema.character_sets order by 1";

/// MariaDB names a collation for several character sets once, without
/// their prefix; with CHARACTER SET it takes the name.
const COLLATIONS: &str = "\
select collation_name, character_set_name
from information_schema.collation_character_set_applicability
order by 1";

const SERVER_CHARACTER_SET: &str = "select @@character_set_server";

const SCHEMAS: &str = "select schema_name from information_schema.schemata order by schema_name";

const TABLESPACES: &str = "\
select name from information_schema.innodb_tablespaces
where space_type = 'General' and name <> 'mysql'
order by name";

const NO_TABLESPACES: &str = "select '' from dual where 1 = 0";

/// Accounts and roles: (name, "1" for accounts that log in).
const MYSQL_PRINCIPALS: &str = "\
select concat(u.user, '@', u.host),
  case when (u.account_locked = 'Y' and u.password_expired = 'Y' and u.authentication_string = '')
    or exists (select 1 from mysql.role_edges r where r.from_user = u.user and r.from_host = u.host)
  then '0' else '1' end
from mysql.user u
where u.user not like 'mysql.%'
order by u.user, u.host";

const MARIADB_PRIVILEGE_HOLDERS: &str = "\
select case when is_role = 'Y' then user else concat(user, '@', host) end,
  case when is_role = 'Y' then '0' else '1' end
from mysql.user
where user <> 'mariadb.sys'
order by user, host";

/// Takes the database, so it reads like PostgreSQL's.
const DATA_TYPES: &str = "\
select name from (
  select 'bigint' as name union all select 'binary' union all select 'bit'
  union all select 'blob' union all select 'char' union all select 'date'
  union all select 'datetime' union all select 'decimal' union all select 'double'
  union all select 'enum' union all select 'float' union all select 'geometry'
  union all select 'int' union all select 'json' union all select 'linestring'
  union all select 'longblob' union all select 'longtext' union all select 'mediumblob'
  union all select 'mediumint' union all select 'mediumtext' union all select 'point'
  union all select 'polygon' union all select 'set' union all select 'smallint'
  union all select 'text' union all select 'time' union all select 'timestamp'
  union all select 'tinyblob' union all select 'tinyint' union all select 'tinytext'
  union all select 'varbinary' union all select 'varchar' union all select 'year'
) x
where ? is not null
order by name";

/// NOT NULL constraints have no names.
const SERVER: &str = "select '0'";

/// Tables of a database. Takes the database.
const TABLES: &str = "\
select table_name from information_schema.tables
where table_schema = ? and table_type in ('BASE TABLE', 'SYSTEM VERSIONED')
order by table_name";

const MYSQL_INDEX_TYPES: &str = "\
select 'BTREE' union all select 'HASH' union all select 'FULLTEXT' union all select 'SPATIAL'";

const MARIADB_INDEX_TYPES: &str = "\
select 'BTREE' union all select 'HASH' union all select 'FULLTEXT' union all select 'SPATIAL'
union all select 'VECTOR'";

const NO_DEFAULT_TABLESPACE: &str = "select ''";

/// One grantee's privileges on the columns of a table: (column, privilege,
/// grantable). Takes the database, table and grantee.
const COLUMN_GRANTS: &str = "\
select p.column_name, p.privilege_type, case when p.is_grantable = 'YES' then '1' else '0' end
from information_schema.column_privileges p
join information_schema.columns c on c.table_schema = p.table_schema
  and c.table_name = p.table_name and c.column_name = p.column_name
where p.table_schema = ? and p.table_name = ?
  and trim(trailing '@' from replace(p.grantee, '''', '')) = ?
order by c.ordinal_position, 2";

/// MariaDB's, from the grant tables: (column, privileges as a set,
/// grantable).
const MARIADB_COLUMN_GRANTS: &str = "\
select p.column_name, p.column_priv,
  case when exists (select 1 from mysql.tables_priv t where t.host = p.host and t.db = p.db
    and t.user = p.user and t.table_name = p.table_name and find_in_set('Grant', t.table_priv) > 0)
  then '1' else '0' end
from mysql.columns_priv p
join information_schema.columns c on c.table_schema = p.db and c.table_name = p.table_name
  and c.column_name = p.column_name
where p.db = ? and p.table_name = ?
  and case when p.host = '' then p.user else concat(p.user, '@', p.host) end = ?
order by c.ordinal_position";

impl Forms for MySql {
    /// MySQL 4.x's objects are scripted, not edited in forms.
    fn has_form(&self, _kind: Folder) -> bool {
        !self.legacy
    }

    fn prelude(&self, _: &str) -> Option<String> {
        None
    }

    fn other_database(&self, registered: &str, database: &str) -> String {
        if registered != database {
            registered.to_owned()
        } else {
            "information_schema".to_owned()
        }
    }

    fn database_features(&self) -> DatabaseFeatures {
        DatabaseFeatures {
            template: false,
            tablespace: None,
            charset: true,
        }
    }

    fn database_lists(&self) -> Reads {
        [CHARACTER_SETS, COLLATIONS, SERVER_CHARACTER_SET]
            .map(|sql| (sql, vec![]))
            .into()
    }

    fn database_pages(&self, registered: &str, database: &str) -> DatabaseReads {
        database::pages(self.maria, registered, database)
    }

    fn create_database(&self, database: &NewDatabase, quote: Quote) -> String {
        ddl::create_database_as(
            &database.name,
            &database.charset,
            &database.collation,
            quote,
        )
    }

    fn database_settings(&self) -> &'static [crate::accounts::Setting] {
        if self.maria {
            database::alter::MARIADB
        } else {
            database::alter::MYSQL
        }
    }

    fn database_setting_reads(&self, database: &str) -> Reads {
        database::alter::reads(self.maria, database)
    }

    fn alter_database(
        &self,
        database: &str,
        old: &std::collections::BTreeMap<String, String>,
        new: &std::collections::BTreeMap<String, String>,
        quote: Quote,
    ) -> Vec<String> {
        database::alter::statements(self.maria, database, old, new, quote)
    }

    fn drop_database(&self, database: &str, quote: Quote) -> String {
        ddl::drop_database(database, quote)
    }

    fn create_schema(&self, schema: &str, quote: Quote) -> String {
        ddl::create_database(schema, quote)
    }

    fn drop_schema(&self, schema: &str, quote: Quote) -> String {
        ddl::drop_database(schema, quote)
    }

    fn table_features(&self) -> TableFeatures {
        TableFeatures {
            new_column_type: "varchar",
            column_collation: false,
            identity: false,
            row_guid: false,
            rules: false,
            extended_properties: false,
            tablespace: (!self.maria).then_some("Tablespace"),
            moves: true,
            storage_parameters: false,
            temporary: true,
            arrays: false,
            constraint_kinds: &ConstraintKind::EDITABLE,
            actions: &["NO ACTION", "RESTRICT", "CASCADE", "SET NULL"],
            match_types: &[],
            deferrable: false,
            key_index_types: &[],
            owner: false,
            constraint_comments: false,
            key_tablespace: false,
        }
    }

    fn table_lists(&self, schema: &str) -> Reads {
        vec![
            (SCHEMAS, vec![]),
            (self.tablespaces(), vec![]),
            (self.principals(), vec![]),
            (DATA_TYPES, vec![schema.to_owned()]),
            (SERVER, vec![]),
        ]
    }

    fn table_reads(&self, schema: &str, name: &str) -> Reads {
        [
            self.table(),
            self.columns(),
            self.constraints(),
            self.grants(),
            table::PARTITIONS,
        ]
        .into_iter()
        .map(|sql| (sql, vec![schema.to_owned(), name.to_owned()]))
        .collect()
    }

    fn table_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> TableDef {
        table::table_def(
            self.maria,
            schema,
            name,
            [&rows[0], &rows[1], &rows[2], &rows[3], &rows[4]],
        )
    }

    fn table_columns(&self) -> &'static str {
        self.columns()
    }

    fn sample_types(&self) -> &'static [SampleType] {
        const TYPES: [SampleType; 7] = [
            sample("int"),
            sample("bigint"),
            exact("decimal", "10", "2"),
            sized("varchar", "40"),
            sample("text"),
            timed("date"),
            timed("datetime"),
        ];
        &TYPES
    }

    /// Without the character set, collation or SRID the type is read with.
    fn type_label(&self, column: &ColumnDef) -> String {
        let clauses = [" CHARACTER SET ", " COLLATE ", " SRID ", " REF_SYSTEM_ID="];
        let end = clauses
            .iter()
            .filter_map(|clause| column.data_type.find(clause))
            .min()
            .unwrap_or(column.data_type.len());
        let column = ColumnDef {
            data_type: column.data_type[..end].to_owned(),
            ..column.clone()
        };
        script::data_type(&column)
    }

    /// `tinyint`'s length is 1 for a boolean.
    fn type_modifiers(&self, data_type: &str) -> TypeModifiers {
        const TYPES: TypeLists = TypeLists {
            length: &[
                "char",
                "varchar",
                "binary",
                "varbinary",
                "bit",
                "vector",
                "tinyint",
            ],
            precision: &[
                "decimal",
                "numeric",
                "float",
                "double",
                "real",
                "datetime",
                "timestamp",
                "time",
            ],
            scale: &["decimal", "numeric", "float", "double", "real"],
            ..TypeLists::NONE
        };
        TypeModifiers::of(data_type, &TYPES)
    }

    fn create_table(&self, def: &TableDef, quote: Quote) -> Vec<String> {
        alter::create_table(def, quote)
    }

    fn alter_table(&self, old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
        alter::alter_table(old, new, quote)
    }

    /// MySQL 8.0.19 and MariaDB drop any constraint by name.
    fn drop_constraint(&self, schema: &str, table: &str, name: &str, quote: Quote) -> String {
        let kind = if name == "PRIMARY" {
            ConstraintKind::PrimaryKey
        } else {
            ConstraintKind::Check
        };
        format!(
            "ALTER TABLE {} {}",
            ddl::qualified(schema, table, quote),
            alter::drop_clause(kind, name, quote)
        )
    }

    fn index_features(&self) -> IndexFeatures {
        IndexFeatures {
            method: "Type",
            method_hint: "How the index finds rows: BTREE keeps the keys sorted, for ranges and \
                          order; HASH only matches equal keys; FULLTEXT searches words in text; \
                          SPATIAL finds geometries by where they lie.",
            default_method: "BTREE",
            tablespace: None,
            include: false,
            comment: true,
            predicate: false,
        }
    }

    fn index_lists(&self, schema: &str) -> Reads {
        let types = if self.maria {
            MARIADB_INDEX_TYPES
        } else {
            MYSQL_INDEX_TYPES
        };
        vec![
            (SCHEMAS, vec![]),
            (TABLES, vec![schema.to_owned()]),
            (NO_TABLESPACES, vec![]),
            (types, vec![]),
            (NO_DEFAULT_TABLESPACE, vec![]),
        ]
    }

    fn index_tables(&self) -> &'static str {
        TABLES
    }

    fn index_reads(&self, schema: &str, table: &str, name: &str) -> Reads {
        vec![(
            self.indexes(),
            vec![schema.to_owned(), table.to_owned(), name.to_owned()],
        )]
    }

    fn index_def(
        &self,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
    ) -> Option<IndexDef> {
        table::indexes(schema, table, &rows[0])
            .into_iter()
            .find(|index| index.def.name == name)
            .map(|index| index.def)
    }

    fn create_index(&self, def: &IndexDef, quote: Quote) -> Vec<String> {
        alter::create_index(def, quote)
    }

    fn alter_index(&self, old: &IndexDef, new: &IndexDef, _: &str, quote: Quote) -> Vec<String> {
        alter::alter_index(old, new, quote)
    }

    fn drop_index(&self, schema: &str, table: &str, name: &str, quote: Quote) -> String {
        alter::drop_index(schema, table, name, quote)
    }

    fn new_view_source(&self) -> &'static str {
        "AS\nSELECT * FROM "
    }

    fn view_reads(&self, schema: &str, name: &str) -> Reads {
        let params = vec![schema.to_owned(), name.to_owned()];
        vec![(table::VIEW, params.clone()), (self.grants(), params)]
    }

    fn view_def(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Option<ViewDef> {
        let row = rows[0].first()?;
        let source = ViewSource {
            query: text(row, 0),
            check_option: text(row, 1),
            security: text(row, 2),
        };
        let view = ddl::qualified(schema, name, quote);
        Some(ViewDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            source: script::view_statement("ALTER", &view, &source),
            comment: String::new(),
            grants: if self.maria {
                grant_list(&table::privilege_rows(&rows[1], 1), &VIEW_PRIVILEGES)
            } else {
                grant_list(&rows[1], &VIEW_PRIVILEGES)
            },
            extended_properties: Vec::new(),
            dependents: Vec::new(),
        })
    }

    fn create_view(
        &self,
        schema: &str,
        name: &str,
        source: &str,
        _: &str,
        _: bool,
        quote: Quote,
    ) -> Vec<String> {
        vec![format!(
            "CREATE VIEW {}\n{source}",
            ddl::qualified(schema, name, quote)
        )]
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

    fn has_sequences(&self) -> bool {
        self.maria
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

    fn new_trigger_body(&self, _: Kind, _: &str, table: &str, quote: Quote) -> String {
        trigger::new_body(table, quote)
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
        trigger::alter(self.maria, old, new, quote)
    }

    fn drop_trigger(&self, _: Kind, _: &str, _: &str, name: &str, quote: Quote) -> String {
        trigger::drop(name, quote)
    }

    fn has_events(&self) -> bool {
        true
    }

    fn event_reads(&self, schema: &str, name: &str) -> Reads {
        event::reads(schema, name)
    }

    fn event_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<EventDef> {
        event::def(schema, name, rows)
    }

    fn create_event(&self, def: &EventDef, quote: Quote) -> Vec<String> {
        event::create(def, quote)
    }

    fn alter_event(&self, old: &EventDef, new: &EventDef, quote: Quote) -> Vec<String> {
        event::alter(old, new, quote)
    }

    fn drop_event(&self, schema: &str, name: &str, quote: Quote) -> String {
        event::drop(schema, name, quote)
    }

    /// A comment is one of the source's characteristics.
    fn routine_comments(&self) -> bool {
        false
    }

    fn new_routine_source(&self, folder: Folder) -> Option<&'static str> {
        (folder != Folder::Packages || self.maria).then(|| routine::new_source(folder))
    }

    /// MariaDB's packages: a specification and a body.
    fn has_body(&self, folder: Folder) -> bool {
        self.maria && folder == Folder::Packages
    }

    fn new_body(&self, folder: Folder) -> &'static str {
        if self.has_body(folder) {
            routine::NEW_PACKAGE_BODY
        } else {
            ""
        }
    }

    fn create_with_body(
        &self,
        _folder: Folder,
        schema: &str,
        name: &str,
        spec: &str,
        body: &str,
        quote: Quote,
    ) -> Vec<String> {
        routine::create_package(schema, name, spec, body, quote)
    }

    fn routine_reads(&self, schema: &str, name: &str) -> Reads {
        routine::reads(self.maria, schema, name)
    }

    fn routine_def(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Result<RoutineDef, String> {
        routine::def(self.maria, folder, schema, name, rows, quote)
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
        routine::alter(self.maria, old, new, quote)
    }

    fn drop_routine(&self, folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
        routine::drop(folder, schema, name, quote)
    }

    fn privileges(&self, folder: Folder) -> &'static [Privilege] {
        match folder {
            Folder::Views => &VIEW_PRIVILEGES,
            Folder::Procedures | Folder::Functions | Folder::Packages => &routine::PRIVILEGES,
            Folder::Sequences => &sequence::PRIVILEGES,
            _ if self.maria => &table::MARIADB_TABLE_PRIVILEGES,
            _ => &table::TABLE_PRIVILEGES,
        }
    }

    fn column_privileges(&self) -> &'static [Privilege] {
        &COLUMN_PRIVILEGES
    }

    fn column_grants(&self) -> &'static str {
        if self.maria {
            MARIADB_COLUMN_GRANTS
        } else {
            COLUMN_GRANTS
        }
    }

    fn column_grant_list(&self, rows: &[Row]) -> Vec<ColumnGrant> {
        let rows = if self.maria {
            table::privilege_rows(rows, 1)
        } else {
            rows.to_vec()
        };
        privilege_lists(&rows, &COLUMN_PRIVILEGES)
            .into_iter()
            .map(|(column, privileges)| ColumnGrant { column, privileges })
            .collect()
    }

    fn all_column_grants(&self) -> Option<&'static str> {
        Some(match self.maria {
            true => table::MARIADB_COLUMN_GRANTS,
            false => table::COLUMN_GRANTS,
        })
    }

    fn all_column_grant_list(&self, rows: &[Row]) -> Vec<ColumnPrivilege> {
        let rows = match self.maria {
            true => table::privilege_rows(rows, 2),
            false => rows.to_vec(),
        };
        rows.iter().filter_map(ColumnPrivilege::from_row).collect()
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

impl MySql {
    fn tablespaces(&self) -> &'static str {
        if self.maria {
            NO_TABLESPACES
        } else {
            TABLESPACES
        }
    }

    fn principals(&self) -> &'static str {
        if self.maria {
            MARIADB_PRIVILEGE_HOLDERS
        } else {
            MYSQL_PRINCIPALS
        }
    }
}
