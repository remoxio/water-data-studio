//! What auto completion offers on Oracle.

use crate::completion::Queries;

pub const QUERIES: Queries = Queries {
    keywords: KEYWORDS,
    schemas: SCHEMAS,
    objects: OBJECTS,
    objects_params: 1,
    columns: COLUMNS,
    default_schema: "",
    current_schema: Some("select sys_context('USERENV', 'CURRENT_SCHEMA') from dual"),
};

/// The server's reserved words and keywords. No parameters.
pub const KEYWORDS: &str =
    "select keyword from v$reserved_words where length(keyword) > 1 order by 1";

pub const SCHEMAS: &str = "select username from all_users order by 1";

/// A schema's tables, views, sequences, synonyms, routines, packages and
/// types: name, kind. Takes the schema.
pub const OBJECTS: &str = "\
select object_name, lower(object_type) from all_objects
where owner = ? and object_type in ('TABLE', 'VIEW', 'MATERIALIZED VIEW', 'SEQUENCE', 'SYNONYM',
  'FUNCTION', 'PROCEDURE', 'PACKAGE', 'TYPE', 'DOMAIN')
and object_name not like 'BIN$%'
order by 1";

/// A table's or view's columns: name, type. Takes the schema and the name.
pub const COLUMNS: &str = "\
select column_name, data_type from all_tab_columns
where owner = ? and table_name = ?
order by column_id";
