//! Db2 tables as the table form edits them. A generated column (identity,
//! expression, row begin and end, transaction start ID, row change
//! timestamp) keeps its clause in `default`; a column's `options` hold
//! what follows its type: FOR BIT DATA, IMPLICITLY HIDDEN. The table's
//! storage settings are its [`OPTIONS`]. Changes that leave a table to be
//! reorganized are followed by REORG, every third one and before anything
//! is added, as Db2 wants it.

use std::collections::BTreeMap;

use super::ddl::{self, literal};
use crate::Quote;
use crate::Row;
use crate::forms::{ObjectOption, OptionKind};
use crate::table::{ColumnDef, ConstraintDef, ConstraintKind, Grant, TableDef};
use crate::tree::text;

/// The Storage page's settings beyond the table space.
pub const OPTIONS: &[ObjectOption] = &[
    ObjectOption {
        group: "General",
        key: "index_tablespace",
        label: "Index Tablespace",
        description: "Where the table's indexes are stored; <DEFAULT> keeps them with its data. \
            It is set when the table is created.",
        kind: OptionKind::Tablespace,
        alters: false,
    },
    ObjectOption {
        group: "General",
        key: "long_tablespace",
        label: "Long Tablespace",
        description: "Where the table's long and LOB values are stored; <DEFAULT> keeps them \
            with its data. It is set when the table is created.",
        kind: OptionKind::Tablespace,
        alters: false,
    },
    ObjectOption {
        group: "Organization",
        key: "organize",
        label: "Organize By",
        description: "ROW keeps each row together; COLUMN keeps each column apart, for \
            queries that read many rows of few columns. <DEFAULT> follows the database's \
            DFT_TABLE_ORG. It is set when the table is created.",
        kind: OptionKind::Choice(&["ROW", "COLUMN"]),
        alters: false,
    },
    ObjectOption {
        group: "Organization",
        key: "append",
        label: "Append",
        description: "New rows go at the end of the table, not into free space: inserts are \
            faster, and the space of deleted rows stays unused until REORG.",
        kind: OptionKind::Check,
        alters: true,
    },
    ObjectOption {
        group: "Organization",
        key: "pctfree",
        label: "Percent Free",
        description: "How much of each page LOAD and REORG leave free for later inserts and \
            updates, in percent.",
        kind: OptionKind::Text("0"),
        alters: true,
    },
    ObjectOption {
        group: "Options",
        key: "on_commit",
        label: "On Commit",
        description: "What COMMIT does with a temporary table's rows: DELETE ROWS empties it, \
            PRESERVE ROWS keeps them. It is set when the table is created.",
        kind: OptionKind::Choice(&["DELETE ROWS", "PRESERVE ROWS"]),
        alters: false,
    },
    ObjectOption {
        group: "Options",
        key: "data_capture",
        label: "Data Capture",
        description: "CHANGES logs what replication needs to read changes from the log; \
            NONE logs only what recovery needs.",
        kind: OptionKind::Choice(&["NONE", "CHANGES"]),
        alters: true,
    },
    ObjectOption {
        group: "Options",
        key: "compress",
        label: "Row Compression",
        description: "Rows are compressed with a dictionary of the table, STATIC, and of each \
            page too, ADAPTIVE. Rows already there are compressed by the next REORG.",
        kind: OptionKind::Choice(&["NO", "STATIC", "ADAPTIVE"]),
        alters: true,
    },
    ObjectOption {
        group: "Options",
        key: "value_compression",
        label: "Value Compression",
        description: "NULLs, zero-length values and system defaults take no space.",
        kind: OptionKind::Check,
        alters: true,
    },
    ObjectOption {
        group: "Options",
        key: "locksize",
        label: "Lock Size",
        description: "What statements lock: ROW the rows they touch, TABLE the whole table, \
            BLOCKINSERT the blocks of a multidimensional clustered table they insert into.",
        kind: OptionKind::Choice(&["ROW", "TABLE", "BLOCKINSERT"]),
        alters: true,
    },
    ObjectOption {
        group: "Options",
        key: "volatile",
        label: "Volatile",
        description: "The table's size changes widely, so the optimizer uses its indexes \
            whatever its statistics say.",
        kind: OptionKind::Check,
        alters: true,
    },
    ObjectOption {
        group: "Options",
        key: "restrict_on_drop",
        label: "Restrict On Drop",
        description: "Neither the table nor its table space can be dropped while this is on.",
        kind: OptionKind::Check,
        alters: true,
    },
];

/// One row: the table's table space, its type, comment, then its
/// [`OPTIONS`]: index and long table spaces, organization, append mode,
/// percent free, ON COMMIT, data capture, compression and row compression
/// mode, lock size, volatile and drop rule. Takes the schema and the table.
pub const TABLE: &str = "\
select tbspace, type, remarks, index_tbspace, long_tbspace, tableorg, append_mode, pctfree,
  oncommit, datacapture, compression, rowcompmode, locksize, volatile, droprule
from syscat.tables where tabschema = ? and tabname = ?";

/// The [`OPTIONS`] of [`TABLE`]'s row, Db2's defaults left out.
fn options(row: &Row) -> BTreeMap<String, String> {
    let compression = text(row, 10);
    let rows_compressed = matches!(compression.as_str(), "R" | "B");
    [
        ("index_tablespace", text(row, 3)),
        ("long_tablespace", text(row, 4)),
        (
            "organize",
            if text(row, 5) == "C" { "COLUMN" } else { "" }.into(),
        ),
        ("append", if text(row, 6) == "Y" { "1" } else { "" }.into()),
        // -1 is Db2's default, which is none free.
        (
            "pctfree",
            match text(row, 7).as_str() {
                "-1" | "0" => String::new(),
                percent => percent.to_owned(),
            },
        ),
        (
            "on_commit",
            if text(row, 8) == "P" {
                "PRESERVE ROWS"
            } else {
                ""
            }
            .into(),
        ),
        (
            "data_capture",
            match text(row, 9).as_str() {
                "Y" | "L" => "CHANGES",
                _ => "",
            }
            .into(),
        ),
        (
            "compress",
            match text(row, 11).as_str() {
                _ if !rows_compressed => "",
                "A" => "ADAPTIVE",
                _ => "STATIC",
            }
            .into(),
        ),
        (
            "value_compression",
            if matches!(compression.as_str(), "V" | "B") {
                "1"
            } else {
                ""
            }
            .into(),
        ),
        (
            "locksize",
            match text(row, 12).as_str() {
                "T" => "TABLE",
                "I" => "BLOCKINSERT",
                _ => "",
            }
            .into(),
        ),
        (
            "volatile",
            if text(row, 13) == "C" { "1" } else { "" }.into(),
        ),
        (
            "restrict_on_drop",
            if text(row, 14) == "R" { "1" } else { "" }.into(),
        ),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// What ALTER TABLE does to set `key` to `value`, empty for Db2's default;
/// `None` for what is set only when the table is made.
fn option_action(key: &str, value: &str) -> Option<String> {
    let on = value == "1";
    Some(match key {
        "append" => format!("APPEND {}", if on { "ON" } else { "OFF" }),
        "pctfree" => format!("PCTFREE {}", if value.is_empty() { "0" } else { value }),
        "data_capture" => format!(
            "DATA CAPTURE {}",
            if value.is_empty() { "NONE" } else { value }
        ),
        "compress" => match value {
            "" | "NO" => "COMPRESS NO".into(),
            mode => format!("COMPRESS YES {mode}"),
        },
        "value_compression" => {
            format!(
                "{} VALUE COMPRESSION",
                if on { "ACTIVATE" } else { "DEACTIVATE" }
            )
        }
        "locksize" => format!("LOCKSIZE {}", if value.is_empty() { "ROW" } else { value }),
        "volatile" => format!("{}VOLATILE CARDINALITY", if on { "" } else { "NOT " }),
        "restrict_on_drop" => format!("{} RESTRICT ON DROP", if on { "ADD" } else { "DROP" }),
        _ => return None,
    })
}

/// (name, type schema, type, length, scale, 'Y' when nullable, default,
/// 'Y' for an identity, 'A' or 'D' when generated always or by default, the
/// expression generating it, comment, code page, 'I' when implicitly hidden,
/// 'Y' for row begin, row end, transaction start ID, row change timestamp,
/// then an identity's start, increment, minimum, maximum, cycle, cache and
/// order). Takes the schema and the table.
pub const COLUMNS: &str = "\
select c.colname, rtrim(c.typeschema), c.typename, c.length, c.scale, c.nulls, c.default, c.identity,
  c.generated, c.text, c.remarks, c.codepage, c.hidden, c.rowbegin, c.rowend,
  c.transactionstartid, c.rowchangetimestamp, i.start, i.increment, i.minvalue, i.maxvalue,
  i.cycle, i.cache, i.order
from syscat.columns c
left join syscat.colidentattributes i
  on i.tabschema = c.tabschema and i.tabname = c.tabname and i.colname = c.colname
where c.tabschema = ? and c.tabname = ?
order by c.colno";

/// (name, P/U/F/K/I, a check's condition, referenced schema and table,
/// delete rule, update rule, 'N' when not enforced). The checks Db2 makes
/// for a business-time period or a generated column are left out. Takes
/// the schema and the table.
pub const CONSTRAINTS: &str = "\
with t(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(128))))
select k.constname, k.type, c.text, rtrim(r.reftabschema), r.reftabname, r.deleterule, r.updaterule,
  k.enforced
from syscat.tabconst k
join t on k.tabschema = t.s and k.tabname = t.n
left join syscat.checks c on c.tabschema = k.tabschema and c.tabname = k.tabname
  and c.constname = k.constname
left join syscat.references r on r.tabschema = k.tabschema and r.tabname = k.tabname
  and r.constname = k.constname
where k.type in ('P', 'U', 'F', 'K', 'I') and k.constname not like 'DB2\\_GENERATED\\_%' escape '\\'
  and coalesce(c.type, '') <> 'S'
order by case k.type when 'P' then 0 when 'U' then 1 when 'F' then 2 else 3 end, k.constname";

/// (constraint, column, the column it references). Takes the schema and
/// the table.
pub const CONSTRAINT_COLUMNS: &str = "\
select k.constname, k.colname, rk.colname
from syscat.keycoluse k
left join syscat.references r on r.tabschema = k.tabschema and r.tabname = k.tabname
  and r.constname = k.constname
left join syscat.keycoluse rk on rk.tabschema = r.reftabschema and rk.tabname = r.reftabname
  and rk.constname = r.refkeyname and rk.colseq = k.colseq
where k.tabschema = ? and k.tabname = ?
order by k.constname, k.colseq";

/// (period, begin column, end column). Takes the schema and the table.
pub const PERIODS: &str = "\
select periodname, begincolname, endcolname from syscat.periods
where tabschema = ? and tabname = ?
order by periodname desc";

/// The table from the rows of [`TABLE`], [`COLUMNS`], [`CONSTRAINTS`],
/// [`CONSTRAINT_COLUMNS`] and [`PERIODS`], and its grants.
pub fn def(schema: &str, name: &str, rows: &[Vec<Row>], grants: Vec<Grant>) -> TableDef {
    let read = |ix: usize| rows.get(ix).map_or(&[][..], Vec::as_slice);
    let table = read(0).first();
    let columns: Vec<ColumnDef> = read(1).iter().map(column).collect();
    let column_names = |constraint: &str, referenced: bool| -> Vec<String> {
        read(3)
            .iter()
            .filter(|row| text(row, 0) == constraint)
            .map(|row| text(row, if referenced { 2 } else { 1 }))
            .collect()
    };
    let constraints = read(2)
        .iter()
        .map(|row| {
            let name = text(row, 0);
            let kind = match text(row, 1).as_str() {
                "P" => ConstraintKind::PrimaryKey,
                "U" => ConstraintKind::Unique,
                "F" => ConstraintKind::ForeignKey,
                // A check, or a functional dependency, which is one not
                // enforced: `(NAME) DETERMINED BY (CODE)`.
                _ => ConstraintKind::Check,
            };
            let rule = |ix: usize| match text(row, ix).as_str() {
                "C" => "CASCADE",
                "N" => "SET NULL",
                "R" => "RESTRICT",
                _ => "",
            };
            let not_enforced = text(row, 7) == "N";
            ConstraintDef {
                original: Some(name.clone()),
                ref_columns: match kind {
                    ConstraintKind::ForeignKey => column_names(&name, true),
                    _ => Vec::new(),
                },
                columns: match kind {
                    ConstraintKind::Check => Vec::new(),
                    _ => column_names(&name, false),
                },
                kind,
                ref_schema: text(row, 3),
                ref_table: text(row, 4),
                check: match kind {
                    ConstraintKind::Check => text(row, 2),
                    _ => String::new(),
                },
                definition: match not_enforced {
                    true => "NOT ENFORCED".into(),
                    false => String::new(),
                },
                on_delete: rule(5).into(),
                on_update: rule(6).into(),
                name,
                ..ConstraintDef::default()
            }
        })
        .collect();
    let elements = read(4)
        .iter()
        .map(|row| {
            format!(
                "PERIOD {} ({}, {})",
                text(row, 0),
                text(row, 1),
                text(row, 2)
            )
        })
        .collect();
    TableDef {
        schema: schema.to_owned(),
        name: name.to_owned(),
        columns,
        constraints,
        tablespace: table.map(|row| text(row, 0)).unwrap_or_default(),
        temporary: table.is_some_and(|row| text(row, 1) == "G"),
        comment: table.map(|row| text(row, 2)).unwrap_or_default(),
        elements,
        options: table.map(options).unwrap_or_default(),
        grants,
        ..TableDef::default()
    }
}

/// Types whose length is written: `VARCHAR(40)`.
const SIZED: &[&str] = &[
    "CHARACTER",
    "VARCHAR",
    "GRAPHIC",
    "VARGRAPHIC",
    "BINARY",
    "VARBINARY",
    "CLOB",
    "BLOB",
    "DBCLOB",
];

fn column(row: &Row) -> ColumnDef {
    let type_schema = text(row, 1);
    let data_type = text(row, 2);
    let (mut length, mut precision, mut scale) = (String::new(), String::new(), String::new());
    if type_schema == "SYSIBM" {
        match data_type.as_str() {
            t if SIZED.contains(&t) => length = text(row, 3),
            "DECIMAL" => {
                precision = text(row, 3);
                scale = text(row, 4);
            }
            "DECFLOAT" => precision = text(row, 3),
            // Its fractional seconds.
            "TIMESTAMP" => precision = text(row, 4),
            _ => {}
        }
    }
    let flag = |ix: usize| text(row, ix) == "Y";
    let generated = match text(row, 8).as_str() {
        "A" => "ALWAYS",
        _ => "BY DEFAULT",
    };
    let default = if flag(7) {
        let mut options = vec![
            format!("START WITH {}", text(row, 17)),
            format!("INCREMENT BY {}", text(row, 18)),
            format!("MINVALUE {}", text(row, 19)),
            format!("MAXVALUE {}", text(row, 20)),
        ];
        options.push(if flag(21) { "CYCLE" } else { "NO CYCLE" }.into());
        options.push(match text(row, 22).as_str() {
            "0" | "1" => "NO CACHE".into(),
            cache => format!("CACHE {cache}"),
        });
        if flag(23) {
            options.push("ORDER".into());
        }
        format!("GENERATED {generated} AS IDENTITY ({})", options.join(" "))
    } else if flag(13) {
        "GENERATED ALWAYS AS ROW BEGIN".into()
    } else if flag(14) {
        "GENERATED ALWAYS AS ROW END".into()
    } else if flag(15) {
        "GENERATED ALWAYS AS TRANSACTION START ID".into()
    } else if flag(16) {
        format!("GENERATED {generated} FOR EACH ROW ON UPDATE AS ROW CHANGE TIMESTAMP")
    } else if !text(row, 9).trim().is_empty() {
        // The expression, as "AS (…)".
        format!("GENERATED {generated} {}", text(row, 9).trim())
    } else {
        text(row, 6)
    };
    let mut options = Vec::new();
    if text(row, 11) == "0" && ["CHARACTER", "VARCHAR"].contains(&data_type.as_str()) {
        options.push("FOR BIT DATA");
    }
    if text(row, 12) == "I" {
        options.push("IMPLICITLY HIDDEN");
    }
    ColumnDef {
        original: Some(text(row, 0)),
        name: text(row, 0),
        data_type: match type_schema.as_str() {
            "SYSIBM" | "" => data_type,
            schema => format!("{schema}.{data_type}"),
        },
        length,
        precision,
        scale,
        nullable: text(row, 5) == "Y",
        default,
        options: options.join(" "),
        comment: text(row, 10),
        ..ColumnDef::default()
    }
}

/// The column's type with its length, or precision and scale, and what
/// follows the type.
fn column_type(c: &ColumnDef) -> String {
    let base = c.data_type.trim();
    let mut sql = match (c.length.trim(), c.precision.trim(), c.scale.trim()) {
        (length, _, _) if !length.is_empty() => format!("{base}({length})"),
        (_, precision, "") if !precision.is_empty() => format!("{base}({precision})"),
        (_, precision, scale) if !precision.is_empty() => format!("{base}({precision},{scale})"),
        _ => base.to_owned(),
    };
    if !c.options.trim().is_empty() {
        sql.push(' ');
        sql.push_str(c.options.trim());
    }
    sql
}

/// Whether the column's value is generated: its clause is in `default`.
fn generated(c: &ColumnDef) -> bool {
    c.default
        .trim_start()
        .to_ascii_uppercase()
        .starts_with("GENERATED")
}

fn column_sql(c: &ColumnDef, quote: Quote) -> String {
    let mut sql = format!("{} {}", ddl::name(&c.name, quote), column_type(c));
    if !c.nullable {
        sql.push_str(" NOT NULL");
    }
    let default = c.default.trim();
    if generated(c) {
        sql.push_str(&format!(" {default}"));
    } else if !default.is_empty() {
        sql.push_str(&format!(" WITH DEFAULT {default}"));
    }
    sql
}

pub(super) fn constraint_sql(c: &ConstraintDef, quote: Quote) -> String {
    let list = |names: &[String]| {
        names
            .iter()
            .map(|n| ddl::name(n, quote))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let named = if c.name.trim().is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", ddl::name(c.name.trim(), quote))
    };
    let not_enforced = c.definition.trim() == "NOT ENFORCED";
    let mut sql = match c.kind {
        ConstraintKind::PrimaryKey => format!("PRIMARY KEY ({})", list(&c.columns)),
        ConstraintKind::Unique => format!("UNIQUE ({})", list(&c.columns)),
        ConstraintKind::Check => format!("CHECK ({})", c.check.trim()),
        ConstraintKind::ForeignKey => {
            let mut sql = format!(
                "FOREIGN KEY ({}) REFERENCES {}",
                list(&c.columns),
                ddl::qualified(&c.ref_schema, &c.ref_table, quote)
            );
            if !c.ref_columns.is_empty() {
                sql.push_str(&format!(" ({})", list(&c.ref_columns)));
            }
            for (on, rule) in [("DELETE", &c.on_delete), ("UPDATE", &c.on_update)] {
                if !rule.is_empty() && rule != "NO ACTION" {
                    sql.push_str(&format!(" ON {on} {rule}"));
                }
            }
            sql
        }
        _ => c.definition.trim().to_owned(),
    };
    if not_enforced {
        sql.push_str(" NOT ENFORCED");
    }
    format!("{named}{sql}")
}

/// CREATE TABLE, then its comments; grants are the caller's.
pub fn create(def: &TableDef, quote: Quote) -> Vec<String> {
    let table = ddl::qualified(&def.schema, &def.name, quote);
    let mut elements: Vec<String> = def
        .columns
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .map(|c| column_sql(c, quote))
        .collect();
    elements.extend(def.elements.iter().cloned());
    elements.extend(def.constraints.iter().map(|c| constraint_sql(c, quote)));
    let temporary = if def.temporary {
        "GLOBAL TEMPORARY "
    } else {
        ""
    };
    let mut create = format!(
        "CREATE {temporary}TABLE {table} (\n  {}\n)",
        elements.join(",\n  ")
    );
    let option = |key: &str| def.options.get(key).map_or("", |value| value.trim());
    if def.temporary && !option("on_commit").is_empty() {
        create.push_str(&format!(" ON COMMIT {}", option("on_commit")));
    }
    for (clause, key) in [
        ("IN", ""),
        ("INDEX IN", "index_tablespace"),
        ("LONG IN", "long_tablespace"),
    ] {
        let tablespace = match key {
            "" => def.tablespace.trim(),
            key => option(key),
        };
        if !tablespace.is_empty() {
            create.push_str(&format!(" {clause} {}", ddl::name(tablespace, quote)));
        }
    }
    if !option("organize").is_empty() {
        create.push_str(&format!(" ORGANIZE BY {}", option("organize")));
    }
    if option("data_capture") == "CHANGES" {
        create.push_str(" DATA CAPTURE CHANGES");
    }
    if let mode @ ("STATIC" | "ADAPTIVE") = option("compress") {
        create.push_str(&format!(" COMPRESS YES {mode}"));
    }
    if option("value_compression") == "1" {
        create.push_str(" VALUE COMPRESSION");
    }
    if option("restrict_on_drop") == "1" {
        create.push_str(" WITH RESTRICT ON DROP");
    }
    if !def.suffix.trim().is_empty() {
        create.push_str(&format!(" {}", def.suffix.trim()));
    }
    let mut statements = vec![create];
    // What CREATE TABLE does not take.
    for key in ["append", "pctfree", "locksize", "volatile"] {
        if !option(key).is_empty()
            && let Some(action) = option_action(key, option(key))
        {
            statements.push(format!("ALTER TABLE {table} {action}"));
        }
    }
    if !def.comment.trim().is_empty() {
        statements.push(format!(
            "COMMENT ON TABLE {table} IS {}",
            literal(def.comment.trim())
        ));
    }
    for c in def.columns.iter().filter(|c| !c.comment.trim().is_empty()) {
        statements.push(format!(
            "COMMENT ON COLUMN {table}.{} IS {}",
            ddl::name(&c.name, quote),
            literal(c.comment.trim())
        ));
    }
    statements
}

fn constraint_changed(old: &ConstraintDef, new: &ConstraintDef) -> bool {
    (
        old.kind,
        old.name.trim(),
        &old.columns,
        &old.ref_schema,
        &old.ref_table,
        &old.ref_columns,
        old.check.trim(),
        &old.on_delete,
        &old.on_update,
        old.definition.trim(),
    ) != (
        new.kind,
        new.name.trim(),
        &new.columns,
        &new.ref_schema,
        &new.ref_table,
        &new.ref_columns,
        new.check.trim(),
        &new.on_delete,
        &new.on_update,
        new.definition.trim(),
    )
}

/// What turns `old` into `new`; grants are the caller's. Db2 renames no
/// constraint: a renamed one is dropped and added again.
pub fn alter(old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
    let mut statements = Vec::new();
    let mut table = ddl::qualified(&old.schema, &old.name, quote);
    if new.name != old.name {
        statements.push(format!(
            "RENAME TABLE {table} TO {}",
            ddl::name(&new.name, quote)
        ));
        table = ddl::qualified(&old.schema, &new.name, quote);
    }
    let table = table;
    let reorg = format!(
        "CALL SYSPROC.ADMIN_CMD({})",
        literal(&format!("REORG TABLE {table}"))
    );
    // Statements since the last REORG that leave the table to be reorganized.
    let mut pending = 0;
    let mut alter = |action: String, reorganizes: bool| {
        if action.starts_with("ADD ") && pending > 0 {
            statements.push(reorg.clone());
            pending = 0;
        }
        statements.push(format!("ALTER TABLE {table} {action}"));
        pending += usize::from(reorganizes);
        if pending == 3 {
            statements.push(reorg.clone());
            pending = 0;
        }
    };
    let old_column = |c: &ColumnDef| {
        let original = c.original.as_deref()?;
        old.columns.iter().find(|o| o.name == original)
    };
    let old_constraint = |c: &ConstraintDef| {
        let original = c.original.as_deref()?;
        old.constraints.iter().find(|o| o.name == original)
    };
    let constraints: Vec<_> = new
        .constraints
        .iter()
        .map(|c| (c, old_constraint(c).filter(|o| !constraint_changed(o, c))))
        .collect();
    // Foreign keys first: the keys they rest on cannot go before them.
    let mut dropped: Vec<&ConstraintDef> = old
        .constraints
        .iter()
        .filter(|o| !constraints.iter().any(|(_, kept)| *kept == Some(*o)))
        .collect();
    dropped.sort_by_key(|o| o.kind != ConstraintKind::ForeignKey);
    for o in dropped {
        alter(
            format!("DROP CONSTRAINT {}", ddl::name(&o.name, quote)),
            false,
        );
    }
    for o in &old.columns {
        if !new
            .columns
            .iter()
            .any(|c| c.original.as_ref() == Some(&o.name))
        {
            alter(format!("DROP COLUMN {}", ddl::name(&o.name, quote)), true);
        }
    }
    for c in new.columns.iter().filter(|c| !c.name.trim().is_empty()) {
        let Some(o) = old_column(c) else { continue };
        let column = ddl::name(&c.name, quote);
        if c.name != o.name {
            alter(
                format!("RENAME COLUMN {} TO {column}", ddl::name(&o.name, quote)),
                false,
            );
        }
        // A generated column keeps what generates it.
        if generated(o) || generated(c) {
            continue;
        }
        if column_type(c) != column_type(o) {
            alter(
                format!("ALTER COLUMN {column} SET DATA TYPE {}", column_type(c)),
                true,
            );
        }
        if c.default.trim() != o.default.trim() {
            let action = match c.default.trim() {
                "" => format!("ALTER COLUMN {column} DROP DEFAULT"),
                default => format!("ALTER COLUMN {column} SET DEFAULT {default}"),
            };
            alter(action, false);
        }
        if c.nullable != o.nullable {
            let change = if c.nullable { "DROP" } else { "SET" };
            alter(format!("ALTER COLUMN {column} {change} NOT NULL"), true);
        }
    }
    for c in new.columns.iter().filter(|c| !c.name.trim().is_empty()) {
        if old_column(c).is_none() {
            alter(format!("ADD COLUMN {}", column_sql(c, quote)), false);
        }
    }
    for (c, kept) in &constraints {
        if kept.is_none() {
            alter(format!("ADD {}", constraint_sql(c, quote)), false);
        }
    }
    for option in OPTIONS.iter().filter(|o| o.alters) {
        let value = |def: &TableDef| def.options.get(option.key).cloned().unwrap_or_default();
        let (before, after) = (value(old), value(new));
        if before.trim() != after.trim()
            && let Some(action) = option_action(option.key, after.trim())
        {
            alter(action, false);
        }
    }
    if pending > 0 {
        statements.push(reorg);
    }
    if new.comment.trim() != old.comment.trim() {
        statements.push(format!(
            "COMMENT ON TABLE {table} IS {}",
            literal(new.comment.trim())
        ));
    }
    for c in new.columns.iter().filter(|c| !c.name.trim().is_empty()) {
        let before = old_column(c).map_or("", |o| o.comment.trim());
        if c.comment.trim() != before {
            statements.push(format!(
                "COMMENT ON COLUMN {table}.{} IS {}",
                ddl::name(&c.name, quote),
                literal(c.comment.trim())
            ));
        }
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells
            .iter()
            .map(|c| (!c.is_empty()).then(|| c.to_string()))
            .collect()
    }

    /// A column row of [`COLUMNS`]: name, schema, type, length, scale, nulls,
    /// default; the rest empty but `more`.
    fn column(cells: &[&str], more: &[(usize, &str)]) -> Row {
        let mut cells: Vec<&str> = cells.to_vec();
        cells.resize(24, "");
        for (ix, value) in more {
            cells[*ix] = value;
        }
        row(&cells)
    }

    fn stations() -> TableDef {
        def(
            "HYDRO",
            "STATIONS",
            &[
                vec![row(&[
                    "HYDRO_DATA",
                    "T",
                    "Gauging stations",
                    "",
                    "",
                    "R",
                    "N",
                    "-1",
                    "",
                    "Y",
                    "R",
                    "A",
                    "R",
                    "",
                    "N",
                ])],
                vec![
                    column(
                        &["STATION_ID", "SYSIBM", "INTEGER", "4", "0", "N", ""],
                        &[
                            (7, "Y"),
                            (8, "A"),
                            (17, "1"),
                            (18, "1"),
                            (19, "1"),
                            (20, "2147483647"),
                            (21, "N"),
                            (22, "20"),
                            (23, "N"),
                        ],
                    ),
                    column(
                        &["CODE", "SYSIBM", "CHARACTER", "5", "0", "N", ""],
                        &[(10, "Its code"), (11, "1208")],
                    ),
                    column(&["LEVEL_CM", "SYSIBM", "DECIMAL", "7", "1", "Y", "0"], &[]),
                    column(&["SEEN", "SYSIBM", "TIMESTAMP", "10", "3", "Y", ""], &[]),
                    column(&["DEPTH", "HYDRO", "LEVEL_CM", "0", "0", "Y", ""], &[]),
                    column(
                        &["SYS_START", "SYSIBM", "TIMESTAMP", "13", "12", "N", ""],
                        &[(8, "A"), (13, "Y")],
                    ),
                    column(
                        &["SYS_END", "SYSIBM", "TIMESTAMP", "13", "12", "N", ""],
                        &[(8, "A"), (14, "Y")],
                    ),
                ],
                vec![
                    row(&["STATIONS_PK", "P", "", "", "", "", "", "Y"]),
                    row(&[
                        "STATIONS_RIVER_FK",
                        "F",
                        "",
                        "HYDRO",
                        "RIVERS",
                        "C",
                        "A",
                        "Y",
                    ]),
                    row(&["LEVEL_CK", "K", "LEVEL_CM >= 0", "", "", "", "", "Y"]),
                ],
                vec![
                    row(&["STATIONS_PK", "STATION_ID", ""]),
                    row(&["STATIONS_RIVER_FK", "CODE", "RIVER_CODE"]),
                ],
                vec![row(&["SYSTEM_TIME", "SYS_START", "SYS_END"])],
            ],
            Vec::new(),
        )
    }

    #[test]
    fn reads_a_table() {
        let def = stations();
        assert_eq!(
            def.columns[0].default,
            "GENERATED ALWAYS AS IDENTITY (START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 2147483647 NO CYCLE CACHE 20)"
        );
        assert_eq!(def.columns[1].length, "5");
        assert_eq!(
            (
                def.columns[2].precision.as_str(),
                def.columns[2].scale.as_str()
            ),
            ("7", "1")
        );
        assert_eq!(def.columns[3].precision, "3");
        assert_eq!(def.columns[4].data_type, "HYDRO.LEVEL_CM");
        assert_eq!(def.columns[5].default, "GENERATED ALWAYS AS ROW BEGIN");
        assert_eq!(def.elements, ["PERIOD SYSTEM_TIME (SYS_START, SYS_END)"]);
        assert_eq!(def.constraints[1].ref_columns, ["RIVER_CODE"]);
        assert_eq!(def.constraints[1].on_delete, "CASCADE");
        assert_eq!(def.constraints[1].on_update, "");
        assert_eq!(def.comment, "Gauging stations");
        assert_eq!(
            def.options,
            BTreeMap::from([
                ("compress".to_owned(), "ADAPTIVE".to_owned()),
                ("data_capture".to_owned(), "CHANGES".to_owned()),
            ])
        );
    }

    #[test]
    fn creates_and_alters_what_changed() {
        let old = stations();
        let created = create(&old, Quote::Needed);
        assert!(
            created[0].contains("  CODE CHARACTER(5) NOT NULL,\n"),
            "{created:?}"
        );
        assert!(
            created[0].contains("  LEVEL_CM DECIMAL(7,1) WITH DEFAULT 0,\n"),
            "{created:?}"
        );
        assert!(created[0].contains("  PERIOD SYSTEM_TIME (SYS_START, SYS_END),\n"));
        assert!(created[0].contains("CONSTRAINT STATIONS_RIVER_FK FOREIGN KEY (CODE) REFERENCES HYDRO.RIVERS (RIVER_CODE) ON DELETE CASCADE"), "{created:?}");
        assert!(
            created[0].ends_with("\n) IN HYDRO_DATA DATA CAPTURE CHANGES COMPRESS YES ADAPTIVE"),
            "{created:?}"
        );
        assert_eq!(
            created[1],
            "COMMENT ON TABLE HYDRO.STATIONS IS 'Gauging stations'"
        );

        let mut new = old.clone();
        new.columns[1].name = "STATION_CODE".into();
        new.columns[2].nullable = false;
        new.columns[2].default.clear();
        new.constraints[2].name = "LEVEL_POSITIVE".into();
        new.columns.push(ColumnDef {
            name: "NOTE".into(),
            data_type: "VARCHAR".into(),
            length: "200".into(),
            nullable: true,
            ..ColumnDef::default()
        });
        new.options.remove("compress");
        new.options.insert("volatile".into(), "1".into());
        assert_eq!(
            alter(&old, &new, Quote::Needed),
            [
                "ALTER TABLE HYDRO.STATIONS DROP CONSTRAINT LEVEL_CK",
                "ALTER TABLE HYDRO.STATIONS RENAME COLUMN CODE TO STATION_CODE",
                "ALTER TABLE HYDRO.STATIONS ALTER COLUMN LEVEL_CM DROP DEFAULT",
                "ALTER TABLE HYDRO.STATIONS ALTER COLUMN LEVEL_CM SET NOT NULL",
                "CALL SYSPROC.ADMIN_CMD('REORG TABLE HYDRO.STATIONS')",
                "ALTER TABLE HYDRO.STATIONS ADD COLUMN NOTE VARCHAR(200)",
                "ALTER TABLE HYDRO.STATIONS ADD CONSTRAINT LEVEL_POSITIVE CHECK (LEVEL_CM >= 0)",
                "ALTER TABLE HYDRO.STATIONS COMPRESS NO",
                "ALTER TABLE HYDRO.STATIONS VOLATILE CARDINALITY",
            ]
        );
    }
}
