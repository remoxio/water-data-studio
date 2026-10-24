//! The object forms for Db2. Tables are in [`table`]. Db2 keeps the
//! statement that made a view, MQT, trigger or SQL routine: Alter edits it
//! and runs it as CREATE OR REPLACE, which keeps grants. An index is
//! renamed or commented; its columns are its making's.

use std::collections::BTreeMap;

use super::{Db2, ddl, table};
use crate::forms::{
    DatabaseFeatures, DatabaseReads, Forms, IndexFeatures, NewDatabase, ObjectOption, OptionKind,
    RoutineDef, SampleType, SequenceDef, SequenceFeatures, SynonymDef, SyntaxCheck,
    TABLE_PLACEHOLDER, TableFeatures, TriggerDef, TypeModifiers, ViewDef, exact, sample, sized,
    timed,
};
use crate::index::{IndexColumn, IndexDef};
use crate::scripts::{ColumnPrivilege, Reads, replace_create};
use crate::table::privilege_lists;
use crate::table::{ColumnGrant, ConstraintKind, Grant, Privilege, TableDef, grant_list};
use crate::tree::text;
use crate::{Folder, Kind, Quote, Row};

const TABLE_PRIVILEGES: [Privilege; 8] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::Alter,
    Privilege::Index,
    Privilege::References,
    Privilege::Control,
];

const VIEW_PRIVILEGES: [Privilege; 5] = [
    Privilege::Select,
    Privilege::Insert,
    Privilege::Update,
    Privilege::Delete,
    Privilege::Control,
];

const SEQUENCE_PRIVILEGES: [Privilege; 2] = [Privilege::Usage, Privilege::Alter];

const ROUTINE_PRIVILEGES: [Privilege; 1] = [Privilege::Execute];

const COLUMN_PRIVILEGES: [Privilege; 2] = [Privilege::Update, Privilege::References];

/// What is granted on a table or view as a whole: (grantee, privilege, '1'
/// with grant option); not what its owner has for making it. Takes the
/// schema and the object.
const GRANTS: &str = "\
select rtrim(a.grantee), p.name, case p.flag when 'G' then '1' else '0' end
from syscat.tabauth a,
  table(values ('SELECT', a.selectauth), ('INSERT', a.insertauth), ('UPDATE', a.updateauth),
    ('DELETE', a.deleteauth), ('ALTER', a.alterauth), ('INDEX', a.indexauth),
    ('REFERENCES', a.refauth), ('CONTROL', a.controlauth)) as p(name, flag)
where a.tabschema = ? and a.tabname = ? and p.flag in ('Y', 'G') and a.grantor <> 'SYSIBM'
order by 1, 2";

const SEQUENCE_GRANTS: &str = "\
select rtrim(a.grantee), p.name, case p.flag when 'G' then '1' else '0' end
from syscat.sequenceauth a,
  table(values ('USAGE', a.usageauth), ('ALTER', a.alterauth)) as p(name, flag)
where a.seqschema = ? and a.seqname = ? and p.flag in ('Y', 'G') and a.grantor <> 'SYSIBM'
order by 1, 2";

/// A routine's: takes the schema and the name as the tree writes it.
const ROUTINE_GRANTS: &str = concat!(
    "with p(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(2000))))
select rtrim(a.grantee), 'EXECUTE', case a.executeauth when 'G' then '1' else '0' end
from syscat.routineauth a
join syscat.routines r on r.routineschema = a.schema and r.specificname = a.specificname
join p on r.routineschema = p.s and (r.routinename = p.n or ",
    signature!(),
    " = p.n)
where a.executeauth in ('Y', 'G') and a.grantor <> 'SYSIBM'
order by 1"
);

/// One grantee's privileges on a table's columns: (column, privilege,
/// grantable). Takes the schema, table and grantee.
const COLUMN_GRANTS: &str = "\
select colname, case privtype when 'U' then 'UPDATE' else 'REFERENCES' end,
  case grantable when 'G' then '1' else '0' end
from syscat.colauth
where tabschema = ? and tabname = ? and grantee = ?
order by colno, 2";

/// Every grantee's privileges on a table's columns: (column, grantee,
/// privilege, grantable). Takes the schema and table.
const ALL_COLUMN_GRANTS: &str = "\
select colname, rtrim(grantee), case privtype when 'U' then 'UPDATE' else 'REFERENCES' end,
  case grantable when 'G' then '1' else '0' end
from syscat.colauth
where tabschema = ? and tabname = ?
order by colno, 2, 3";

/// The columns of a table: (name, type). Takes the schema and table.
const TABLE_COLUMNS: &str = "\
select colname, typename from syscat.columns
where tabschema = ? and tabname = ?
order by colno";

const TABLES: &str = "\
select tabname from syscat.tables where tabschema = ? and type in ('T', 'U', 'G', 'S')
order by 1";

const SCHEMAS: &str = "select rtrim(schemaname) from syscat.schemata order by 1";

/// The table spaces tables go in: regular and large ones.
const TABLESPACES: &str = "\
select tbspace from syscat.tablespaces where datatype in ('A', 'L') order by 1";

/// Who can be granted: (name, '1' for a user).
const GRANTEES: &str = "\
select rtrim(grantee), case granteetype when 'U' then '1' else '0' end from syscat.dbauth
where granteetype in ('U', 'G')
union select rtrim(rolename), '0' from syscat.roles
union select 'PUBLIC', '0' from sysibm.sysdummy1
order by 1";

/// The built-in types, then the distinct and structured types of the
/// schema. Takes the schema.
const DATA_TYPES: &str = "\
select typename from syscat.datatypes where typeschema = 'SYSIBM' and metatype = 'S'
  and typename not in ('REFERENCE', 'DATALINK', 'CURSOR')
union all
select rtrim(typeschema) || '.' || typename from syscat.datatypes
where typeschema = ? and metatype in ('T', 'R') and typemodulename is null";

/// One row: NOT NULL constraints have no names.
const SERVER: &str = "select '0' from sysibm.sysdummy1";

/// One row: the statement that made the view or MQT, and whether it is an
/// MQT. Takes the schema and the view.
const VIEW: &str = "\
select v.text, case t.type when 'S' then '1' else '0' end
from syscat.views v
join syscat.tables t on t.tabschema = v.viewschema and t.tabname = v.viewname
where v.viewschema = ? and v.viewname = ?";

/// One row: a table's or view's comment. Takes the schema and the name.
const COMMENT: &str = "select remarks from syscat.tables where tabschema = ? and tabname = ?";

const INDEX_TYPES: &str = "values 'REGULAR', 'CLUSTER'";

/// One row: index table spaces are chosen with the table.
const DEFAULT_TABLESPACE: &str = "select '' from sysibm.sysdummy1";

/// One row: whether the index is unique (P, U) or not (D), its type and
/// comment, then its [`INDEX_OPTIONS`] as [`index_options`] reads them.
/// Takes the schema, the table and the index.
const INDEX: &str = "\
with p(s, t, n) as (values (cast(? as varchar(128)), cast(? as varchar(128)), cast(? as varchar(128))))
select i.uniquerule, i.indextype, i.remarks, i.reverse_scans, i.pctfree, i.level2pctfree,
  i.minpctused, i.pagesplit, i.compression
from syscat.indexes i, p
where i.indname = p.n and i.tabname = p.t and (i.indschema = p.s or i.tabschema = p.s)";

/// The index's columns: (column, A/D/I for ascending, descending or
/// included, the expression of an expression-based key). Takes the
/// schema, the table and the index.
const INDEX_COLUMNS: &str = "\
with p(s, t, n) as (values (cast(? as varchar(128)), cast(? as varchar(128)), cast(? as varchar(128))))
select u.colname, u.colorder, u.text
from syscat.indexcoluse u
join syscat.indexes i on i.indschema = u.indschema and i.indname = u.indname, p
where i.indname = p.n and i.tabname = p.t and (i.indschema = p.s or i.tabschema = p.s)
order by u.colseq";

/// One row: the statement that made the trigger. Takes the schema and the
/// trigger.
const TRIGGER: &str = "select text from syscat.triggers where trigschema = ? and trigname = ?";

/// One row: the statement that made the routine, its comment and language.
/// Takes the schema and the name as the tree writes it.
const ROUTINE: &str = concat!(
    "with p(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(2000))))
select r.text, r.remarks, r.language
from syscat.routines r
join p on r.routineschema = p.s and (r.routinename = p.n or ",
    signature!(),
    " = p.n)
where r.routinemodulename is null"
);

/// A parameter's type as CREATE writes it.
macro_rules! parameter_type {
    () => {
        "case when m.typeschema <> 'SYSIBM' then rtrim(m.typeschema) || '.' || m.typename
  when m.typename in ('VARCHAR', 'CHARACTER', 'VARGRAPHIC', 'GRAPHIC', 'BINARY', 'VARBINARY',
    'CLOB', 'BLOB', 'DBCLOB') then m.typename || '(' || m.length || ')'
  when m.typename = 'DECIMAL' then 'DECIMAL(' || m.length || ', ' || m.scale || ')'
  when m.typename = 'DECFLOAT' then 'DECFLOAT(' || case m.length when 8 then '16' else '34' end || ')'
  else m.typename end"
    };
}

/// One row of a function sourced on another: (its parameters' types, the
/// type it returns, the function it is sourced on as "SYSIBM.MAX(DECIMAL)");
/// none for others. Db2 does not keep which built-in function it is: that
/// is taken to be the one of its name, on the types its own are made of.
/// Takes the schema and the name as the tree writes it.
const SOURCED: &str = concat!(
    "with p(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(2000)))),
f as (
  select r.routineschema, r.specificname, r.routinename, r.sourceschema, r.sourcespecific
  from syscat.routines r
  join p on r.routineschema = p.s and (r.routinename = p.n or ",
    signature!(),
    " = p.n)
  where r.routinemodulename is null and r.origin = 'U'
  fetch first 1 row only
)
select
  coalesce((select listagg(",
    parameter_type!(),
    ", ', ') within group (order by m.ordinal) from syscat.routineparms m
    where m.routineschema = f.routineschema and m.specificname = f.specificname
      and m.rowtype = 'P'), ''),
  (select ",
    parameter_type!(),
    " from syscat.routineparms m
    where m.routineschema = f.routineschema and m.specificname = f.specificname
      and m.rowtype = 'C'),
  coalesce((select rtrim(r.routineschema) || '.' || ",
    signature!(),
    " from syscat.routines r
    where r.routineschema = f.sourceschema and r.specificname = f.sourcespecific),
  rtrim(f.sourceschema) || '.' || f.routinename || '(' || coalesce((select listagg(
      case when m.typeschema = 'SYSIBM' then m.typename else coalesce((select d.sourcename
        from syscat.datatypes d where d.typeschema = m.typeschema and d.typename = m.typename
          and d.metatype = 'T'), m.typename) end, ', ') within group (order by m.ordinal)
    from syscat.routineparms m where m.routineschema = f.routineschema
      and m.specificname = f.specificname and m.rowtype = 'P'), '') || ')')
from f"
);

/// One row: (type, start, increment, minimum, maximum, 'Y' to cycle,
/// cache, the first value of its next cache, comment). Takes the schema
/// and the sequence.
const SEQUENCE: &str = "\
select d.typename, s.start, s.increment, s.minvalue, s.maxvalue, s.cycle, s.cache,
  s.nextcachefirstvalue, s.remarks
from syscat.sequences s
join syscat.datatypes d on d.typeid = s.datatypeid
where s.seqschema = ? and s.seqname = ?";

/// One row: what the alias stands for, (schema, name, what it is where
/// not a table). Takes the schema and the alias.
const ALIAS: &str = "\
with p(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(128))))
select rtrim(base_tabschema), base_tabname, '' from syscat.tables, p
where tabschema = p.s and tabname = p.n and type = 'A'
union all
select rtrim(base_seqschema), base_seqname, 'SEQUENCE' from syscat.sequences, p
where seqschema = p.s and seqname = p.n and seqtype = 'A'
union all
select rtrim(base_moduleschema), base_modulename, 'MODULE' from syscat.modules, p
where moduleschema = p.s and modulename = p.n and moduletype = 'A'";

/// Distinct types and the types they are: (schema, name, base type, '').
const USER_TYPES: &str = "\
select rtrim(typeschema), typename, sourcename ||
  case when sourcename in ('VARCHAR', 'CHARACTER', 'VARGRAPHIC', 'GRAPHIC') then '(' || length || ')'
    when sourcename = 'DECIMAL' then '(' || length || ',' || scale || ')' else '' end, ''
from syscat.datatypes
where metatype = 'T' and typemodulename is null
  and not (typeschema like 'SYS%' or typeschema in ('NULLID', 'SQLJ'))";

/// The statement Db2 kept, made by `create` ("CREATE OR REPLACE") whether
/// it was made with OR REPLACE or not.
pub(super) fn made_by(statement: &str, create: &str) -> String {
    let marked = replace_create(statement.trim(), "\0");
    let Some((before, after)) = marked.split_once('\0') else {
        return statement.trim().to_owned();
    };
    let rest = after.trim_start();
    let rest = match rest.get(..10) {
        Some(or) if or.eq_ignore_ascii_case("OR REPLACE") => &rest[10..],
        _ => after,
    };
    format!("{before}{create}{rest}")
}

/// The settings of an index beyond its columns.
const INDEX_OPTIONS: &[ObjectOption] = &[
    ObjectOption {
        group: "Options",
        key: "disallow_reverse_scans",
        label: "Disallow Reverse Scans",
        description: "The index is read in its own order only; by default Db2 reads it \
            backwards too.",
        kind: OptionKind::Check,
        alters: false,
    },
    ObjectOption {
        group: "Options",
        key: "pctfree",
        label: "Percent Free",
        description: "How much of each leaf page is left free as the index is built, for \
            later inserts, in percent.",
        kind: OptionKind::Text("10"),
        alters: false,
    },
    ObjectOption {
        group: "Options",
        key: "level2_pctfree",
        label: "Level 2 Percent Free",
        description: "How much of each page of the level above the leaves is left free as \
            the index is built, in percent.",
        kind: OptionKind::Text("as Percent Free"),
        alters: false,
    },
    ObjectOption {
        group: "Options",
        key: "minpctused",
        label: "Minimum Percent Used",
        description: "Leaf pages less full than this, in percent, are merged with their \
            neighbors as keys are deleted; empty merges none.",
        kind: OptionKind::Text("none"),
        alters: false,
    },
    ObjectOption {
        group: "Options",
        key: "page_split",
        label: "Page Split",
        description: "How a full page splits: SYMMETRIC in halves; HIGH and LOW keep pages \
            full for keys that only grow or only shrink.",
        kind: OptionKind::Choice(&["SYMMETRIC", "HIGH", "LOW"]),
        alters: false,
    },
    ObjectOption {
        group: "Options",
        key: "compress",
        label: "Compress",
        description: "The index's keys and row lists take less space. <DEFAULT> compresses \
            the indexes of a table with row compression.",
        kind: OptionKind::Choice(&["YES", "NO"]),
        alters: true,
    },
    ObjectOption {
        group: "Options",
        key: "collect_statistics",
        label: "Collect Statistics",
        description: "The index's statistics are gathered as it is built.",
        kind: OptionKind::Check,
        alters: false,
    },
];

/// The [`INDEX_OPTIONS`] of an index's row from `at` on: reverse scans,
/// percent free, level 2 percent free, minimum percent used, page split and
/// compression; Db2's defaults left out.
pub(super) fn index_options(row: &Row, at: usize) -> BTreeMap<String, String> {
    let value = |ix: usize| text(row, at + ix);
    let percent = |ix: usize| match value(ix).as_str() {
        "-1" => String::new(),
        percent => percent.to_owned(),
    };
    let merged = match value(3).as_str() {
        "0" => String::new(),
        used => used.to_owned(),
    };
    [
        (
            "disallow_reverse_scans",
            if value(0) == "N" { "1" } else { "" }.into(),
        ),
        ("pctfree", percent(1)),
        ("level2_pctfree", percent(2)),
        ("minpctused", merged),
        (
            "page_split",
            match value(4).as_str() {
                "H" => "HIGH",
                "L" => "LOW",
                _ => "",
            }
            .into(),
        ),
        ("compress", if value(5) == "Y" { "YES" } else { "" }.into()),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

/// What CREATE INDEX writes of the [`INDEX_OPTIONS`].
fn index_clauses(options: &BTreeMap<String, String>) -> String {
    let option = |key: &str| options.get(key).map_or("", |value| value.trim());
    let mut clauses = String::new();
    for (clause, key) in [
        ("PCTFREE", "pctfree"),
        ("LEVEL2 PCTFREE", "level2_pctfree"),
        ("MINPCTUSED", "minpctused"),
        ("PAGE SPLIT", "page_split"),
        ("COMPRESS", "compress"),
    ] {
        if !option(key).is_empty() {
            clauses.push_str(&format!(" {clause} {}", option(key)));
        }
    }
    if option("disallow_reverse_scans") == "1" {
        clauses.push_str(" DISALLOW REVERSE SCANS");
    }
    if option("collect_statistics") == "1" {
        clauses.push_str(" COLLECT STATISTICS");
    }
    clauses
}

/// `statement` with the name after its first `word` (VIEW, TRIGGER) as
/// `name`.
pub(super) fn named_after(statement: &str, word: &str, name: &str) -> String {
    match name_after(statement, word) {
        Some((start, end)) => format!("{}{name}{}", &statement[..start], &statement[end..]),
        None => statement.to_owned(),
    }
}

/// Where the name after the first `word` of `statement` is.
fn name_after(statement: &str, word: &str) -> Option<(usize, usize)> {
    let upper = statement.to_ascii_uppercase();
    let at = upper
        .match_indices(word)
        .find(|(at, _)| {
            let before = upper[..*at].chars().next_back();
            let after = upper[at + word.len()..].chars().next();
            before.is_none_or(char::is_whitespace) && after.is_some_and(char::is_whitespace)
        })?
        .0;
    let start = at + word.len();
    let start = start + statement[start..].len() - statement[start..].trim_start().len();
    let mut end = start;
    let mut quoted = false;
    for (ix, c) in statement[start..].char_indices() {
        match c {
            '"' => quoted = !quoted,
            c if !quoted && (c.is_whitespace() || c == '(') => break,
            _ => {}
        }
        end = start + ix + c.len_utf8();
    }
    Some((start, end))
}

/// A routine as SQL names it: a function with its parameters' types, any
/// length of a type with one.
pub(super) fn routine_name(schema: &str, name: &str, quote: Quote) -> String {
    const SIZED: [&str; 11] = [
        "BINARY",
        "BLOB",
        "CHARACTER",
        "CLOB",
        "DBCLOB",
        "DECIMAL",
        "GRAPHIC",
        "TIMESTAMP",
        "VARBINARY",
        "VARCHAR",
        "VARGRAPHIC",
    ];
    let Some((base, types)) = name.split_once('(') else {
        return ddl::qualified(schema, name, quote);
    };
    let types: Vec<String> = types
        .strip_suffix(')')
        .unwrap_or(types)
        .split(", ")
        .filter(|t| !t.is_empty())
        .map(|t| match SIZED.contains(&t) {
            true => format!("{t}()"),
            false => t.to_owned(),
        })
        .collect();
    format!(
        "{}({})",
        ddl::qualified(schema, base, quote),
        types.join(", ")
    )
}

/// GRANTs and REVOKEs that turn `old` into `new` on `object` (`TABLE
/// HYDRO.T`). A grant option taken away goes with its privilege, which is
/// granted again.
pub(super) fn alter_grants(
    object: &str,
    old: &[Grant],
    new: &[Grant],
    quote: Quote,
) -> Vec<String> {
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
        let who = match grantee {
            "PUBLIC" => grantee.to_owned(),
            _ => ddl::name(grantee, quote),
        };
        let keyword = |p: &Privilege| p.keyword().to_owned();
        let revoked: Vec<String> = before
            .iter()
            .filter(|(p, option)| after.get(p).is_none_or(|kept| **option && !kept))
            .map(|(p, _)| keyword(p))
            .collect();
        if !revoked.is_empty() {
            statements.push(format!(
                "REVOKE {} ON {object} FROM {who}{}",
                revoked.join(", "),
                super::accounts::restrict(object)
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

fn comment_on(kind: &str, object: &str, comment: &str) -> String {
    format!("COMMENT ON {kind} {object} IS {}", ddl::literal(comment))
}

/// Its options for CREATE and ALTER; empty values are Db2's.
pub(super) fn sequence_options(def: &SequenceDef, start: bool) -> Vec<String> {
    let mut options = Vec::new();
    if start && !def.start.trim().is_empty() {
        options.push(format!("START WITH {}", def.start.trim()));
    }
    for (clause, value, none) in [
        ("INCREMENT BY", &def.increment, None),
        ("MINVALUE", &def.minimum, Some("NO MINVALUE")),
        ("MAXVALUE", &def.maximum, Some("NO MAXVALUE")),
    ] {
        match (value.trim(), none) {
            ("", Some(none)) => options.push(none.to_owned()),
            ("", None) => {}
            (value, _) => options.push(format!("{clause} {value}")),
        }
    }
    match def.cache.trim() {
        "0" => options.push("NO CACHE".into()),
        "" => {}
        cache => options.push(format!("CACHE {cache}")),
    }
    options.push(if def.cycle { "CYCLE" } else { "NO CYCLE" }.into());
    options
}

impl Forms for Db2 {
    fn has_form(&self, kind: Folder) -> bool {
        matches!(
            kind,
            Folder::Tables | Folder::Views | Folder::Indexes | Folder::Triggers | Folder::Schemas
        )
    }

    fn prelude(&self, schema: &str) -> Option<String> {
        Some(format!("SET SCHEMA {}", ddl::name(schema, Quote::Needed)))
    }

    /// A database is dropped from the instance.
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

    /// The instance makes databases, from its command line.
    fn create_database(&self, database: &NewDatabase, quote: Quote) -> String {
        format!("CREATE DATABASE {}", ddl::name(&database.name, quote))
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

    /// Db2's DDL is transactional.
    fn syntax_check(&self) -> Option<SyntaxCheck> {
        Some(SyntaxCheck::RolledBack)
    }

    fn table_options(&self) -> &'static [ObjectOption] {
        table::OPTIONS
    }

    fn table_features(&self) -> TableFeatures {
        TableFeatures {
            new_column_type: "VARCHAR",
            column_collation: false,
            // An identity's clause is its default.
            identity: false,
            row_guid: false,
            rules: false,
            extended_properties: false,
            tablespace: Some("Tablespace"),
            moves: false,
            storage_parameters: false,
            temporary: true,
            arrays: false,
            constraint_kinds: &[
                ConstraintKind::PrimaryKey,
                ConstraintKind::Unique,
                ConstraintKind::ForeignKey,
                ConstraintKind::Check,
            ],
            actions: &["NO ACTION", "RESTRICT", "CASCADE", "SET NULL"],
            match_types: &[],
            deferrable: false,
            key_index_types: &[],
            owner: false,
            constraint_comments: false,
            key_tablespace: false,
        }
    }

    fn table_lists(&self, schema: &str) -> Reads {
        vec![
            (SCHEMAS, vec![]),
            (TABLESPACES, vec![]),
            (GRANTEES, vec![]),
            (DATA_TYPES, vec![schema.to_owned()]),
            (SERVER, vec![]),
        ]
    }

    fn table_reads(&self, schema: &str, name: &str) -> Reads {
        [
            table::TABLE,
            table::COLUMNS,
            table::CONSTRAINTS,
            table::CONSTRAINT_COLUMNS,
            table::PERIODS,
            GRANTS,
        ]
        .into_iter()
        .map(|sql| (sql, vec![schema.to_owned(), name.to_owned()]))
        .collect()
    }

    fn table_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> TableDef {
        let grants = grant_list(rows.get(5).map_or(&[], Vec::as_slice), &TABLE_PRIVILEGES);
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
            exact("DECIMAL", "10", "0"),
            exact("DECIMAL", "12", "2"),
            sized("VARCHAR", "40"),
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
                "CHARACTER"
                    | "CHAR"
                    | "VARCHAR"
                    | "GRAPHIC"
                    | "VARGRAPHIC"
                    | "BINARY"
                    | "VARBINARY"
                    | "CLOB"
                    | "BLOB"
                    | "DBCLOB"
            ),
            precision: matches!(data_type, "DECIMAL" | "DECFLOAT" | "TIMESTAMP"),
            scale: data_type == "DECIMAL",
            ..TypeModifiers::default()
        }
    }

    fn create_table(&self, def: &TableDef, quote: Quote) -> Vec<String> {
        let mut statements = table::create(def, quote);
        let object = format!("TABLE {}", ddl::qualified(&def.schema, &def.name, quote));
        statements.extend(alter_grants(&object, &[], &def.grants, quote));
        statements
    }

    fn alter_table(&self, old: &TableDef, new: &TableDef, quote: Quote) -> Vec<String> {
        let mut statements = table::alter(old, new, quote);
        let object = format!("TABLE {}", ddl::qualified(&old.schema, &new.name, quote));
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

    fn index_options(&self) -> &'static [ObjectOption] {
        INDEX_OPTIONS
    }

    fn index_features(&self) -> IndexFeatures {
        IndexFeatures {
            method: "Type",
            method_hint: "A CLUSTER index keeps the table's rows in its order.",
            default_method: "REGULAR",
            tablespace: None,
            include: true,
            comment: true,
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

    fn index_def(
        &self,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
    ) -> Option<IndexDef> {
        let row = rows.first()?.first()?;
        let parts = rows.get(1).map_or(&[][..], Vec::as_slice);
        let columns = parts
            .iter()
            .filter(|row| text(row, 1) != "I")
            .map(|row| {
                let expression = text(row, 2);
                IndexColumn {
                    expression: !expression.is_empty(),
                    name: match expression.is_empty() {
                        true => text(row, 0),
                        false => expression,
                    },
                    descending: text(row, 1) == "D",
                }
            })
            .collect();
        Some(IndexDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            table: table.to_owned(),
            unique: text(row, 0) != "D",
            method: match text(row, 1).as_str() {
                "CLUS" => "CLUSTER".into(),
                _ => "REGULAR".into(),
            },
            columns,
            include: parts
                .iter()
                .filter(|row| text(row, 1) == "I")
                .map(|row| text(row, 0))
                .collect(),
            comment: text(row, 2),
            options: index_options(row, 3),
            ..IndexDef::default()
        })
    }

    fn create_index(&self, def: &IndexDef, quote: Quote) -> Vec<String> {
        let columns: Vec<String> = def
            .columns
            .iter()
            .map(|column| {
                let name = match column.expression {
                    true => column.name.clone(),
                    false => ddl::name(&column.name, quote),
                };
                match column.descending {
                    true => format!("{name} DESC"),
                    false => name,
                }
            })
            .collect();
        let unique = if def.unique { "UNIQUE " } else { "" };
        let index = ddl::qualified(&def.schema, &def.name, quote);
        let mut statement = format!(
            "CREATE {unique}INDEX {index} ON {} ({})",
            ddl::qualified(&def.schema, &def.table, quote),
            columns.join(", ")
        );
        if def.unique && !def.include.is_empty() {
            let include: Vec<String> = def.include.iter().map(|c| ddl::name(c, quote)).collect();
            statement.push_str(&format!(" INCLUDE ({})", include.join(", ")));
        }
        if def.method == "CLUSTER" {
            statement.push_str(" CLUSTER");
        }
        statement.push_str(&index_clauses(&def.options));
        let mut statements = vec![statement];
        if !def.comment.trim().is_empty() {
            statements.push(comment_on("INDEX", &index, def.comment.trim()));
        }
        statements
    }

    /// Renamed, compressed or not, or commented.
    fn alter_index(&self, old: &IndexDef, new: &IndexDef, _: &str, quote: Quote) -> Vec<String> {
        let mut statements = Vec::new();
        let compress = |def: &IndexDef| def.options.get("compress").cloned().unwrap_or_default();
        if compress(old) != compress(new) {
            let compressed = if compress(new) == "YES" { "YES" } else { "NO" };
            statements.push(format!(
                "ALTER INDEX {} COMPRESS {compressed}",
                ddl::qualified(&old.schema, &old.name, quote)
            ));
        }
        if old.name != new.name {
            statements.push(format!(
                "RENAME INDEX {} TO {}",
                ddl::qualified(&old.schema, &old.name, quote),
                ddl::name(&new.name, quote)
            ));
        }
        if old.comment.trim() != new.comment.trim() {
            let index = ddl::qualified(&old.schema, &new.name, quote);
            statements.push(comment_on("INDEX", &index, new.comment.trim()));
        }
        statements
    }

    fn drop_index(&self, schema: &str, _table: &str, name: &str, quote: Quote) -> String {
        format!("DROP INDEX {}", ddl::qualified(schema, name, quote))
    }

    fn new_view_source(&self) -> &'static str {
        "AS\nSELECT * FROM SYSIBM.SYSDUMMY1"
    }

    fn view_reads(&self, schema: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), name.to_owned()];
        vec![
            (VIEW, named.clone()),
            (GRANTS, named.clone()),
            (COMMENT, named),
        ]
    }

    /// The statement Db2 kept, to run as CREATE OR REPLACE; an MQT's as it
    /// is, as it is made again.
    fn view_def(
        &self,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Option<ViewDef> {
        let row = rows.first()?.first()?;
        let materialized = text(row, 1) == "1";
        let made = text(row, 0).trim().to_owned();
        let source = match materialized {
            true => made,
            false => made_by(&made, "CREATE OR REPLACE"),
        };
        Some(ViewDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            source,
            comment: rows
                .get(2)
                .and_then(|rows| rows.first())
                .map(|row| text(row, 0))
                .unwrap_or_default(),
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
        let kind = if materialized { "TABLE" } else { "VIEW" };
        let mut statements = vec![format!("CREATE {kind} {view} {source}")];
        if !comment.trim().is_empty() {
            statements.push(comment_on("TABLE", &view, comment.trim()));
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
            statements.push(match renamed {
                true => named_after(source, "VIEW", &view),
                false => source.to_owned(),
            });
        }
        if renamed {
            statements.push(self.drop_view(&old.schema, &old.name, false, quote));
        }
        let granted: &[Grant] = if renamed { &[] } else { &old.grants };
        statements.extend(alter_grants(
            &format!("TABLE {view}"),
            granted,
            &new.grants,
            quote,
        ));
        if new.comment.trim() != old.comment.trim() || (renamed && !new.comment.trim().is_empty()) {
            statements.push(comment_on("TABLE", &view, new.comment.trim()));
        }
        statements
    }

    /// An MQT is a table.
    fn drop_view(&self, schema: &str, name: &str, materialized: bool, quote: Quote) -> String {
        let kind = if materialized { "TABLE" } else { "VIEW" };
        format!("DROP {kind} {}", ddl::qualified(schema, name, quote))
    }

    fn drop_table(&self, schema: &str, name: &str, quote: Quote) -> String {
        format!("DROP TABLE {}", ddl::qualified(schema, name, quote))
    }

    fn new_trigger_body(&self, _kind: Kind, schema: &str, table: &str, quote: Quote) -> String {
        let table = match table.is_empty() {
            true => TABLE_PLACEHOLDER.to_owned(),
            false => ddl::qualified(schema, table, quote),
        };
        format!(
            "NO CASCADE BEFORE INSERT ON {table}\nREFERENCING NEW AS N\nFOR EACH ROW\nBEGIN ATOMIC\n  -- SET N.<column> = …;\nEND"
        )
    }

    fn trigger_reads(&self, _kind: Kind, schema: &str, _table: &str, name: &str) -> Reads {
        vec![(TRIGGER, vec![schema.to_owned(), name.to_owned()])]
    }

    /// What follows its name in the statement Db2 kept.
    fn trigger_def(
        &self,
        _kind: Kind,
        schema: &str,
        table: &str,
        name: &str,
        rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Option<TriggerDef> {
        let made = text(rows.first()?.first()?, 0);
        let (_, end) = name_after(&made, "TRIGGER")?;
        Some(TriggerDef {
            schema: schema.to_owned(),
            table: table.to_owned(),
            name: name.to_owned(),
            body: made[end..].trim().to_owned(),
        })
    }

    fn create_trigger(&self, _kind: Kind, def: &TriggerDef, quote: Quote) -> String {
        format!(
            "CREATE OR REPLACE TRIGGER {} {}",
            ddl::qualified(&def.schema, &def.name, quote),
            def.body.trim()
        )
    }

    /// Db2 renames no trigger: a renamed one is made under its new name and
    /// the old one dropped.
    fn alter_trigger(
        &self,
        kind: Kind,
        old: &TriggerDef,
        new: &TriggerDef,
        quote: Quote,
    ) -> Vec<String> {
        let mut statements = Vec::new();
        if old.name != new.name || old.body.trim() != new.body.trim() {
            statements.push(self.create_trigger(kind, new, quote));
        }
        if old.name != new.name {
            statements.push(self.drop_trigger(kind, &old.schema, &old.table, &old.name, quote));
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
        match folder {
            Folder::Procedures => Some(
                "(IN P_ID INTEGER)\nLANGUAGE SQL\nBEGIN\n  -- statements, each ending with ;\nEND",
            ),
            Folder::Functions => Some(
                "(P_VALUE INTEGER)\nRETURNS INTEGER\nLANGUAGE SQL\nDETERMINISTIC\nNO EXTERNAL ACTION\nRETURN P_VALUE",
            ),
            _ => None,
        }
    }

    fn routine_reads(&self, schema: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), name.to_owned()];
        vec![
            (ROUTINE, named.clone()),
            (ROUTINE_GRANTS, named.clone()),
            (SOURCED, named),
        ]
    }

    /// An SQL routine's statement, run as CREATE OR REPLACE, or a sourced
    /// function's, made from the catalog; external ones keep none.
    fn routine_def(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        _quote: Quote,
    ) -> Result<RoutineDef, String> {
        let row = rows
            .first()
            .and_then(|rows| rows.first())
            .ok_or_else(|| format!("{} {schema}.{name} no longer exists.", folder.singular()))?;
        let sourced = rows.get(2).and_then(|rows| rows.first()).map(|row| {
            let base = name.split('(').next().unwrap_or(name);
            let source = text(row, 2);
            let (source_schema, source) = source.split_once('.').unwrap_or(("", &source));
            format!(
                "CREATE OR REPLACE FUNCTION {}({})\nRETURNS {}\nSOURCE {}",
                ddl::qualified(schema, base, Quote::Needed),
                text(row, 0),
                text(row, 1),
                routine_name(source_schema, source, Quote::Needed)
            )
        });
        let made = match sourced {
            Some(sourced) => sourced,
            None => text(row, 0),
        };
        if made.trim().is_empty() {
            return Err(format!(
                "{} {schema}.{name} is external, written in {}: Db2 keeps no statement of it.",
                folder.singular(),
                text(row, 2).trim()
            ));
        }
        Ok(RoutineDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            procedure: folder == Folder::Procedures,
            source: made_by(&made, "CREATE OR REPLACE"),
            comment: text(row, 1),
            grants: grant_list(rows.get(1).map_or(&[], Vec::as_slice), &ROUTINE_PRIVILEGES),
            privileges: &ROUTINE_PRIVILEGES,
            ..RoutineDef::default()
        })
    }

    fn create_routine(
        &self,
        folder: Folder,
        schema: &str,
        name: &str,
        source: &str,
        quote: Quote,
    ) -> Vec<String> {
        vec![format!(
            "CREATE {} {} {}",
            self.routine_kind(folder),
            ddl::qualified(schema, name, quote),
            source.trim()
        )]
    }

    fn alter_routine(&self, old: &RoutineDef, new: &RoutineDef, quote: Quote) -> Vec<String> {
        let mut statements = Vec::new();
        if old.source.trim() != new.source.trim() {
            statements.push(new.source.trim().to_owned());
        }
        let kind = if new.procedure {
            "PROCEDURE"
        } else {
            "FUNCTION"
        };
        let object = format!("{kind} {}", routine_name(&old.schema, &new.name, quote));
        statements.extend(alter_grants(&object, &old.grants, &new.grants, quote));
        if old.comment.trim() != new.comment.trim() {
            statements.push(comment_on(
                kind,
                &routine_name(&old.schema, &new.name, quote),
                new.comment.trim(),
            ));
        }
        statements
    }

    fn drop_routine(&self, folder: Folder, schema: &str, name: &str, quote: Quote) -> String {
        format!(
            "DROP {} {}",
            self.routine_kind(folder),
            routine_name(schema, name, quote)
        )
    }

    fn has_sequences(&self) -> bool {
        true
    }

    fn sequence_features(&self) -> SequenceFeatures {
        SequenceFeatures {
            data_types: &["INTEGER", "SMALLINT", "BIGINT", "DECIMAL"],
            retypes: false,
            alters_start: false,
            owned_by: false,
            caches_none: true,
        }
    }

    fn sequence_reads(&self, schema: &str, name: &str) -> Reads {
        let named = vec![schema.to_owned(), name.to_owned()];
        vec![(SEQUENCE, named.clone()), (SEQUENCE_GRANTS, named)]
    }

    fn sequence_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SequenceDef> {
        let row = rows.first()?.first()?;
        let grants = grant_list(rows.get(1).map_or(&[], Vec::as_slice), &SEQUENCE_PRIVILEGES);
        Some(SequenceDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            data_type: text(row, 0),
            start: text(row, 1),
            increment: text(row, 2),
            minimum: text(row, 3),
            maximum: text(row, 4),
            cycle: text(row, 5) == "Y",
            cache: match text(row, 6).as_str() {
                "1" => "0".into(),
                cache => cache.to_owned(),
            },
            current: text(row, 7),
            comment: text(row, 8),
            grants,
            ..SequenceDef::default()
        })
    }

    fn create_sequence(&self, def: &SequenceDef, quote: Quote) -> Vec<String> {
        let object = ddl::qualified(&def.schema, &def.name, quote);
        let mut create = vec![format!("CREATE SEQUENCE {object}")];
        if !def.data_type.trim().is_empty() {
            create.push(format!("AS {}", def.data_type.trim()));
        }
        create.extend(sequence_options(def, true));
        let mut statements = vec![create.join("\n    ")];
        if !def.comment.trim().is_empty() {
            statements.push(comment_on("SEQUENCE", &object, def.comment.trim()));
        }
        statements.extend(alter_grants(
            &format!("SEQUENCE {object}"),
            &[],
            &def.grants,
            quote,
        ));
        statements
    }

    fn alter_sequence(
        &self,
        old: &SequenceDef,
        new: &SequenceDef,
        quote: Quote,
    ) -> Result<Vec<String>, String> {
        if old.name != new.name {
            return Err("Db2 renames no sequence: make a new one.".into());
        }
        let object = ddl::qualified(&old.schema, &old.name, quote);
        let before = sequence_options(old, false);
        let mut changed: Vec<String> = sequence_options(new, false)
            .into_iter()
            .filter(|o| !before.contains(o))
            .collect();
        if !new.restart.trim().is_empty() {
            changed.push(format!("RESTART WITH {}", new.restart.trim()));
        }
        let mut statements = Vec::new();
        if !changed.is_empty() {
            statements.push(format!("ALTER SEQUENCE {object} {}", changed.join(" ")));
        }
        if old.comment.trim() != new.comment.trim() {
            statements.push(comment_on("SEQUENCE", &object, new.comment.trim()));
        }
        statements.extend(alter_grants(
            &format!("SEQUENCE {object}"),
            &old.grants,
            &new.grants,
            quote,
        ));
        Ok(statements)
    }

    fn drop_sequence(&self, schema: &str, name: &str, quote: Quote) -> String {
        format!("DROP SEQUENCE {}", ddl::qualified(schema, name, quote))
    }

    fn synonym_parts(&self) -> &'static [&'static str] {
        &["Schema", "Object"]
    }

    fn synonym_reads(&self, schema: &str, name: &str) -> Reads {
        vec![(ALIAS, vec![schema.to_owned(), name.to_owned()])]
    }

    fn synonym_def(&self, schema: &str, name: &str, rows: &[Vec<Row>]) -> Option<SynonymDef> {
        let row = rows.first()?.first()?;
        Some(SynonymDef {
            schema: schema.to_owned(),
            name: name.to_owned(),
            target: vec![text(row, 0), text(row, 1)],
            kind: text(row, 2),
            ..SynonymDef::default()
        })
    }

    fn create_synonym(&self, def: &SynonymDef, quote: Quote) -> Vec<String> {
        let target = match def.target.as_slice() {
            [schema, object] => ddl::qualified(schema, object, quote),
            [object] => ddl::name(object, quote),
            _ => String::new(),
        };
        let kind = match def.kind.as_str() {
            "" => String::new(),
            kind => format!("{kind} "),
        };
        vec![format!(
            "CREATE OR REPLACE ALIAS {} FOR {kind}{target}",
            ddl::qualified(&def.schema, &def.name, quote)
        )]
    }

    fn alter_synonym(&self, old: &SynonymDef, new: &SynonymDef, quote: Quote) -> Vec<String> {
        let mut statements = self.create_synonym(new, quote);
        if old.name != new.name {
            statements.push(self.drop_synonym(&old.schema, &old.name, quote));
        }
        statements
    }

    /// An alias of a sequence or module is dropped FOR it; which it is is
    /// looked up as it is dropped.
    fn drop_synonym(&self, schema: &str, name: &str, quote: Quote) -> String {
        let (s, n) = (ddl::literal(schema), ddl::literal(name));
        let dropped = ddl::literal(&format!(
            "DROP ALIAS {}",
            ddl::qualified(schema, name, quote)
        ));
        format!(
            "BEGIN
  DECLARE KIND VARCHAR(16) DEFAULT '';
  IF EXISTS (SELECT 1 FROM SYSCAT.SEQUENCES WHERE SEQSCHEMA = {s} AND SEQNAME = {n} AND SEQTYPE = 'A') THEN
    SET KIND = ' FOR SEQUENCE';
  ELSEIF EXISTS (SELECT 1 FROM SYSCAT.MODULES WHERE MODULESCHEMA = {s} AND MODULENAME = {n} AND MODULETYPE = 'A') THEN
    SET KIND = ' FOR MODULE';
  END IF;
  EXECUTE IMMEDIATE {dropped} || KIND;
END"
        )
    }

    fn privileges(&self, folder: Folder) -> &'static [Privilege] {
        match folder {
            Folder::Views => &VIEW_PRIVILEGES,
            Folder::Procedures | Folder::Functions => &ROUTINE_PRIVILEGES,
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

    fn all_column_grant_list(&self, rows: &[Row]) -> Vec<ColumnPrivilege> {
        rows.iter().filter_map(ColumnPrivilege::from_row).collect()
    }

    /// GRANT names the columns; REVOKE takes a privilege off all of them,
    /// so the ones kept are granted again.
    fn alter_column_grants(
        &self,
        schema: &str,
        table: &str,
        grantee: &str,
        old: &[ColumnGrant],
        new: &[ColumnGrant],
        quote: Quote,
    ) -> Vec<String> {
        let object = ddl::qualified(schema, table, quote);
        let who = match grantee {
            "PUBLIC" => grantee.to_owned(),
            _ => ddl::name(grantee, quote),
        };
        let columns = |list: &[ColumnGrant], privilege: Privilege, option: Option<bool>| {
            list.iter()
                .filter(|c| {
                    c.privileges
                        .get(&privilege)
                        .is_some_and(|with| option.is_none_or(|o| o == *with))
                })
                .map(|c| ddl::name(&c.column, quote))
                .collect::<Vec<_>>()
        };
        let mut statements = Vec::new();
        for privilege in COLUMN_PRIVILEGES {
            let before = columns(old, privilege, None);
            let after = columns(new, privilege, None);
            let keyword = privilege.keyword();
            let options_changed =
                columns(old, privilege, Some(true)) != columns(new, privilege, Some(true));
            if before == after && !options_changed {
                continue;
            }
            if !before.is_empty() {
                statements.push(format!("REVOKE {keyword} ON TABLE {object} FROM {who}"));
            }
            for option in [false, true] {
                let granted = columns(new, privilege, Some(option));
                if !granted.is_empty() {
                    let with = if option { " WITH GRANT OPTION" } else { "" };
                    statements.push(format!(
                        "GRANT {keyword} ({}) ON TABLE {object} TO {who}{with}",
                        granted.join(", ")
                    ));
                }
            }
        }
        statements
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_after_a_word() {
        assert_eq!(
            named_after(
                "CREATE TRIGGER HYDRO.\"A b\" AFTER INSERT ON T",
                "TRIGGER",
                "HYDRO.C"
            ),
            "CREATE TRIGGER HYDRO.C AFTER INSERT ON T"
        );
        let made = "create trigger hydro.alert_number no cascade before insert on hydro.alerts";
        let (_, end) = name_after(made, "TRIGGER").unwrap();
        assert_eq!(&made[end..], " no cascade before insert on hydro.alerts");
    }

    #[test]
    fn made_again_with_or_without_replace() {
        let view = "-- levels\ncreate or replace view hydro.v as select 1 from t";
        assert_eq!(
            made_by(view, "CREATE"),
            "-- levels\nCREATE view hydro.v as select 1 from t"
        );
        assert_eq!(
            made_by("CREATE VIEW V AS SELECT 1", "CREATE OR REPLACE"),
            "CREATE OR REPLACE VIEW V AS SELECT 1"
        );
    }

    #[test]
    fn execute_revoked_with_restrict() {
        let granted = vec![Grant {
            grantee: "HYDRO_READERS".into(),
            privileges: [(Privilege::Execute, false)].into(),
        }];
        assert_eq!(
            alter_grants(
                "FUNCTION HYDRO.CM_TO_M(DECIMAL())",
                &granted,
                &[],
                Quote::Needed
            ),
            ["REVOKE EXECUTE ON FUNCTION HYDRO.CM_TO_M(DECIMAL()) FROM HYDRO_READERS RESTRICT"]
        );
    }

    #[test]
    fn functions_dropped_by_their_signature() {
        assert_eq!(
            Db2.drop_routine(
                Folder::Functions,
                "HYDRO",
                "CM_TO_M(DECIMAL)",
                Quote::Needed
            ),
            "DROP FUNCTION HYDRO.CM_TO_M(DECIMAL())"
        );
        assert_eq!(
            routine_name("HYDRO", "MAX(HYDRO.LEVEL_CM, DECFLOAT(16))", Quote::Needed),
            "HYDRO.MAX(HYDRO.LEVEL_CM, DECFLOAT(16))"
        );
        assert_eq!(routine_name("HYDRO", "NOW()", Quote::Needed), "HYDRO.NOW()");
    }
}
