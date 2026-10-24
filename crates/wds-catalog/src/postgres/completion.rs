//! What auto completion offers on PostgreSQL.

use crate::completion::Queries;

pub const QUERIES: Queries = Queries {
    keywords: KEYWORDS,
    schemas: SCHEMAS,
    objects: OBJECTS,
    objects_params: 3,
    columns: COLUMNS,
    default_schema: "public",
    current_schema: None,
};

/// The server's SQL keywords, upper case. No parameters.
pub const KEYWORDS: &str =
    "select pg_catalog.upper(word) from pg_catalog.pg_get_keywords() order by 1";

/// Schema names, without TOAST and temporary schemas. No parameters.
pub const SCHEMAS: &str = "\
select nspname from pg_catalog.pg_namespace
where nspname !~ '^pg_(toast|temp_|toast_temp_)'
order by 1";

/// A schema's tables, views, sequences, functions and types: name, kind.
/// Takes the schema three times.
pub const OBJECTS: &str = "\
select c.relname, case c.relkind when 'v' then 'view' when 'm' then 'materialized view'
  when 'f' then 'foreign table' when 'S' then 'sequence' else 'table' end
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = ? and c.relkind in ('r', 'p', 'v', 'm', 'f', 'S')
union
select p.proname, case p.prokind when 'p' then 'procedure' when 'a' then 'aggregate'
  else 'function' end
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
where n.nspname = ? and p.prokind <> 'w'
union
select t.typname, case t.typtype when 'd' then 'domain' else 'type' end
from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
left join pg_catalog.pg_class c on c.oid = t.typrelid
where n.nspname = ? and t.typtype in ('c', 'd', 'e', 'r')
  and (t.typrelid = 0 or c.relkind = 'c')
order by 1";

/// A table's or view's columns: name, type. Takes the schema and the name.
pub const COLUMNS: &str = "\
select a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod)
from pg_catalog.pg_attribute a
where a.attrelid = pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))
  and a.attnum > 0 and not a.attisdropped
order by a.attnum";
