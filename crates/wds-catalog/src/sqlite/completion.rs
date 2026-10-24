//! What auto completion offers on SQLite.

use std::sync::LazyLock;

use super::ddl::RESERVED;
use crate::completion::Queries;

pub fn queries() -> Queries {
    Queries {
        keywords: &KEYWORDS,
        schemas: SCHEMAS,
        objects: OBJECTS,
        objects_params: 1,
        columns: COLUMNS,
        default_schema: "main",
        current_schema: None,
    }
}

/// SQLite has no table of its keywords, so the query returns WDS's.
static KEYWORDS: LazyLock<String> = LazyLock::new(|| {
    let words: Vec<String> = RESERVED.iter().map(|word| format!("('{word}')")).collect();
    format!(
        "select column1 from (values {}) order by 1",
        words.join(", ")
    )
});

const SCHEMAS: &str = "select name from pragma_database_list order by seq";

/// A database's tables and views: name, kind. Takes the database.
const OBJECTS: &str = "\
select name, case type when 'view' then 'view' else 'table' end from pragma_table_list
where schema = ? and type in ('table', 'view', 'virtual') and name not like 'sqlite\\_%' escape '\\'
order by name";

/// A table's or view's columns: name, type. Takes the database and the name.
const COLUMNS: &str = "\
select name, type from pragma_table_xinfo(?2, ?1) where hidden <> 1 order by cid";
