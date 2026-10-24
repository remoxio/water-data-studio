//! What auto completion offers on Db2.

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
        default_schema: "",
        current_schema: Some("select rtrim(current schema) from sysibm.sysdummy1"),
    }
}

/// Db2 has no table of its keywords, so the query returns WDS's.
static KEYWORDS: LazyLock<String> = LazyLock::new(|| {
    let words: Vec<String> = RESERVED.iter().map(|word| format!("('{word}')")).collect();
    format!(
        "select k from (values {}) as t(k) order by 1",
        words.join(", ")
    )
});

const SCHEMAS: &str = "select rtrim(schemaname) from syscat.schemata order by 1";

/// A schema's tables, views, aliases, nicknames, sequences, routines, types
/// and global variables: name, kind. Takes the schema.
const OBJECTS: &str = "\
with p(s) as (values (cast(? as varchar(128))))
select tabname, case type when 'V' then 'view' when 'W' then 'view' when 'S' then 'materialized view'
    when 'A' then 'alias' when 'N' then 'nickname' else 'table' end
from syscat.tables, p where tabschema = p.s and type <> 'H'
union all
select seqname, 'sequence' from syscat.sequences, p where seqschema = p.s and seqtype = 'S'
union all
select distinct routinename, case routinetype when 'P' then 'procedure' else 'function' end
from syscat.routines, p
where routineschema = p.s and routinetype in ('P', 'F') and origin <> 'S' and routinemodulename is null
union all
select typename, 'type' from syscat.datatypes, p
where typeschema = p.s and metatype <> 'S' and typemodulename is null
union all
select varname, 'variable' from syscat.variables, p where varschema = p.s and varmodulename is null
order by 1";

/// A table's or view's columns: name, type. Takes the schema and the name.
const COLUMNS: &str = "\
select colname, typename ||
  case when typename in ('VARCHAR', 'CHARACTER', 'VARGRAPHIC', 'GRAPHIC', 'BINARY', 'VARBINARY')
    then '(' || length || ')'
    when typename = 'DECIMAL' then '(' || length || ',' || scale || ')' else '' end
from syscat.columns
where tabschema = ? and tabname = ? and hidden <> 'I'
order by colno";
