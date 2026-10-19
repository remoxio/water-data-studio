//! Reading MySQL and MariaDB tables, views and indexes into the shared
//! models. Lists of names are separated by U+0001.

use crate::index::{IndexColumn, IndexDef};
use crate::table::{
    ColumnDef, ConstraintDef, ConstraintKind, Privilege, TableDef, grant_list, unwrap_parens,
};
use crate::tree::text;
use crate::{Quote, Row};

use super::ddl;

pub const TABLE_PRIVILEGES: [Privilege; 12] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::References,
    Privilege::Index,
    Privilege::Alter,
    Privilege::Create,
    Privilege::Drop,
    Privilege::Trigger,
    Privilege::CreateView,
    Privilege::ShowView,
];

/// MariaDB adds DELETE HISTORY for system-versioned tables.
pub const MARIADB_TABLE_PRIVILEGES: [Privilege; 13] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::References,
    Privilege::Index,
    Privilege::Alter,
    Privilege::Create,
    Privilege::Drop,
    Privilege::Trigger,
    Privilege::CreateView,
    Privilege::ShowView,
    Privilege::DeleteHistory,
];

pub const VIEW_PRIVILEGES: [Privilege; 7] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::Create,
    Privilege::Drop,
    Privilege::ShowView,
];

pub const COLUMN_PRIVILEGES: [Privilege; 4] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::References,
];

/// One row, none for no such table. Takes the database and name.
pub const MYSQL_TABLE: &str = "\
select t.engine, t.table_collation, t.table_comment, t.create_options,
  coalesce((select ts.name from information_schema.innodb_tables it
    join information_schema.innodb_tablespaces ts on ts.space = it.space
    where it.name = concat(t.table_schema, '/', t.table_name) and ts.space_type = 'General'), '')
    as tablespace_name,
  t.table_type, '' as period
from information_schema.tables t
where t.table_schema = ? and t.table_name = ?";

pub const MARIADB_TABLE: &str = "\
select t.engine, t.table_collation, t.table_comment, t.create_options, '' as tablespace_name,
  t.table_type,
  coalesce((select concat(p.period, '\u{1}', p.start_column_name, '\u{1}', p.end_column_name)
    from information_schema.periods p
    where p.table_schema = t.table_schema and p.table_name = t.table_name
    and p.period <> 'SYSTEM_TIME'), '') as period
from information_schema.tables t
where t.table_schema = ? and t.table_name = ?";

/// Takes the database and name of a table or view.
macro_rules! columns {
    ($srid:literal) => {
        concat!(
            "select c.column_name, c.data_type, c.column_type, c.is_nullable,\n",
            "  c.column_default, c.extra, coalesce(c.generation_expression, '') as generation_expression,\n",
            "  coalesce(c.collation_name, '') as collation_name, c.column_comment,\n",
            "  ",
            $srid,
            " as srid,\n",
            "  case when c.column_default is null then '0' else '1' end as has_default\n",
            "from information_schema.columns c\n",
            "where c.table_schema = ? and c.table_name = ?\n",
            "order by c.ordinal_position"
        )
    };
}

pub const MYSQL_COLUMNS: &str = columns!("coalesce(cast(c.srs_id as char), '')");
pub const MARIADB_COLUMNS: &str = columns!(
    "coalesce((select cast(g.srid as char) from information_schema.geometry_columns g\n    where g.g_table_schema = c.table_schema and g.g_table_name = c.table_name\n    and g.g_geometry_column = c.column_name and g.srid <> 0), '')"
);

/// Primary key first. Takes the database and table.
macro_rules! constraints {
    ($enforced:literal, $check_table:literal) => {
        concat!(
            "select tc.constraint_name, tc.constraint_type,\n",
            "  coalesce((select group_concat(k.column_name order by k.ordinal_position separator '\u{1}')\n",
            "    from information_schema.key_column_usage k\n",
            "    where k.constraint_schema = tc.constraint_schema and k.table_name = tc.table_name\n",
            "    and k.constraint_name = tc.constraint_name), '') as key_columns,\n",
            "  coalesce(rc.unique_constraint_schema, '') as ref_schema,\n",
            "  coalesce(rc.referenced_table_name, '') as ref_table,\n",
            "  coalesce((select group_concat(k.referenced_column_name order by k.ordinal_position separator '\u{1}')\n",
            "    from information_schema.key_column_usage k\n",
            "    where k.constraint_schema = tc.constraint_schema and k.table_name = tc.table_name\n",
            "    and k.constraint_name = tc.constraint_name and k.referenced_column_name is not null), '')\n",
            "    as ref_columns,\n",
            "  coalesce(cc.check_clause, '') as check_clause,\n",
            "  coalesce(rc.delete_rule, '') as delete_rule, coalesce(rc.update_rule, '') as update_rule,\n",
            "  ",
            $enforced,
            " as enforced\n",
            "from information_schema.table_constraints tc\n",
            "left join information_schema.referential_constraints rc\n",
            "  on tc.constraint_type = 'FOREIGN KEY' and rc.constraint_schema = tc.constraint_schema\n",
            "  and rc.table_name = tc.table_name and rc.constraint_name = tc.constraint_name\n",
            "left join information_schema.check_constraints cc\n",
            "  on tc.constraint_type = 'CHECK' and cc.constraint_schema = tc.constraint_schema\n",
            "  and cc.constraint_name = tc.constraint_name",
            $check_table,
            "\n",
            "where tc.table_schema = ? and tc.table_name = ?\n",
            "order by tc.constraint_type <> 'PRIMARY KEY', tc.constraint_name"
        )
    };
}

pub const MYSQL_CONSTRAINTS: &str = constraints!("tc.enforced", "");
/// MariaDB names checks per table.
pub const MARIADB_CONSTRAINTS: &str = constraints!("'YES'", " and cc.table_name = tc.table_name");

/// An account as `user@host`, a MariaDB role by its name.
macro_rules! grantee {
    ($column:literal) => {
        concat!("trim(trailing '@' from replace(", $column, ", '''', ''))")
    };
}

/// (grantee, privilege, grantable). Takes the database and name.
pub const GRANTS: &str = concat!(
    "select ",
    grantee!("grantee"),
    " as grantee, privilege_type,\n",
    "  case when is_grantable = 'YES' then '1' else '0' end as grantable\n",
    "from information_schema.table_privileges\n",
    "where table_schema = ? and table_name = ?\n",
    "order by 1, 2"
);

/// MariaDB's information schema lists what roles inherit as granted, so
/// its grants come from the grant tables: (grantee, privileges as a set).
pub const MARIADB_GRANTS: &str = "\
select case when host = '' then user else concat(user, '@', host) end as grantee, table_priv
from mysql.tables_priv
where db = ? and table_name = ? and table_priv <> ''
order by 1";

/// (column, grantee, privileges as a set, grantable).
pub const MARIADB_COLUMN_GRANTS: &str = "\
select p.column_name, case when p.host = '' then p.user else concat(p.user, '@', p.host) end,
  p.column_priv,
  case when exists (select 1 from mysql.tables_priv t where t.host = p.host and t.db = p.db
    and t.user = p.user and t.table_name = p.table_name and find_in_set('Grant', t.table_priv) > 0)
  then '1' else '0' end
from mysql.columns_priv p
join information_schema.columns c on c.table_schema = p.db and c.table_name = p.table_name
  and c.column_name = p.column_name
where p.db = ? and p.table_name = ?
order by c.ordinal_position, 2";

/// MariaDB's privilege sets, `Select,Grant`, as one row per privilege with
/// whether it is grantable. `set` is the column of the set.
pub fn privilege_rows(rows: &[Row], set: usize) -> Vec<Row> {
    let mut out = Vec::new();
    for row in rows {
        let privileges = text(row, set);
        let mut grantable = privileges.split(',').any(|p| p == "Grant");
        if let Some(cell) = row.get(set + 1) {
            grantable |= cell.as_deref() == Some("1");
        }
        for privilege in privileges
            .split(',')
            .filter(|p| !p.is_empty() && *p != "Grant")
        {
            let keyword = match privilege {
                "Delete versioning rows" => "DELETE HISTORY".to_owned(),
                other => other.to_uppercase(),
            };
            let mut expanded: Row = row[..set].to_vec();
            expanded.push(Some(keyword));
            expanded.push(Some(if grantable { "1" } else { "0" }.to_owned()));
            out.push(expanded);
        }
    }
    out
}

/// (column, grantee, privilege, grantable). Takes the database and name.
pub const COLUMN_GRANTS: &str = concat!(
    "select p.column_name, ",
    grantee!("p.grantee"),
    " as grantee, p.privilege_type,\n",
    "  case when p.is_grantable = 'YES' then '1' else '0' end as grantable\n",
    "from information_schema.column_privileges p\n",
    "join information_schema.columns c on c.table_schema = p.table_schema\n",
    "  and c.table_name = p.table_name and c.column_name = p.column_name\n",
    "where p.table_schema = ? and p.table_name = ?\n",
    "order by c.ordinal_position, 2, 3"
);

/// The partitions of a table, subpartitions apart. Takes the database and
/// name.
pub const PARTITIONS: &str = "\
select partition_name, partition_method, coalesce(partition_expression, '') as expression,
  coalesce(partition_description, '') as description,
  coalesce(subpartition_method, '') as subpartition_method,
  coalesce(subpartition_expression, '') as subpartition_expression,
  coalesce(subpartition_name, '') as subpartition_name
from information_schema.partitions
where table_schema = ? and table_name = ? and partition_name is not null
order by partition_ordinal_position, subpartition_ordinal_position";

/// Key parts of a table's indexes, or of the one named: (index, unique,
/// type, column, expression, collation, prefix, comment, visibility,
/// constraint type, period). Takes the database, table and index name; an
/// empty name lists them all.
macro_rules! indexes {
    ($expression:literal, $visibility:literal, $period:literal) => {
        concat!(
            "select st.index_name, case when st.non_unique = 0 then '1' else '0' end as is_unique,\n",
            "  st.index_type, coalesce(st.column_name, '') as column_name,\n",
            "  ",
            $expression,
            " as expression, coalesce(st.collation, '') as key_order,\n",
            "  coalesce(cast(st.sub_part as char), '') as sub_part, st.index_comment,\n",
            "  ",
            $visibility,
            " as visibility,\n",
            "  coalesce((select tc.constraint_type from information_schema.table_constraints tc\n",
            "    where tc.table_schema = st.table_schema and tc.table_name = st.table_name\n",
            "    and tc.constraint_name = st.index_name\n",
            "    and tc.constraint_type in ('PRIMARY KEY', 'UNIQUE')), '') as constraint_type,\n",
            "  ",
            $period,
            " as period\n",
            "from information_schema.statistics st\n",
            "join (select ? as s, ? as t, ? as i) p on st.table_schema = p.s and st.table_name = p.t\n",
            "where p.i = '' or st.index_name = p.i\n",
            "order by st.index_name <> 'PRIMARY', st.index_name, st.seq_in_index"
        )
    };
}

pub const MYSQL_INDEXES: &str = indexes!(
    "coalesce(st.expression, '')",
    "case when st.is_visible = 'NO' then 'INVISIBLE' else '' end",
    "''"
);

pub const MARIADB_INDEXES: &str = indexes!(
    "''",
    "case when st.ignored = 'YES' then 'IGNORED' else '' end",
    "coalesce((select concat(kp.period_name, '\u{1}', pe.start_column_name, '\u{1}', pe.end_column_name)\n    from information_schema.key_period_usage kp\n    join information_schema.periods pe on pe.table_schema = kp.table_schema\n      and pe.table_name = kp.table_name and pe.period = kp.period_name\n    where kp.table_schema = st.table_schema and kp.table_name = st.table_name\n    and kp.constraint_name = st.index_name), '')"
);

/// (name, timing, event, statement) of a table's triggers, in the order
/// they fire. Takes the database and table.
pub const TRIGGERS: &str = "\
select trigger_name, action_timing, event_manipulation, action_statement
from information_schema.triggers
where event_object_schema = ? and event_object_table = ?
order by action_timing, event_manipulation, action_order";

/// One row: (query, check option, security). Takes the database and name.
pub const VIEW: &str = "\
select view_definition, check_option, security_type
from information_schema.views
where table_schema = ? and table_name = ?";

/// Builds the definition from the rows of the TABLE, COLUMNS, CONSTRAINTS,
/// GRANTS and PARTITIONS reads.
pub fn table_def(maria: bool, schema: &str, name: &str, rows: [&[Row]; 5]) -> TableDef {
    let [table, columns, constraints, grants, partitions] = rows;
    let field = |ix| table.first().map(|row| text(row, ix)).unwrap_or_default();
    let collation = field(1);
    let period = field(6);
    let period: Vec<&str> = period.split('\u{1}').collect();
    let elements = match period[..] {
        [name, start, end] => vec![format!(
            "PERIOD FOR {} ({}, {})",
            ddl::ident(name),
            ddl::ident(start),
            ddl::ident(end)
        )],
        _ => Vec::new(),
    };
    let mut options = Vec::new();
    if !field(0).is_empty() {
        options.push(format!("ENGINE={}", field(0)));
    }
    if !collation.is_empty() {
        options.push(format!(
            "DEFAULT CHARSET={} COLLATE={collation}",
            charset(&collation)
        ));
    }
    for option in field(3).split_whitespace() {
        if option == "partitioned" {
            continue;
        }
        options.push(match option.split_once('=') {
            Some((key, value)) => format!("{}={value}", key.trim_matches('`').to_uppercase()),
            None => option.to_uppercase(),
        });
    }
    if field(5) == "SYSTEM VERSIONED" {
        options.push("WITH SYSTEM VERSIONING".into());
    }
    let comment = if field(5) == "VIEW" {
        String::new()
    } else {
        field(2)
    };
    let known: &[Privilege] = if maria {
        &MARIADB_TABLE_PRIVILEGES
    } else {
        &TABLE_PRIVILEGES
    };
    let columns: Vec<ColumnDef> = columns
        .iter()
        .map(|row| column_def(maria, &collation, row))
        .collect();
    let mut constraints: Vec<ConstraintDef> = constraints
        .iter()
        .map(|row| constraint_def(maria, row))
        // The check a MariaDB period adds is named after it.
        .filter(|c| !(c.kind == ConstraintKind::Check && period.first() == Some(&c.name.as_str())))
        .collect();
    // MariaDB keys of system-versioned tables list the hidden row_end.
    if !columns.is_empty() {
        for c in &mut constraints {
            c.columns
                .retain(|k| columns.iter().any(|column| column.name == *k));
        }
    }
    TableDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        columns,
        constraints,
        tablespace: field(4),
        storage_parameters: options.join(" "),
        comment,
        grants: if maria {
            grant_list(&privilege_rows(grants, 1), known)
        } else {
            grant_list(grants, known)
        },
        elements,
        suffix: partition_clause(partitions),
        ..Default::default()
    }
}

/// A collation's character set: the part before its first underscore.
pub fn charset(collation: &str) -> &str {
    collation.split('_').next().unwrap_or(collation)
}

fn column_def(maria: bool, table_collation: &str, row: &Row) -> ColumnDef {
    let (mut data_type, length, precision, scale) = split_type(&text(row, 1), &text(row, 2));
    let collation = text(row, 7);
    if !collation.is_empty() && collation != table_collation {
        if charset(&collation) == charset(table_collation) {
            data_type.push_str(&format!(" COLLATE {collation}"));
        } else {
            data_type.push_str(&format!(
                " CHARACTER SET {} COLLATE {collation}",
                charset(&collation)
            ));
        }
    }
    let extra = text(row, 5);
    let lower = extra.to_lowercase();
    let generation = text(row, 6);
    let default = if lower.contains("generated") && !generation.is_empty() {
        let kind = if lower.contains("stored") {
            "STORED"
        } else {
            "VIRTUAL"
        };
        format!(
            "GENERATED ALWAYS AS ({}) {kind}",
            unwrap_parens(&unescape(maria, &generation))
        )
    } else if lower.contains("auto_increment") {
        "AUTO_INCREMENT".to_owned()
    } else if text(row, 10) == "1" {
        default_sql(maria, &text(row, 1), &text(row, 4), &lower)
    } else {
        String::new()
    };
    let mut options = Vec::new();
    if let Some(at) = lower.find("on update ") {
        let value = extra[at + "on update ".len()..]
            .split(',')
            .next()
            .unwrap_or_default();
        options.push(format!("ON UPDATE {}", value.trim()));
    }
    if lower.contains("invisible") {
        options.push("INVISIBLE".to_owned());
    }
    // MariaDB wants the SRID right after the type.
    match text(row, 9) {
        srid if srid.is_empty() => {}
        srid if maria => data_type.push_str(&format!(" REF_SYSTEM_ID={srid}")),
        srid => data_type.push_str(&format!(" SRID {srid}")),
    }
    ColumnDef {
        original: Some(text(row, 0)),
        name: text(row, 0),
        data_type,
        length,
        precision,
        scale,
        nullable: text(row, 3) == "YES",
        default,
        options: options.join(" "),
        comment: text(row, 8),
        ..Default::default()
    }
}

/// A column's type as (type with its modifiers, length, precision,
/// scale): `decimal(7,1) unsigned` is ("decimal unsigned", "", "7", "1").
/// ENUM and SET keep their values; integer display widths are dropped
/// except `tinyint(1)`'s, which reads as boolean.
pub fn split_type(data_type: &str, column_type: &str) -> (String, String, String, String) {
    let base = data_type.to_lowercase();
    let rest = match column_type.get(..base.len()) {
        Some(head)
            if head.eq_ignore_ascii_case(&base) && !matches!(base.as_str(), "enum" | "set") =>
        {
            &column_type[base.len()..]
        }
        _ => {
            return (
                column_type.to_owned(),
                String::new(),
                String::new(),
                String::new(),
            );
        }
    };
    let (args, modifiers) = match rest.strip_prefix('(').and_then(|r| r.split_once(')')) {
        Some((args, modifiers)) => (args, modifiers.trim()),
        None => ("", rest.trim()),
    };
    let data_type = if modifiers.is_empty() {
        base.clone()
    } else {
        format!("{base} {modifiers}")
    };
    let (mut length, mut precision, mut scale) = (String::new(), String::new(), String::new());
    match base.as_str() {
        "char" | "varchar" | "binary" | "varbinary" | "bit" | "vector" => length = args.into(),
        "tinyint" if args == "1" => length = args.into(),
        "decimal" | "numeric" | "float" | "double" | "real" => {
            let (p, s) = args.split_once(',').unwrap_or((args, ""));
            precision = p.trim().into();
            scale = s.trim().into();
        }
        "datetime" | "timestamp" | "time" if args != "0" => precision = args.into(),
        _ => {}
    }
    (data_type, length, precision, scale)
}

const NUMERIC: [&str; 13] = [
    "tinyint",
    "smallint",
    "mediumint",
    "int",
    "integer",
    "bigint",
    "decimal",
    "numeric",
    "float",
    "double",
    "real",
    "bit",
    "year",
];

/// The DEFAULT of a column as SQL. MySQL lists literals unquoted and marks
/// expressions DEFAULT_GENERATED; MariaDB lists SQL, `NULL` for none.
fn default_sql(maria: bool, data_type: &str, default: &str, extra: &str) -> String {
    let expression = |expr: &str| {
        let upper = expr.to_uppercase();
        if ["CURRENT_TIMESTAMP", "NOW(", "LOCALTIME"]
            .iter()
            .any(|f| upper.starts_with(f))
        {
            expr.to_owned()
        } else {
            format!("({expr})")
        }
    };
    if maria {
        let literal = default.starts_with('\'')
            || default.parse::<f64>().is_ok()
            || default.starts_with("b'")
            || default.starts_with("0x");
        return match default {
            "NULL" => String::new(),
            _ if literal => default.to_owned(),
            _ => expression(default),
        };
    }
    if extra.contains("default_generated") {
        expression(&unescape(maria, default))
    } else if NUMERIC.contains(&data_type.to_lowercase().as_str()) || default.starts_with("b'") {
        default.to_owned()
    } else {
        literal(default)
    }
}

/// MySQL lists expressions with their quotes escaped: `\'ARRAY\'`.
fn unescape(maria: bool, expression: &str) -> String {
    if maria {
        expression.to_owned()
    } else {
        expression.replace("\\'", "'")
    }
}

/// A string literal; backslashes are escapes in MySQL strings.
pub fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "''"))
}

fn constraint_def(maria: bool, row: &Row) -> ConstraintDef {
    let list = |ix| -> Vec<String> {
        let text = text(row, ix);
        if text.is_empty() {
            Vec::new()
        } else {
            text.split('\u{1}').map(str::to_owned).collect()
        }
    };
    // MariaDB lists a rule left out as RESTRICT, and RESTRICT as NO ACTION;
    // InnoDB runs them alike.
    let action = |ix| match text(row, ix).as_str() {
        "NO ACTION" => String::new(),
        "RESTRICT" if maria => String::new(),
        action => action.to_owned(),
    };
    let kind = match text(row, 1).as_str() {
        "PRIMARY KEY" => ConstraintKind::PrimaryKey,
        "UNIQUE" => ConstraintKind::Unique,
        "FOREIGN KEY" => ConstraintKind::ForeignKey,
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
        check: unwrap_parens(&unescape(maria, &text(row, 6))).to_owned(),
        on_delete: action(7),
        on_update: action(8),
        definition: if text(row, 9) == "NO" {
            "NOT ENFORCED".into()
        } else {
            String::new()
        },
        ..Default::default()
    }
}

/// `PARTITION BY …` with the partitions, from the PARTITIONS rows; empty
/// for a table without.
fn partition_clause(rows: &[Row]) -> String {
    let Some(first) = rows.first() else {
        return String::new();
    };
    let method = text(first, 1);
    let mut clause = format!("PARTITION BY {method} ({})", text(first, 2));
    if !text(first, 4).is_empty() {
        let first_partition = text(first, 0);
        let count = rows
            .iter()
            .filter(|row| text(row, 0) == first_partition)
            .count();
        clause.push_str(&format!(
            "\nSUBPARTITION BY {} ({}) SUBPARTITIONS {count}",
            text(first, 4),
            text(first, 5)
        ));
    }
    let mut partitions = Vec::new();
    for row in rows {
        let name = text(row, 0);
        if partitions.last().is_some_and(|(n, _)| *n == name) {
            continue;
        }
        let description = text(row, 3);
        let values = match method.as_str() {
            "RANGE" if description == "MAXVALUE" => " VALUES LESS THAN MAXVALUE".to_owned(),
            "RANGE" | "RANGE COLUMNS" => format!(" VALUES LESS THAN ({description})"),
            "LIST" | "LIST COLUMNS" if description == "DEFAULT" => " DEFAULT".to_owned(),
            "LIST" | "LIST COLUMNS" => format!(" VALUES IN ({description})"),
            _ => String::new(),
        };
        partitions.push((name, values));
    }
    let partitions: Vec<String> = partitions
        .iter()
        .map(|(name, values)| format!("    PARTITION {}{values}", ddl::ident(name)))
        .collect();
    format!("{clause}\n(\n{}\n)", partitions.join(",\n"))
}

/// An index of a table, and the constraint it is, if any.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Index {
    pub def: IndexDef,
    /// "PRIMARY KEY" or "UNIQUE" for a key; else empty.
    pub constraint: String,
}

/// Builds the indexes from the rows of INDEXES. `method` is the index type
/// (BTREE, HASH, FULLTEXT, SPATIAL, VECTOR); `definition` its visibility.
/// Key parts that are not plain columns are kept as SQL.
pub fn indexes(schema: &str, table: &str, rows: &[Row]) -> Vec<Index> {
    let mut indexes: Vec<Index> = Vec::new();
    for row in rows {
        let name = text(row, 0);
        if indexes.last().is_none_or(|i| i.def.name != name) {
            indexes.push(Index {
                def: IndexDef {
                    schema: schema.to_owned(),
                    name: name.clone(),
                    table: table.to_owned(),
                    unique: text(row, 1) == "1",
                    method: text(row, 2),
                    comment: text(row, 7),
                    definition: text(row, 8),
                    ..Default::default()
                },
                constraint: text(row, 9),
            });
        }
        let index = indexes.last_mut().expect("just pushed");
        let (column, expression, mut prefix) = (text(row, 3), text(row, 4), text(row, 6));
        // MySQL lists a prefix for spatial keys, which take none.
        if index.def.method == "SPATIAL" {
            prefix.clear();
        }
        index.def.columns.push(if !expression.is_empty() {
            IndexColumn {
                name: format!("({})", unescape(false, &expression)),
                expression: true,
                descending: text(row, 5) == "D",
            }
        } else if !prefix.is_empty() {
            IndexColumn {
                name: format!("{}({prefix})", ddl::name(&column, Quote::Needed)),
                expression: true,
                descending: text(row, 5) == "D",
            }
        } else {
            IndexColumn {
                name: column,
                expression: false,
                descending: text(row, 5) == "D",
            }
        });
        // MariaDB's WITHOUT OVERLAPS keys list the period's columns last.
        let period = text(row, 10);
        if let [period, start, end] = period.split('\u{1}').collect::<Vec<_>>()[..] {
            let columns = &mut index.def.columns;
            let both = columns
                .iter()
                .filter(|c| c.name == start || c.name == end)
                .count()
                == 2;
            if both {
                columns.retain(|c| c.name != start && c.name != end);
                columns.push(IndexColumn {
                    name: format!("{} WITHOUT OVERLAPS", ddl::ident(period)),
                    expression: true,
                    descending: false,
                });
            }
        }
    }
    indexes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types() {
        let split = |t: &str, c: &str| {
            let (a, b, c, d) = split_type(t, c);
            [a, b, c, d]
        };
        assert_eq!(
            split("decimal", "decimal(7,1) unsigned"),
            ["decimal unsigned", "", "7", "1"]
        );
        assert_eq!(split("varchar", "varchar(60)"), ["varchar", "60", "", ""]);
        assert_eq!(split("int", "int(11)"), ["int", "", "", ""]);
        assert_eq!(split("tinyint", "tinyint(1)"), ["tinyint", "1", "", ""]);
        assert_eq!(
            split("timestamp", "timestamp(3)"),
            ["timestamp", "", "3", ""]
        );
        assert_eq!(
            split("enum", "enum('a b','c')"),
            ["enum('a b','c')", "", "", ""]
        );
    }

    #[test]
    fn defaults() {
        assert_eq!(default_sql(false, "enum", "active", ""), "'active'");
        assert_eq!(default_sql(false, "tinyint", "0", ""), "0");
        assert_eq!(
            default_sql(
                false,
                "timestamp",
                "CURRENT_TIMESTAMP(3)",
                "default_generated"
            ),
            "CURRENT_TIMESTAMP(3)"
        );
        assert_eq!(
            default_sql(false, "varchar", "user()", "default_generated"),
            "(user())"
        );
        assert_eq!(default_sql(true, "enum", "'active'", ""), "'active'");
        assert_eq!(default_sql(true, "int", "NULL", ""), "");
        assert_eq!(default_sql(true, "uuid", "uuid()", ""), "(uuid())");
        assert_eq!(
            default_sql(true, "timestamp", "current_timestamp()", ""),
            "current_timestamp()"
        );
    }

    #[test]
    fn partitions() {
        let row = |name: &str, desc: &str| -> Row {
            [name, "RANGE", "`station_id`", desc, "", "", ""]
                .iter()
                .map(|c| Some((*c).to_owned()))
                .collect()
        };
        assert_eq!(
            partition_clause(&[row("p_duna", "5"), row("p_other", "MAXVALUE")]),
            "PARTITION BY RANGE (`station_id`)\n(\n    PARTITION p_duna VALUES LESS THAN (5),\n    \
             PARTITION p_other VALUES LESS THAN MAXVALUE\n)"
        );
    }
}
