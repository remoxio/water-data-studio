//! The object forms for Oracle. Tables are in [`table`]. Views and triggers
//! are made with CREATE OR REPLACE, which keeps a view's grants. Indexes
//! are made NORMAL or BITMAP; Alter renames one or moves it. The database
//! forms are still to come, so [`Forms::has_form`] keeps them from opening.

use super::{Oracle, ddl, fields, routine, sequence, synonym, table};
use crate::forms::{
    DatabaseFeatures, DatabaseReads, Forms, IndexFeatures, NewDatabase, RoutineDef, SampleType,
    SequenceDef, SequenceFeatures, SynonymDef, TABLE_PLACEHOLDER, TableFeatures, TriggerDef,
    TypeModifiers, ViewDef, exact, sample, sized, timed,
};
use crate::index::{IndexColumn, IndexDef};
use crate::scripts::Reads;
use crate::table::{ColumnGrant, ConstraintKind, Privilege, TableDef, privilege_lists};
use crate::table::{Grant, grant_list};
use crate::tree::text;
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

/// Every grantee's privileges on a table's columns: (column, grantee,
/// privilege, grantable). Takes the schema and table.
const ALL_COLUMN_GRANTS: &str = "\
select p.column_name, p.grantee, p.privilege, case p.grantable when 'YES' then '1' else '0' end
from all_col_privs p
join all_tab_columns c on c.owner = p.table_schema and c.table_name = p.table_name
  and c.column_name = p.column_name
where p.table_schema = ? and p.table_name = ?
order by c.column_id, 2, 3";

/// The columns of a table: (name, type). Takes the schema and table.
const TABLE_COLUMNS: &str = "\
select column_name, data_type from all_tab_columns
where owner = ? and table_name = ?
order by column_id";

const TABLES: &str = "select table_name from all_tables where owner = ? order by 1";

const SCHEMAS: &str = "select username from all_users order by 1";

const NO_TABLESPACES: &str = "select tablespace_name from user_tablespaces where 1 = 0";

/// Who can be granted: (name, '1' for a user).
const GRANTEES: &str = "\
select username, '1' from all_users
union all select role, '0' from dba_roles
union all select 'PUBLIC', '0' from dual
order by 1";

const DATA_TYPES: &str = "\
select column_value from table(sys.odcivarchar2list('VARCHAR2', 'NVARCHAR2', 'CHAR', 'NCHAR',
  'NUMBER', 'FLOAT', 'BINARY_FLOAT', 'BINARY_DOUBLE', 'DATE', 'TIMESTAMP',
  'TIMESTAMP WITH TIME ZONE', 'TIMESTAMP WITH LOCAL TIME ZONE', 'INTERVAL YEAR TO MONTH',
  'INTERVAL DAY TO SECOND', 'CLOB', 'NCLOB', 'BLOB', 'RAW', 'BOOLEAN', 'JSON', 'VECTOR', 'ROWID'))";

/// One row: NOT NULL constraints have names.
const SERVER: &str = "select '1' from dual";

/// One row: a view's query. Takes the schema and the view.
const VIEW: &str = "select text from all_views where owner = ? and view_name = ?";

/// One row for a materialized view: (query, refresh method, mode), read
/// apart from views' as LONG columns take no UNION. Takes the schema and
/// name.
const MATERIALIZED_VIEW: &str = "\
select query, refresh_method, refresh_mode from all_mviews where owner = ? and mview_name = ?";

const MATERIALIZED_VIEW_COMMENT: &str =
    "select comments from all_mview_comments where owner = ? and mview_name = ?";

/// What is granted on the object as a whole: (grantee, privilege, '1' with
/// grant option). Takes the schema and the object. The DBA view, as the
/// owner is the grantor of what an administrator grants on it.
const GRANTS: &str = "\
select grantee, privilege, case grantable when 'YES' then '1' else '0' end from dba_tab_privs
where owner = ? and table_name = ?
order by grantee, privilege";

/// One row: a table's or view's comment. Takes the schema and the name.
const COMMENT: &str = "select comments from all_tab_comments where owner = ? and table_name = ?";

const TABLESPACES: &str = "\
select tablespace_name from user_tablespaces where contents = 'PERMANENT' order by 1";

const INDEX_TYPES: &str = "select 'NORMAL' from dual union all select 'BITMAP' from dual";

/// One row: where the login's objects go when no tablespace is named.
const DEFAULT_TABLESPACE: &str = "select default_tablespace from user_users";

/// One row: whether the index is unique, its type and tablespace. Takes the
/// schema, the table and the index.
const INDEX: &str = "\
select uniqueness, index_type, tablespace_name from all_indexes
where owner = ? and table_name = ? and index_name = ?";

/// The index's key columns: (column, ASC or DESC, the expression of a
/// function-based one). Takes the schema, the table and the index.
const INDEX_COLUMNS: &str = "\
select c.column_name, c.descend, e.column_expression from all_ind_columns c
left join all_ind_expressions e on e.index_owner = c.index_owner and e.index_name = c.index_name
  and e.column_position = c.column_position
where c.index_owner = ? and c.table_name = ? and c.index_name = ?
order by c.column_position";

/// One row: the trigger's header after its name, its WHEN condition and its
/// body. Takes the schema and the trigger.
const TRIGGER: &str = "\
select description, when_clause, trigger_body from all_triggers
where owner = ? and trigger_name = ?";

/// `statement` with what follows its first `word` (VIEW), the name it
/// makes, as `name`.
fn named_after(statement: &str, word: &str, name: &str) -> String {
    let upper = statement.to_ascii_uppercase();
    let Some(at) = upper.find(&format!(" {word} ")) else {
        return statement.to_owned();
    };
    let start = at + word.len() + 2;
    let rest = &statement[start..];
    let skipped = rest.len() - rest.trim_start().len();
    let start = start + skipped;
    let end = statement[start..]
        .find(|c: char| c.is_whitespace() || c == '(')
        .map_or(statement.len(), |n| start + n);
    format!("{}{name}{}", &statement[..start], &statement[end..])
}

/// GRANTs and REVOKEs that turn `old` into `new` on `object`. A grant
/// option taken away goes with its privilege, which is granted again.
fn alter_grants(object: &str, old: &[Grant], new: &[Grant], quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    let grantees: std::collections::BTreeSet<&str> =
        old.iter().chain(new).map(|g| g.grantee.as_str()).collect();
    for grantee in grantees {
        let find = |list: &[Grant]| {
            list.iter()
                .find(|g| g.grantee == grantee)
                .map(|g| g.privileges.clone())
                .unwrap_or_default()
        };
        let (before, after) = (find(old), find(new));
        let who = if grantee == "PUBLIC" {
            grantee.to_owned()
        } else {
            ddl::name(grantee, quote)
        };
        let keyword = |p: &Privilege| p.keyword().to_owned();
        let revoked: Vec<String> = before
            .iter()
            .filter(|(p, option)| after.get(p).is_none_or(|kept| **option && !kept))
            .map(|(p, _)| keyword(p))
            .collect();
        if !revoked.is_empty() {
            statements.push(format!(
                "REVOKE {} ON {object} FROM {who}",
                revoked.join(", ")
            ));
        }
        for option in [false, true] {
            let granted: Vec<String> = after
                .iter()
                .filter(|(p, o)| {
                    **o == option
                        && (revoked.contains(&keyword(p))
                            || before.get(p).is_none_or(|was| !was && option))
                })
                .map(|(p, _)| keyword(p))
                .collect();
            if !granted.is_empty() {
                let with = if option { " WITH GRANT OPTION" } else { "" };
                statements.push(format!(
                    "GRANT {} ON {object} TO {who}{with}",
                    granted.join(", ")
                ));
            }
        }
    }
    statements
}

fn comment_on(object: &str, comment: &str) -> String {
    format!(
        "COMMENT ON TABLE {object} IS '{}'",
        comment.replace('\'', "''")
    )
}

fn comment_on_materialized(object: &str, comment: &str) -> String {
    format!(
        "COMMENT ON MATERIALIZED VIEW {object} IS '{}'",
        comment.replace('\'', "''")
    )
}

impl Forms for Oracle {
    /// Oracle's routines have none.
    fn routine_comments(&self) -> bool {
        false
    }

    fn fields(&self, folder: Folder) -> &'static [crate::accounts::Setting] {
        fields::fields(folder)
    }

    fn field_reads(&self, folder: Folder, schema: &str, name: Option<&str>) -> Reads {
        fields::reads(folder, schema, name)
    }

    fn create_with_fields(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        values: &std::collections::BTreeMap<String, String>,
        quote: Quote,
    ) -> Vec<String> {
        fields::create(folder, schema, name, values, quote)
    }

    fn alter_with_fields(
        &self,
        folder: Folder,
        schema: &str,
        old_name: &str,
        name: &str,
        old: &std::collections::BTreeMap<String, String>,
        new: &std::collections::BTreeMap<String, String>,
        quote: Quote,
    ) -> Vec<String> {
        fields::alter(folder, schema, old_name, name, old, new, quote)
    }

    fn drop_with_fields(&self, folder: Folder, _schema: &str, name: &str, quote: Quote) -> String {
        match folder {
            Folder::Tablespaces => format!("DROP TABLESPACE {}", ddl::name(name, quote)),
            Folder::Datafiles => fields::drop_datafile(name),
            _ => String::new(),
        }
    }

    fn renames_with_fields(&self, folder: Folder) -> bool {
        folder == Folder::Tablespaces
    }

    fn fixed_fields(&self, folder: Folder) -> &'static [&'static str] {
        match folder {
            Folder::Tablespaces => fields::TABLESPACE_FIXED,
            Folder::Datafiles => fields::DATAFILE_FIXED,
            _ => &[],
        }
    }

    fn synonym_parts(&self) -> &'static [&'static str] {
        synonym::PARTS
    }

    fn public_synonyms(&self) -> bool {
        true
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

    fn has_form(&self, kind: Folder) -> bool {
        matches!(
            kind,
            Folder::Tables | Folder::Views | Folder::Indexes | Folder::Triggers
        )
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
            // An identity's clause is its default.
            identity: false,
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
            key_tablespace: true,
        }
    }

    fn table_lists(&self, _schema: &str) -> Reads {
        vec![
            (SCHEMAS, vec![]),
            (NO_TABLESPACES, vec![]),
            (GRANTEES, vec![]),
            (DATA_TYPES, vec![]),
            (SERVER, vec![]),
        ]
    }

    fn table_reads(&self, schema: &str, name: &str) -> Reads {
        [
            table::TABLE,
            table::COLUMNS,
            table::CONSTRAINTS,
            table::CONSTRAINT_COLUMNS,
            GRANTS,
        ]
        .into_iter()
        .map(|sql| (sql, vec![schema.to_owned(), name.to_owned()]))
        .collect()
    }

    fn table_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> TableDef {
        let grants = grant_list(rows.get(4).map_or(&[], Vec::as_slice), &TABLE_PRIVILEGES);
        table::def(schema, name, rows, grants)
    }

    fn table_columns(&self) -> &'static str {
        TABLE_COLUMNS
    }

    fn user_types(&self) -> Option<&'static str> {
        Some(USER_TYPES)
    }

    fn sample_types(&self) -> &'static [SampleType] {
        const TYPES: [SampleType; 6] = [
            exact("NUMBER", "10", "0"),
            exact("NUMBER", "12", "2"),
            sized("VARCHAR2", "40"),
            sample("CLOB"),
            timed("DATE"),
            timed("TIMESTAMP"),
        ];
        &TYPES
    }

    fn type_modifiers(&self, data_type: &str) -> TypeModifiers {
        TypeModifiers {
            length: matches!(
                data_type,
                "VARCHAR2" | "NVARCHAR2" | "CHAR" | "NCHAR" | "RAW"
            ),
            precision: matches!(data_type, "NUMBER" | "FLOAT"),
            scale: data_type == "NUMBER",
            ..TypeModifiers::default()
        }
    }

    fn create_table(&self, def: &TableDef, quote: Quote) -> Vec<String> {
        let mut statements = table::create(def, quote);
        let object = ddl::qualified(&def.schema, &def.name, quote);
        statements.extend(alter_grants(&object, &[], &def.grants, quote));
        statements
    }

    fn alter_table(&self, old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
        let mut statements = table::alter(old, new, quote);
        let object = ddl::qualified(&old.schema, &new.name, quote);
        statements.extend(alter_grants(&object, &old.grants, &new.grants, quote));
        statements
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
            method_hint: "NORMAL is a B-tree; BITMAP suits columns of few values.",
            default_method: "NORMAL",
            tablespace: Some("Tablespace"),
            include: false,
            comment: false,
            predicate: false,
        }
    }

    fn index_lists(&self, schema: &str) -> Reads {
        vec![
            (SCHEMAS, vec![]),
            (TABLES, vec![schema.to_owned()]),
            (TABLESPACES, vec![]),
            (INDEX_TYPES, vec![]),
            (DEFAULT_TABLESPACE, vec![]),
        ]
    }

    fn index_tables(&self) -> &'static str {
        TABLES
    }

    fn index_reads(&self, schema: &str, table: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), table.to_owned(), name.to_owned()];
        vec![(INDEX, named.clone()), (INDEX_COLUMNS, named)]
    }

    /// A DESC column is an expression, its column's name in quotes: it
    /// reads as that column.
    fn index_def(
        &self,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
    ) -> Option<IndexDef> {
        let row = rows.first()?.first()?;
        let index_type = text(row, 1);
        let columns = rows
            .get(1)
            .into_iter()
            .flatten()
            .map(|row| {
                let expression = text(row, 2);
                let descending = text(row, 1) == "DESC";
                let quoted = expression.starts_with('"')
                    && expression.ends_with('"')
                    && !expression[1..expression.len() - 1].contains('"');
                match (expression.is_empty(), quoted) {
                    (true, _) => IndexColumn {
                        name: text(row, 0),
                        expression: false,
                        descending,
                    },
                    (false, true) => IndexColumn {
                        name: expression.trim_matches('"').to_owned(),
                        expression: false,
                        descending,
                    },
                    (false, false) => IndexColumn {
                        name: expression,
                        expression: true,
                        descending,
                    },
                }
            })
            .collect();
        Some(IndexDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            table: table.to_owned(),
            unique: text(row, 0) == "UNIQUE",
            method: if index_type.contains("BITMAP") {
                "BITMAP".into()
            } else if index_type.starts_with("NORMAL") || index_type.starts_with("FUNCTION-BASED") {
                "NORMAL".into()
            } else {
                index_type
            },
            columns,
            tablespace: text(row, 2),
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
        let kind = if def.method == "BITMAP" {
            "BITMAP "
        } else if def.unique {
            "UNIQUE "
        } else {
            ""
        };
        let mut statement = format!(
            "CREATE {kind}INDEX {} ON {} ({})",
            ddl::qualified(&def.schema, &def.name, quote),
            ddl::qualified(&def.schema, &def.table, quote),
            columns.join(", ")
        );
        if !def.tablespace.is_empty() {
            statement.push_str(&format!(
                " TABLESPACE {}",
                ddl::name(&def.tablespace, quote)
            ));
        }
        vec![statement]
    }

    /// Renamed, or rebuilt in another tablespace.
    fn alter_index(
        &self,
        old: &IndexDef,
        new: &IndexDef,
        default_tablespace: &str,
        quote: Quote,
    ) -> Vec<String> {
        let mut statements = Vec::new();
        if old.name != new.name {
            statements.push(format!(
                "ALTER INDEX {} RENAME TO {}",
                ddl::qualified(&old.schema, &old.name, quote),
                ddl::name(&new.name, quote)
            ));
        }
        if old.tablespace != new.tablespace {
            let tablespace = if new.tablespace.is_empty() {
                default_tablespace
            } else {
                &new.tablespace
            };
            statements.push(format!(
                "ALTER INDEX {} REBUILD TABLESPACE {}",
                ddl::qualified(&old.schema, &new.name, quote),
                ddl::name(tablespace, quote)
            ));
        }
        statements
    }

    /// An index's name is its schema's, whatever its table.
    fn drop_index(&self, schema: &str, _table: &str, name: &str, quote: Quote) -> String {
        format!("DROP INDEX {}", ddl::qualified(schema, name, quote))
    }

    fn new_view_source(&self) -> &'static str {
        "AS\nSELECT * FROM DUAL"
    }

    fn view_reads(&self, schema: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), name.to_owned()];
        vec![
            (VIEW, named.clone()),
            (GRANTS, named.clone()),
            (COMMENT, named.clone()),
            (MATERIALIZED_VIEW, named.clone()),
            (MATERIALIZED_VIEW_COMMENT, named),
        ]
    }

    fn view_def(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Option<ViewDef> {
        let view = ddl::qualified(schema, name, quote);
        let first = |ix: usize| rows.get(ix).and_then(|rows| rows.first());
        let (source, comment) = match (first(0), first(3)) {
            (Some(row), _) => (
                format!("CREATE OR REPLACE VIEW {view} AS\n{}", text(row, 0).trim()),
                first(2),
            ),
            (None, Some(row)) => (
                format!(
                    "CREATE MATERIALIZED VIEW {view}\nREFRESH {} ON {}\nAS\n{}",
                    text(row, 1),
                    text(row, 2),
                    text(row, 0).trim()
                ),
                first(4),
            ),
            _ => return None,
        };
        Some(ViewDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            source,
            comment: comment.map(|row| text(row, 0)).unwrap_or_default(),
            grants: grant_list(rows.get(1).map_or(&[], Vec::as_slice), &VIEW_PRIVILEGES),
            ..ViewDef::default()
        })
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
        let view = ddl::qualified(schema, name, quote);
        if materialized {
            let mut statements = vec![format!("CREATE MATERIALIZED VIEW {view} {source}")];
            if !comment.trim().is_empty() {
                statements.push(comment_on_materialized(&view, comment.trim()));
            }
            return statements;
        }
        let mut statements = vec![format!("CREATE VIEW {view} {source}")];
        if !comment.trim().is_empty() {
            statements.push(comment_on(&view, comment.trim()));
        }
        statements
    }

    /// A renamed view is made under its new name, its grants given again,
    /// and the old one dropped.
    fn alter_view(&self, old: &ViewDef, new: &ViewDef, quote: Quote) -> Vec<String> {
        let view = ddl::qualified(&old.schema, &new.name, quote);
        let renamed = old.name != new.name;
        let mut statements = Vec::new();
        if renamed || old.source.trim() != new.source.trim() {
            let source = new.source.trim();
            statements.push(if renamed {
                named_after(source, "VIEW", &view)
            } else {
                source.to_owned()
            });
        }
        if renamed {
            statements.push(self.drop_view(&old.schema, &old.name, false, quote));
        }
        let granted: &[Grant] = if renamed { &[] } else { &old.grants };
        statements.extend(alter_grants(&view, granted, &new.grants, quote));
        if new.comment.trim() != old.comment.trim() || (renamed && !new.comment.trim().is_empty()) {
            statements.push(comment_on(&view, new.comment.trim()));
        }
        statements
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

    fn new_trigger_body(&self, _kind: Kind, schema: &str, table: &str, quote: Quote) -> String {
        let table = if table.is_empty() {
            TABLE_PLACEHOLDER.to_owned()
        } else {
            ddl::qualified(schema, table, quote)
        };
        format!("BEFORE INSERT ON {table}\nFOR EACH ROW\nBEGIN\n  NULL;\nEND;")
    }

    fn trigger_reads(&self, _kind: Kind, schema: &str, _table: &str, name: &str) -> Reads {
        vec![(TRIGGER, vec![schema.to_owned(), name.to_owned()])]
    }

    /// Its header as written after its name, its WHEN and its body.
    fn trigger_def(
        &self,
        _kind: Kind,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Option<TriggerDef> {
        let row = rows.first()?.first()?;
        let description = text(row, 0);
        let header = description
            .trim_start()
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest)
            .trim();
        let when = text(row, 1);
        let mut body = header.to_owned();
        if !when.trim().is_empty() {
            body.push_str(&format!("\nWHEN ({})", when.trim()));
        }
        body.push_str(&format!("\n{}", text(row, 2).trim()));
        Some(TriggerDef {
            schema: schema.to_owned(),
            table: table.to_owned(),
            name: name.to_owned(),
            body,
        })
    }

    fn create_trigger(&self, _kind: Kind, def: &TriggerDef, quote: Quote) -> String {
        format!(
            "CREATE OR REPLACE TRIGGER {} {}",
            ddl::qualified(&def.schema, &def.name, quote),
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
        let mut statements = Vec::new();
        if old.name != new.name {
            statements.push(format!(
                "ALTER TRIGGER {} RENAME TO {}",
                ddl::qualified(&old.schema, &old.name, quote),
                ddl::name(&new.name, quote)
            ));
        }
        if old.body.trim() != new.body.trim() {
            statements.push(self.create_trigger(kind, new, quote));
        }
        statements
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

    fn new_routine_source(&self, folder: Folder) -> Option<&'static str> {
        matches!(
            folder,
            Folder::Procedures | Folder::Functions | Folder::Packages | Folder::Datatypes
        )
        .then(|| routine::new_source(folder))
    }

    fn has_body(&self, folder: Folder) -> bool {
        matches!(folder, Folder::Packages | Folder::Datatypes)
    }

    fn new_body(&self, folder: Folder) -> &'static str {
        if folder == Folder::Packages {
            routine::NEW_PACKAGE_BODY
        } else {
            ""
        }
    }

    fn create_with_body(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        spec: &str,
        body: &str,
        quote: Quote,
    ) -> Vec<String> {
        routine::create_with_body(folder, schema, name, spec, body, quote)
    }

    fn routine_reads(&self, schema: &str, name: &str) -> Reads {
        routine::reads(schema, name, GRANTS)
    }

    fn routine_def(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        quote: Quote,
    ) -> Result<RoutineDef, String> {
        let grants = grant_list(rows.get(1).map_or(&[], Vec::as_slice), &ROUTINE_PRIVILEGES);
        routine::def(
            folder,
            schema,
            name,
            rows,
            grants,
            &ROUTINE_PRIVILEGES,
            quote,
        )
    }

    fn create_routine(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        source: &str,
        quote: Quote,
    ) -> Vec<String> {
        routine::create(folder, schema, name, source, quote)
    }

    fn alter_routine(&self, old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
        let (mut statements, renamed) = routine::alter(old, new, quote);
        let granted: &[Grant] = if renamed { &[] } else { &old.grants };
        let object = ddl::qualified(&old.schema, &new.name, quote);
        statements.extend(alter_grants(&object, granted, &new.grants, quote));
        statements
    }

    fn has_sequences(&self) -> bool {
        true
    }

    fn sequence_features(&self) -> SequenceFeatures {
        sequence::FEATURES
    }

    fn sequence_reads(&self, schema: &str, name: &str) -> Reads {
        sequence::reads(schema, name, GRANTS)
    }

    fn sequence_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SequenceDef> {
        let grants = grant_list(rows.get(1).map_or(&[], Vec::as_slice), &SEQUENCE_PRIVILEGES);
        sequence::def(schema, name, rows, grants)
    }

    fn create_sequence(&self, def: &SequenceDef, quote: Quote) -> Vec<String> {
        let object = ddl::qualified(&def.schema, &def.name, quote);
        let mut statements = vec![sequence::create(def, quote)];
        statements.extend(alter_grants(&object, &[], &def.grants, quote));
        statements
    }

    fn alter_sequence(
        &self,
        old: &SequenceDef,
        new: &SequenceDef,
        quote: Quote,
    ) -> Result<Vec<String>, String> {
        let mut statements = sequence::alter(old, new, quote)?;
        let object = ddl::qualified(&old.schema, &old.name, quote);
        statements.extend(alter_grants(&object, &old.grants, &new.grants, quote));
        Ok(statements)
    }

    fn drop_sequence(&self, schema: &str, name: &str, quote: Quote) -> String {
        format!("DROP SEQUENCE {}", ddl::qualified(schema, name, quote))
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
            // Granted on what it stands for.
            Folder::Synonyms => &[],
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

    fn all_column_grants(&self) -> Option<&'static str> {
        Some(ALL_COLUMN_GRANTS)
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

/// Object types with their attributes' types, collections.
const USER_TYPES: &str = "\
select t.owner, t.type_name,
  case t.typecode
    when 'OBJECT' then '(' || (select listagg(a.attr_type_name ||
        case when a.attr_type_name in ('VARCHAR2', 'NVARCHAR2', 'CHAR', 'NCHAR') then '(' || a.length || ')'
          when a.precision is not null then '(' || a.precision || nvl2(a.scale, ',' || a.scale, '') || ')' end,
        ',') within group (order by a.attr_no)
      from all_type_attrs a where a.owner = t.owner and a.type_name = t.type_name) || ')'
    when 'COLLECTION' then 'COLLECTION'
    else '' end,
  '', ''
from all_types t
where t.owner in (select username from all_users where oracle_maintained = 'N')";

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(grantee: &str, privileges: &[(Privilege, bool)]) -> Grant {
        Grant {
            grantee: grantee.into(),
            privileges: privileges.iter().copied().collect(),
        }
    }

    #[test]
    fn grants_and_revokes_the_difference() {
        let old = [
            grant(
                "ANN",
                &[(Privilege::Select, true), (Privilege::Insert, false)],
            ),
            grant("BOB", &[(Privilege::Select, false)]),
        ];
        let new = [
            grant(
                "ANN",
                &[(Privilege::Select, false), (Privilege::Update, false)],
            ),
            grant("PUBLIC", &[(Privilege::Select, true)]),
        ];
        assert_eq!(
            alter_grants("HYDRO.V", &old, &new, Quote::Needed),
            [
                "REVOKE SELECT, INSERT ON HYDRO.V FROM ANN",
                "GRANT SELECT, UPDATE ON HYDRO.V TO ANN",
                "REVOKE SELECT ON HYDRO.V FROM BOB",
                "GRANT SELECT ON HYDRO.V TO PUBLIC WITH GRANT OPTION",
            ]
        );
    }

    #[test]
    fn renames_what_a_view_makes() {
        assert_eq!(
            named_after(
                "CREATE OR REPLACE VIEW HYDRO.A AS\nselect 1 from dual",
                "VIEW",
                "HYDRO.B"
            ),
            "CREATE OR REPLACE VIEW HYDRO.B AS\nselect 1 from dual"
        );
    }
}
