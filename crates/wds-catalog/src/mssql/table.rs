//! Reading SQL Server tables, views and indexes into the shared models.

use crate::index::{IndexColumn, IndexDef};
pub(super) use crate::table::unwrap_parens;
use crate::table::{
    ColumnDef, ConstraintDef, ConstraintKind, Identity, Privilege, TableDef, grant_list,
};
use crate::tree::text;
use crate::{Quote, Row};

use super::ddl;

macro_rules! object_id {
    () => {
        "object_id(quotename(?) + '.' + quotename(?))"
    };
}

/// The privileges of tables and views.
pub const TABLE_PRIVILEGES: [Privilege; 10] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::References,
    Privilege::Alter,
    Privilege::Control,
    Privilege::TakeOwnership,
    Privilege::ViewDefinition,
    Privilege::ViewChangeTracking,
];

/// One row, none for no such object. Takes the schema and name of a table
/// or view.
pub const TABLE: &str = concat!(
    "select coalesce(user_name(o.principal_id), '') as owner,\n",
    "  coalesce(ds.name, '') as data_space, coalesce(ds.type, '') as data_space_type,\n",
    "  coalesce((select c.name from sys.index_columns ic\n",
    "    join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "    where ic.object_id = o.object_id and ic.index_id = i.index_id and ic.partition_ordinal = 1), '')\n",
    "    as partition_column,\n",
    "  coalesce(cast(ep.value as nvarchar(4000)), '') as comment,\n",
    "  case when t.is_memory_optimized = 1 then t.durability_desc else '' end as durability,\n",
    "  coalesce(schema_name(h.schema_id), '') as history_schema, coalesce(h.name, '') as history_table,\n",
    "  case when p.data_compression in (1, 2) then p.data_compression_desc else '' end as compression,\n",
    "  coalesce(col_name(pe.object_id, pe.start_column_id), '') as period_start,\n",
    "  coalesce(col_name(pe.object_id, pe.end_column_id), '') as period_end,\n",
    "  case when t.is_node = 1 then 'AS NODE' when t.is_edge = 1 then 'AS EDGE' else '' end as suffix,\n",
    "  case when lds.type = 'FG' then lds.name else '' end as lob_data_space,\n",
    // Ledger tables came with SQL Server 2022: read through JSON, the column
    // is missing before it.
    "  case json_value((select x.* from sys.tables x where x.object_id = t.object_id\n",
    "      for json path, without_array_wrapper), '$.ledger_type')\n",
    "    when '3' then 'LEDGER = ON (APPEND_ONLY = ON)' when '2' then 'LEDGER = ON' else '' end\n",
    "    as ledger\n",
    "from sys.objects o\n",
    "left join sys.tables t on t.object_id = o.object_id\n",
    "left join sys.data_spaces lds on lds.data_space_id = t.lob_data_space_id\n",
    "left join sys.indexes i on i.object_id = o.object_id and i.index_id in (0, 1)\n",
    "left join sys.data_spaces ds on ds.data_space_id = i.data_space_id\n",
    "left join sys.partitions p\n",
    "  on p.object_id = o.object_id and p.index_id = i.index_id and p.partition_number = 1\n",
    "left join sys.tables h on h.object_id = t.history_table_id\n",
    "left join sys.periods pe on pe.object_id = o.object_id\n",
    "left join sys.extended_properties ep\n",
    "  on ep.class = 1 and ep.major_id = o.object_id and ep.minor_id = 0 and ep.name = 'MS_Description'\n",
    "where o.object_id = ",
    object_id!()
);

/// Takes the schema and name of a table or view. Graph tables' internal
/// columns are left out.
pub const COLUMNS: &str = concat!(
    "select c.name, ty.name as type_name,\n",
    "  case when ty.is_user_defined = 1 then schema_name(ty.schema_id) else '' end as type_schema,\n",
    "  case when ty.is_user_defined = 1 then ''\n",
    "    when ty.name in ('varchar', 'char', 'varbinary', 'binary')\n",
    "      then case when c.max_length = -1 then 'max' else cast(c.max_length as varchar(10)) end\n",
    "    when ty.name in ('nvarchar', 'nchar')\n",
    "      then case when c.max_length = -1 then 'max' else cast(c.max_length / 2 as varchar(10)) end\n",
    "    else '' end as length,\n",
    "  case when ty.is_user_defined = 1 then ''\n",
    "    when ty.name in ('decimal', 'numeric') then cast(c.precision as varchar(10))\n",
    "    when ty.name in ('datetime2', 'time', 'datetimeoffset') then cast(c.scale as varchar(10))\n",
    "    else '' end as type_precision,\n",
    "  case when ty.is_user_defined = 0 and ty.name in ('decimal', 'numeric')\n",
    "    then cast(c.scale as varchar(10)) else '' end as type_scale,\n",
    "  case when c.is_nullable = 1 then '1' else '0' end as nullable,\n",
    "  coalesce(dc.definition, '') as default_definition, coalesce(dc.name, '') as default_name,\n",
    "  '' as identity_clause,\n",
    "  case when cc.column_id is null then ''\n",
    "    else 'AS ' + cc.definition + case when cc.is_persisted = 1 then ' PERSISTED' else '' end end\n",
    "    as computed,\n",
    "  case c.generated_always_type when 1 then 'GENERATED ALWAYS AS ROW START'\n",
    "    when 2 then 'GENERATED ALWAYS AS ROW END' else '' end\n",
    "    + case when c.generated_always_type in (1, 2) and c.is_hidden = 1 then ' HIDDEN' else '' end\n",
    "    as generated,\n",
    "  coalesce(cast(ep.value as nvarchar(4000)), '') as comment,\n",
    "  coalesce(schema_name(x.schema_id), '') as xml_schema, coalesce(x.name, '') as xml_collection,\n",
    "  case when c.is_xml_document = 1 then 'DOCUMENT' else 'CONTENT' end as xml_kind,\n",
    "  case when ic.column_id is null then '0' else '1' end as is_identity,\n",
    "  coalesce(cast(ic.seed_value as varchar(40)), '') as seed,\n",
    "  coalesce(cast(ic.increment_value as varchar(40)), '') as increment,\n",
    "  case when ic.is_not_for_replication = 1 then '1' else '0' end as not_for_replication,\n",
    "  case when c.is_rowguidcol = 1 then '1' else '0' end as is_rowguidcol,\n",
    "  case when c.collation_name <> convert(sysname, databasepropertyex(db_name(), 'Collation'))\n",
    "    then c.collation_name else '' end as collation,\n",
    // A rule bound to the column's type is not the column's own.
    "  coalesce(object_schema_name(nullif(c.rule_object_id, ty.rule_object_id)), '') as rule_schema,\n",
    "  coalesce(object_name(nullif(c.rule_object_id, ty.rule_object_id)), '') as rule_name,\n",
    // A bound default, not a default constraint and not the type's.
    "  case when dc.object_id is null and c.default_object_id not in (0, ty.default_object_id)\n",
    "    then object_schema_name(c.default_object_id) else '' end as default_schema,\n",
    "  case when dc.object_id is null and c.default_object_id not in (0, ty.default_object_id)\n",
    "    then object_name(c.default_object_id) else '' end as bound_default\n",
    "from sys.columns c\n",
    "join sys.types ty on ty.user_type_id = c.user_type_id\n",
    "left join sys.xml_schema_collections x\n",
    "  on c.xml_collection_id > 0 and x.xml_collection_id = c.xml_collection_id\n",
    "left join sys.default_constraints dc on dc.object_id = c.default_object_id\n",
    "left join sys.identity_columns ic on ic.object_id = c.object_id and ic.column_id = c.column_id\n",
    "left join sys.computed_columns cc on cc.object_id = c.object_id and cc.column_id = c.column_id\n",
    "left join sys.extended_properties ep on ep.class = 1 and ep.major_id = c.object_id\n",
    "  and ep.minor_id = c.column_id and ep.name = 'MS_Description'\n",
    "where c.object_id = ",
    object_id!(),
    " and c.graph_type is null\n",
    // Ledger tables get their ledger columns from the server.
    "  and c.generated_always_type not between 7 and 10\n",
    "order by c.column_id"
);

/// Primary keys, unique constraints, foreign keys and checks; defaults
/// belong to their columns. Takes the schema and table. Column lists are
/// separated by U+0001.
pub const CONSTRAINTS: &str = concat!(
    "with t as (select ",
    object_id!(),
    " as id)\n",
    "select k.name, k.type,\n",
    "  coalesce((select string_agg(c.name, char(1)) within group (order by ic.key_ordinal)\n",
    "    from sys.index_columns ic\n",
    "    join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "    where ic.object_id = k.parent_object_id and ic.index_id = k.unique_index_id\n",
    "    and ic.is_included_column = 0), '') as columns,\n",
    "  '' as ref_schema, '' as ref_table, '' as ref_columns, '' as check_clause,\n",
    "  coalesce(ds.name, '') as data_space, coalesce(cast(ep.value as nvarchar(4000)), '') as comment,\n",
    "  '' as on_delete, '' as on_update, i.type_desc as index_type,\n",
    "  coalesce('WITH (BUCKET_COUNT = ' + cast(hi.bucket_count as varchar(20)) + ')', '') as options,\n",
    "  coalesce(ds.type, '') as data_space_type,\n",
    "  coalesce((select c.name from sys.index_columns ic\n",
    "    join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "    where ic.object_id = i.object_id and ic.index_id = i.index_id and ic.partition_ordinal = 1), '')\n",
    "    as partition_column\n",
    "from sys.key_constraints k\n",
    "join t on k.parent_object_id = t.id\n",
    "join sys.indexes i on i.object_id = k.parent_object_id and i.index_id = k.unique_index_id\n",
    "left join sys.hash_indexes hi on hi.object_id = i.object_id and hi.index_id = i.index_id\n",
    "left join sys.data_spaces ds on ds.data_space_id = i.data_space_id\n",
    "left join sys.extended_properties ep\n",
    "  on ep.class = 1 and ep.major_id = k.object_id and ep.minor_id = 0 and ep.name = 'MS_Description'\n",
    "union all\n",
    "select f.name, 'F',\n",
    "  (select string_agg(c.name, char(1)) within group (order by fc.constraint_column_id)\n",
    "    from sys.foreign_key_columns fc\n",
    "    join sys.columns c on c.object_id = fc.parent_object_id and c.column_id = fc.parent_column_id\n",
    "    where fc.constraint_object_id = f.object_id),\n",
    "  schema_name(r.schema_id), r.name,\n",
    "  (select string_agg(c.name, char(1)) within group (order by fc.constraint_column_id)\n",
    "    from sys.foreign_key_columns fc\n",
    "    join sys.columns c on c.object_id = fc.referenced_object_id and c.column_id = fc.referenced_column_id\n",
    "    where fc.constraint_object_id = f.object_id),\n",
    "  '', '', coalesce(cast(ep.value as nvarchar(4000)), ''),\n",
    "  f.delete_referential_action_desc, f.update_referential_action_desc, '', '', '', ''\n",
    "from sys.foreign_keys f\n",
    "join t on f.parent_object_id = t.id\n",
    "join sys.objects r on r.object_id = f.referenced_object_id\n",
    "left join sys.extended_properties ep\n",
    "  on ep.class = 1 and ep.major_id = f.object_id and ep.minor_id = 0 and ep.name = 'MS_Description'\n",
    "union all\n",
    "select ck.name, 'C', coalesce(col_name(ck.parent_object_id, nullif(ck.parent_column_id, 0)), ''),\n",
    "  '', '', '', ck.definition, '', coalesce(cast(ep.value as nvarchar(4000)), ''),\n",
    "  '', '', '', '', '', ''\n",
    "from sys.check_constraints ck\n",
    "join t on ck.parent_object_id = t.id\n",
    "left join sys.extended_properties ep\n",
    "  on ep.class = 1 and ep.major_id = ck.object_id and ep.minor_id = 0 and ep.name = 'MS_Description'\n",
    "union all\n",
    "select ec.name, 'EC', '', '', '', '', '', '', coalesce(cast(ep.value as nvarchar(4000)), ''),\n",
    "  '', '', '',\n",
    "  'CONNECTION (' + (select string_agg(schema_name(f.schema_id) collate database_default\n",
    "      + '.' + f.name collate database_default + ' TO '\n",
    "      + schema_name(o.schema_id) collate database_default + '.' + o.name collate database_default,\n",
    "      ', ') within group (order by cl.clause_number)\n",
    "    from sys.edge_constraint_clauses cl\n",
    "    join sys.objects f on f.object_id = cl.from_object_id\n",
    "    join sys.objects o on o.object_id = cl.to_object_id\n",
    "    where cl.object_id = ec.object_id)\n",
    "  + ') ON DELETE ' + replace(ec.delete_referential_action_desc collate database_default, '_', ' '),\n",
    "  '', ''\n",
    "from sys.edge_constraints ec\n",
    "join t on ec.parent_object_id = t.id\n",
    "left join sys.extended_properties ep\n",
    "  on ep.class = 1 and ep.major_id = ec.object_id and ep.minor_id = 0 and ep.name = 'MS_Description'\n",
    "order by 1"
);

/// What is granted on the whole table or view: (grantee, permission,
/// grantable). DENY is left out. Takes the schema and name.
pub const GRANTS: &str = concat!(
    "select pr.name, pe.permission_name, case when pe.state = 'W' then '1' else '0' end\n",
    "from sys.database_permissions pe\n",
    "join sys.database_principals pr on pr.principal_id = pe.grantee_principal_id\n",
    "where pe.class = 1 and pe.major_id = ",
    object_id!(),
    "\n  and pe.minor_id = 0 and pe.state in ('G', 'W')\n",
    "order by 1, 2"
);

/// What is granted on columns: (column, grantee, permission, grantable).
/// Takes the schema and name.
pub const COLUMN_PRIVILEGES: &str = concat!(
    "select c.name, pr.name, pe.permission_name, case when pe.state = 'W' then '1' else '0' end\n",
    "from sys.database_permissions pe\n",
    "join sys.database_principals pr on pr.principal_id = pe.grantee_principal_id\n",
    "join sys.columns c on c.object_id = pe.major_id and c.column_id = pe.minor_id\n",
    "where pe.class = 1 and pe.major_id = ",
    object_id!(),
    "\n  and pe.minor_id > 0 and pe.state in ('G', 'W')\n",
    "order by c.column_id, 2, 3"
);

/// The indexes of a table or view, or the one named. Takes the schema,
/// table and index name; an empty name lists them all.
pub const INDEXES: &str = concat!(
    "with p as (select ",
    object_id!(),
    " as id, cast(? as sysname) as index_name)\n",
    "select i.name, cast(i.type as varchar(3)) as type_code, i.type_desc,\n",
    "  case when i.is_unique = 1 then '1' else '0' end as is_unique,\n",
    "  case when i.is_primary_key = 1 then 'PK' when i.is_unique_constraint = 1 then 'UQ' else '' end\n",
    "    as constraint_type,\n",
    "  coalesce(i.filter_definition, '') as filter_definition,\n",
    "  coalesce(ds.name, '') as data_space, coalesce(ds.type, '') as data_space_type,\n",
    "  coalesce((select c.name from sys.index_columns ic\n",
    "    join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "    where ic.object_id = i.object_id and ic.index_id = i.index_id and ic.partition_ordinal = 1), '')\n",
    "    as partition_column,\n",
    "  case when xi.xml_index_type = 0 then 'PRIMARY' else coalesce(xi.secondary_type_desc, '') end\n",
    "    as xml_kind,\n",
    "  coalesce(px.name, '') as xml_parent,\n",
    "  coalesce(si.tessellation_scheme, '') as tessellation,\n",
    "  coalesce(cast(hi.bucket_count as varchar(20)), '') as buckets,\n",
    "  coalesce(cast(ep.value as nvarchar(4000)), '') as comment,\n",
    "  cast(objectproperty(i.object_id, 'TableIsMemoryOptimized') as varchar(1)) as memory_optimized,\n",
    "  case when pa.data_compression in (1, 2, 4) then pa.data_compression_desc else '' end\n",
    "    as compression\n",
    "from sys.indexes i\n",
    "join p on i.object_id = p.id\n",
    "left join sys.partitions pa\n",
    "  on pa.object_id = i.object_id and pa.index_id = i.index_id and pa.partition_number = 1\n",
    "left join sys.data_spaces ds on ds.data_space_id = i.data_space_id\n",
    "left join sys.xml_indexes xi on xi.object_id = i.object_id and xi.index_id = i.index_id\n",
    "left join sys.indexes px on px.object_id = i.object_id and px.index_id = xi.using_xml_index_id\n",
    "left join sys.spatial_indexes si on si.object_id = i.object_id and si.index_id = i.index_id\n",
    "left join sys.hash_indexes hi on hi.object_id = i.object_id and hi.index_id = i.index_id\n",
    "left join sys.extended_properties ep on ep.class = 7 and ep.major_id = i.object_id\n",
    "  and ep.minor_id = i.index_id and ep.name = 'MS_Description'\n",
    "where i.type > 0 and i.is_hypothetical = 0 and (p.index_name = '' or i.name = p.index_name)\n",
    // A graph table's own index is on columns CREATE TABLE cannot name.
    "  and (p.index_name <> '' or not exists (select 1 from sys.index_columns ic\n",
    "    join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "    where ic.object_id = i.object_id and ic.index_id = i.index_id and c.graph_type is not null))\n",
    "order by i.index_id"
);

/// The columns of [`INDEXES`]: (index, column, descending, included).
/// Takes the same parameters.
pub const INDEX_KEYS: &str = concat!(
    "with p as (select ",
    object_id!(),
    " as id, cast(? as sysname) as index_name)\n",
    "select i.name, c.name, case when ic.is_descending_key = 1 then '1' else '0' end,\n",
    "  case when ic.is_included_column = 1 then '1' else '0' end\n",
    "from sys.indexes i\n",
    "join p on i.object_id = p.id\n",
    "join sys.index_columns ic on ic.object_id = i.object_id and ic.index_id = i.index_id\n",
    "join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id\n",
    "where i.type > 0 and i.is_hypothetical = 0 and (p.index_name = '' or i.name = p.index_name)\n",
    "  and (ic.key_ordinal > 0 or ic.is_included_column = 1 or i.type in (3, 4))\n",
    "order by i.index_id, case when ic.key_ordinal = 0 then 1000 + ic.index_column_id\n",
    "  else ic.key_ordinal end"
);

/// The CREATE TRIGGER statements of a table or view's triggers, with each
/// trigger's schema and name. Takes the schema and name.
pub const TRIGGERS: &str = concat!(
    "select m.definition, schema_name(o.schema_id), o.name from sys.triggers tr\n",
    "join sys.objects o on o.object_id = tr.object_id\n",
    "join sys.sql_modules m on m.object_id = tr.object_id\n",
    "where tr.parent_id = ",
    object_id!(),
    "\norder by tr.name"
);

/// One row: the CREATE statement of a view, routine or trigger, as written.
/// Takes the schema and name.
/// The system's modules too.
pub const DEFINITION: &str = concat!(
    "select m.definition from sys.all_sql_modules m\n",
    "where m.object_id = ",
    object_id!()
);

/// (column, name, value) of a table's or view's extended properties on its
/// columns but their descriptions. Takes the schema and name.
pub const EXTENDED_PROPERTIES: &str = concat!(
    "select c.name, ep.name, coalesce(cast(ep.value as nvarchar(4000)), '')\n",
    "from sys.extended_properties ep\n",
    "join sys.columns c on c.object_id = ep.major_id and c.column_id = ep.minor_id\n",
    "where ep.class = 1 and ep.minor_id > 0 and ep.name <> 'MS_Description'\n",
    "  and ep.major_id = ",
    object_id!(),
    "\norder by c.column_id, ep.name"
);

/// (name, value) of a table's or view's own extended properties but its
/// description. Takes the schema and name.
pub const OBJECT_PROPERTIES: &str = concat!(
    "select ep.name, coalesce(cast(ep.value as nvarchar(4000)), '')\n",
    "from sys.extended_properties ep\n",
    "where ep.class = 1 and ep.minor_id = 0 and ep.name <> 'MS_Description'\n",
    "  and ep.major_id = ",
    object_id!(),
    "\norder by ep.name"
);

/// Gives the columns their extended properties, from the rows of
/// [`EXTENDED_PROPERTIES`].
pub fn add_extended_properties(def: &mut TableDef, rows: &[Row]) {
    for row in rows {
        if let Some(column) = def.columns.iter_mut().find(|c| c.name == text(row, 0)) {
            column
                .extended_properties
                .push((text(row, 1), text(row, 2)));
        }
    }
}

/// Builds the definition from the rows of TABLE, COLUMNS, CONSTRAINTS and
/// GRANTS.
pub fn table_def(
    schema: &str,
    name: &str,
    table: &[Row],
    columns: &[Row],
    constraints: &[Row],
    grants: &[Row],
) -> TableDef {
    let field = |ix| table.first().map(|row| text(row, ix)).unwrap_or_default();
    let mut options = Vec::new();
    if !field(5).is_empty() {
        options.push(format!("MEMORY_OPTIMIZED = ON, DURABILITY = {}", field(5)));
    }
    if !field(7).is_empty() {
        options.push(format!(
            "SYSTEM_VERSIONING = ON (HISTORY_TABLE = {})",
            ddl::qualified(&field(6), &field(7), Quote::Needed)
        ));
    }
    if !field(8).is_empty() {
        options.push(format!("DATA_COMPRESSION = {}", field(8)));
    }
    if !field(13).is_empty() {
        options.push(field(13));
    }
    let elements = if field(9).is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "PERIOD FOR SYSTEM_TIME ({}, {})",
            ddl::ident(&field(9)),
            ddl::ident(&field(10))
        )]
    };
    TableDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        columns: columns.iter().map(column_def).collect(),
        constraints: constraints.iter().map(constraint_def).collect(),
        owner: field(0),
        tablespace: data_space(&field(1), &field(2), &field(3)),
        storage_parameters: options.join(", "),
        temporary: false,
        comment: field(4),
        grants: grant_list(grants, &TABLE_PRIVILEGES),
        elements,
        suffix: field(11),
        lob_tablespace: field(12),
        dependents: Vec::new(),
        options: Default::default(),
    }
}

/// A filegroup's name, or a partition scheme with its column.
fn data_space(name: &str, kind: &str, column: &str) -> String {
    if kind.trim() == "PS" && !column.is_empty() {
        format!("{}({})", ddl::ident(name), ddl::ident(column))
    } else {
        name.to_owned()
    }
}

/// Alias types are named with their schema, which unqualified type names
/// do not resolve to. A typed xml column has its schema collection as its
/// length: "DOCUMENT hydro.station_equipment".
fn column_def(row: &Row) -> ColumnDef {
    let clause = [9, 10, 11]
        .into_iter()
        .map(|ix| text(row, ix))
        .find(|clause| !clause.is_empty());
    let data_type = match text(row, 2) {
        schema if schema.is_empty() => text(row, 1),
        schema => format!("{}.{}", ddl::ident(&schema), ddl::ident(&text(row, 1))),
    };
    let length = match text(row, 14) {
        collection if collection.is_empty() => text(row, 3),
        collection => format!(
            "{} {}",
            text(row, 15),
            ddl::qualified(&text(row, 13), &collection, Quote::Needed)
        ),
    };
    ColumnDef {
        original: Some(text(row, 0)),
        name: text(row, 0),
        data_type,
        length,
        precision: text(row, 4),
        scale: text(row, 5),
        nullable: text(row, 6) == "1",
        default: clause.unwrap_or_else(|| unwrap_parens(&text(row, 7)).to_owned()),
        default_name: text(row, 8),
        comment: text(row, 12),
        identity: (text(row, 16) == "1").then(|| Identity {
            seed: text(row, 17),
            increment: text(row, 18),
            not_for_replication: text(row, 19) == "1",
        }),
        row_guid: text(row, 20) == "1",
        collation: text(row, 21),
        rule: match text(row, 23) {
            rule if rule.is_empty() => rule,
            rule => ddl::qualified(&text(row, 22), &rule, Quote::Needed),
        },
        bound_default: match text(row, 25) {
            default if default.is_empty() => default,
            default => ddl::qualified(&text(row, 24), &default, Quote::Needed),
        },
        ..Default::default()
    }
}

fn constraint_def(row: &Row) -> ConstraintDef {
    let list = |ix| -> Vec<String> {
        let text = text(row, ix);
        if text.is_empty() {
            Vec::new()
        } else {
            text.split('\u{1}').map(str::to_owned).collect()
        }
    };
    let action = |ix| match text(row, ix).as_str() {
        "CASCADE" => "CASCADE".to_owned(),
        "SET_NULL" => "SET NULL".to_owned(),
        "SET_DEFAULT" => "SET DEFAULT".to_owned(),
        _ => String::new(),
    };
    let kind = match text(row, 1).trim() {
        "PK" => ConstraintKind::PrimaryKey,
        "UQ" => ConstraintKind::Unique,
        "F" => ConstraintKind::ForeignKey,
        "EC" => ConstraintKind::Connection,
        _ => ConstraintKind::Check,
    };
    ConstraintDef {
        original: Some(text(row, 0)),
        name: text(row, 0),
        kind,
        columns: list(2),
        ref_schema: text(row, 3),
        ref_table: text(row, 4),
        ref_columns: list(5),
        check: unwrap_parens(&text(row, 6)).to_owned(),
        tablespace: data_space(&text(row, 7), &text(row, 13), &text(row, 14)),
        comment: text(row, 8),
        on_delete: action(9),
        on_update: action(10),
        index_type: text(row, 11),
        definition: text(row, 12),
        ..Default::default()
    }
}

/// An index of a table or view, and the constraint it serves, if any.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Index {
    pub def: IndexDef,
    /// "PK" or "UQ" for the index of a constraint; else empty.
    pub constraint: String,
    /// Its table's indexes are added with ALTER TABLE.
    pub memory_optimized: bool,
    /// ROW, PAGE or COLUMNSTORE_ARCHIVE; empty for none.
    pub compression: String,
}

/// Builds the indexes from the rows of INDEXES and INDEX_KEYS. `method`
/// is the kind of index, as CREATE writes it: "CLUSTERED", "NONCLUSTERED
/// COLUMNSTORE", "XML", "SPATIAL", "NONCLUSTERED HASH", …; `definition`
/// what follows the column list of XML, spatial and hash indexes.
pub fn indexes(schema: &str, table: &str, indexes: &[Row], keys: &[Row]) -> Vec<Index> {
    indexes
        .iter()
        .map(|row| {
            let name = text(row, 0);
            let type_code = text(row, 1);
            let columnstore = matches!(type_code.as_str(), "5" | "6");
            let mut columns = Vec::new();
            let mut include = Vec::new();
            for key in keys.iter().filter(|key| text(key, 0) == name) {
                if text(key, 3) == "1" && !columnstore {
                    include.push(text(key, 1));
                } else {
                    columns.push(IndexColumn {
                        name: text(key, 1),
                        expression: false,
                        descending: text(key, 2) == "1",
                    });
                }
            }
            let (method, definition) = match type_code.as_str() {
                "3" if text(row, 9) == "PRIMARY" => ("PRIMARY XML".to_owned(), String::new()),
                "3" => (
                    "XML".to_owned(),
                    format!(
                        "USING XML INDEX {} FOR {}",
                        ddl::ident(&text(row, 10)),
                        text(row, 9)
                    ),
                ),
                "4" => (
                    "SPATIAL".to_owned(),
                    format!("USING {}", text(row, 11)).trim_end().to_owned(),
                ),
                "7" => (
                    "NONCLUSTERED HASH".to_owned(),
                    format!("WITH (BUCKET_COUNT = {})", text(row, 12)),
                ),
                _ => (text(row, 2), String::new()),
            };
            Index {
                def: IndexDef {
                    schema: schema.to_owned(),
                    name,
                    table: table.to_owned(),
                    unique: text(row, 3) == "1",
                    method,
                    columns,
                    include,
                    tablespace: data_space(&text(row, 6), &text(row, 7), &text(row, 8)),
                    predicate: unwrap_parens(&text(row, 5)).to_owned(),
                    comment: text(row, 13),
                    definition,
                    opclasses: Vec::new(),
                    options: Default::default(),
                },
                constraint: text(row, 4),
                memory_optimized: text(row, 14) == "1",
                compression: text(row, 15),
            }
        })
        .collect()
}
