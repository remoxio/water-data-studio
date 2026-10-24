//! What auto completion offers on SQL Server.

use std::sync::LazyLock;

use super::ddl::RESERVED;
use crate::completion::Queries;

pub fn queries() -> Queries {
    Queries {
        keywords: &KEYWORDS,
        schemas: SCHEMAS,
        objects: OBJECTS,
        objects_params: 2,
        columns: COLUMNS,
        default_schema: "dbo",
        current_schema: None,
    }
}

/// Keywords besides the reserved ones.
const MORE_KEYWORDS: &[&str] = &[
    "APPLY",
    "CATCH",
    "CONCAT",
    "FIRST",
    "INCLUDE",
    "LAST",
    "MATCHED",
    "MAX",
    "NEXT",
    "NOLOCK",
    "OFFSET",
    "ONLY",
    "OUTPUT",
    "PARTITION",
    "PERSISTED",
    "ROWS",
    "SEQUENCE",
    "SOURCE",
    "SYNONYM",
    "TARGET",
    "THROW",
    "TRY",
    "TYPE",
    "WITHIN",
];

/// SQL Server lists no keywords, so the query returns WDS's.
static KEYWORDS: LazyLock<String> = LazyLock::new(|| {
    let values: Vec<String> = RESERVED
        .iter()
        .chain(MORE_KEYWORDS)
        .map(|word| format!("('{word}')"))
        .collect();
    format!(
        "select word from (values {}) as k(word) order by word",
        values.join(", ")
    )
});

const SCHEMAS: &str = "\
select name from sys.schemas
where schema_id < 16384 or schema_id > 16399
order by name";

/// User and system objects of a schema, and its types. Takes the schema
/// twice.
const OBJECTS: &str = "\
select o.name, case o.type when 'U' then 'table' when 'S' then 'table' when 'V' then 'view'
  when 'SN' then 'synonym' when 'SO' then 'sequence' when 'P' then 'procedure'
  when 'X' then 'procedure' else 'function' end
from sys.all_objects o
where o.schema_id = schema_id(?)
  and o.type in ('U', 'S', 'V', 'SN', 'SO', 'P', 'X', 'FN', 'IF', 'TF', 'FS', 'FT')
union
select t.name, 'type' from sys.types t
where t.schema_id = schema_id(?) and t.is_user_defined = 1
order by 1";

/// Takes the schema and name.
const COLUMNS: &str = "\
select c.name, ty.name
  + case when ty.name in ('varchar', 'char', 'varbinary', 'binary')
      then '(' + case when c.max_length = -1 then 'max' else cast(c.max_length as varchar(10)) end + ')'
    when ty.name in ('nvarchar', 'nchar')
      then '(' + case when c.max_length = -1 then 'max' else cast(c.max_length / 2 as varchar(10)) end + ')'
    when ty.name in ('decimal', 'numeric')
      then '(' + cast(c.precision as varchar(10)) + ', ' + cast(c.scale as varchar(10)) + ')'
    else '' end
from sys.all_columns c
join sys.types ty on ty.user_type_id = c.user_type_id
where c.object_id = object_id(quotename(?) + '.' + quotename(?))
order by c.column_id";
