//! What auto completion offers on MySQL and MariaDB.

use std::sync::LazyLock;

use super::ddl::RESERVED;
use super::legacy;
use crate::completion::Queries;

pub fn queries() -> Queries {
    Queries {
        keywords: &KEYWORDS,
        schemas: SCHEMAS,
        objects: OBJECTS,
        objects_params: 2,
        columns: COLUMNS,
        default_schema: "",
        current_schema: None,
    }
}

/// MySQL 4.x's, read with SHOW statements.
pub fn legacy_queries() -> Queries {
    Queries {
        keywords: &LEGACY_KEYWORDS,
        schemas: legacy::SCHEMAS,
        objects: legacy::OBJECTS,
        objects_params: 1,
        columns: legacy::COLUMN_TYPES,
        default_schema: "",
        current_schema: None,
    }
}

/// Keywords besides the reserved ones.
const MORE_KEYWORDS: &[&str] = &[
    "AFTER",
    "AUTO_INCREMENT",
    "BEGIN",
    "CHARSET",
    "COMMENT",
    "COMMIT",
    "DEFINER",
    "DO",
    "DUPLICATE",
    "END",
    "ENGINE",
    "EVENT",
    "FIRST",
    "INVISIBLE",
    "JSON",
    "LAST",
    "MODIFY",
    "NEXT",
    "OFFSET",
    "PREPARE",
    "ROLLBACK",
    "SEQUENCE",
    "SESSION",
    "START",
    "TEMPORARY",
    "TEXT",
    "TRANSACTION",
    "TRUNCATE",
    "VIEW",
];

/// The server lists no keywords, so the query returns WDS's.
static KEYWORDS: LazyLock<String> = LazyLock::new(|| {
    let words: Vec<String> = RESERVED
        .iter()
        .chain(MORE_KEYWORDS)
        .map(|word| format!("select '{word}' as word"))
        .collect();
    format!("{}\norder by 1", words.join(" union all "))
});

/// 4.x orders no UNION without parentheses: sorted here.
static LEGACY_KEYWORDS: LazyLock<String> = LazyLock::new(|| {
    let mut words: Vec<&str> = RESERVED.iter().chain(MORE_KEYWORDS).copied().collect();
    words.sort_unstable();
    let words: Vec<String> = words
        .iter()
        .map(|word| format!("select '{word}' as word"))
        .collect();
    words.join(" union all ")
});

const SCHEMAS: &str = "select schema_name from information_schema.schemata order by schema_name";

/// Tables, views, sequences and routines of a database. Takes the database
/// twice.
const OBJECTS: &str = "\
select table_name, case when table_type in ('VIEW', 'SYSTEM VIEW') then 'view'
  when table_type = 'SEQUENCE' then 'sequence' else 'table' end
from information_schema.tables where table_schema = ?
union all
select routine_name, lower(routine_type) from information_schema.routines
where routine_schema = ? and routine_type in ('PROCEDURE', 'FUNCTION')
order by 1";

/// Takes the database and name.
const COLUMNS: &str = "\
select column_name, column_type from information_schema.columns
where table_schema = ? and table_name = ?
order by ordinal_position";
