//! Script Object for Oracle. CREATE is the DDL DBMS_METADATA writes, with
//! names quoted as the options say; the other scripts are WDS's own.

use super::{DATA_COLUMNS, Oracle, ddl};
use crate::scripts::{Command, Reads, ScriptOptions, Scripted, Scripts, Verb};
use crate::server_script::ServerKind;
use crate::tree::text;
use crate::{Folder, Quote, Row};

use Verb::*;

const DATA: &[Verb] = &[SelectAll, Select, Insert, Update, Delete];
const PRIVILEGES: &[Verb] = &[Grant, Revoke];
const RUN: &[Verb] = &[Execute, ExecuteBind];
const REPLACED: &[Verb] = &[Create, CreateOrReplace, Drop];

impl Scripts for Oracle {
    fn commands(&self, folder: Folder) -> &'static [Command] {
        const DROP: &[Command] = &[Command::confirmed("Drop")];
        match folder {
            Folder::DatabaseLinks | Folder::Directories | Folder::Profiles | Folder::Jobs => DROP,
            _ => &[],
        }
    }

    /// The DROP Script Object writes; it reads nothing.
    fn command(&self, object: &Scripted, _: &Command, quote: crate::Quote) -> String {
        let o = ScriptOptions {
            quote,
            qualify: true,
            indent: 2,
            drop_first: false,
            conditional_drop: false,
            grants: false,
            format_select: false,
        };
        self.script(object, Verb::Drop, &[], &o)
            .map(|statements| statements.join("\n"))
            .unwrap_or_default()
    }

    fn menu(&self, folder: Option<Folder>) -> &'static [&'static [Verb]] {
        match folder {
            None => &[&[Create, Drop]],
            Some(Folder::Tables) => &[DATA, &[Create, CreateFull, Alter, Drop], PRIVILEGES],
            Some(Folder::Views) => &[&[SelectAll, Select], REPLACED, PRIVILEGES],
            Some(Folder::MaterializedViews) => &[&[SelectAll, Select], &[Create, Drop], PRIVILEGES],
            Some(Folder::SystemTables | Folder::SystemViews) => &[&[SelectAll, Select], &[Create]],
            Some(Folder::Procedures | Folder::Functions) => &[REPLACED, RUN, PRIVILEGES],
            Some(Folder::Packages | Folder::Datatypes | Folder::Operators) => {
                &[REPLACED, PRIVILEGES]
            }
            Some(Folder::Triggers | Folder::Synonyms | Folder::Directories) => &[REPLACED],
            Some(Folder::Profiles | Folder::Jobs) => &[&[Create, Drop]],
            Some(Folder::Sequences) => &[&[Create, Alter, Drop], PRIVILEGES],
            Some(
                Folder::Indexes
                | Folder::Constraints
                | Folder::Domains
                | Folder::Tablespaces
                | Folder::DatabaseLinks,
            ) => &[&[Create, Drop]],
            Some(Folder::Processes) => &[&[Drop]],
            _ => &[],
        }
    }

    fn scripted(&self, folder: Option<Folder>) -> &'static [Verb] {
        match folder {
            None
            | Some(
                Folder::Indexes
                | Folder::Constraints
                | Folder::Domains
                | Folder::Tablespaces
                | Folder::DatabaseLinks,
            ) => &[Create, Drop],
            Some(Folder::SystemTables | Folder::SystemViews) => &[SelectAll, Select, Create],
            Some(Folder::Tables) => &[
                SelectAll, Select, Insert, Update, Delete, Create, CreateFull, Alter, Drop, Grant,
                Revoke,
            ],
            Some(Folder::Views) => &[
                SelectAll,
                Select,
                Create,
                CreateOrReplace,
                Drop,
                Grant,
                Revoke,
            ],
            Some(Folder::MaterializedViews) => &[SelectAll, Select, Create, Drop, Grant, Revoke],
            Some(Folder::Procedures | Folder::Functions) => &[
                Create,
                CreateOrReplace,
                Drop,
                Execute,
                ExecuteBind,
                Grant,
                Revoke,
            ],
            Some(Folder::Packages | Folder::Datatypes | Folder::Operators) => {
                &[Create, CreateOrReplace, Drop, Grant, Revoke]
            }
            Some(Folder::Triggers | Folder::Synonyms | Folder::Directories) => REPLACED,
            Some(Folder::Profiles | Folder::Jobs) => &[Create, Drop],
            Some(Folder::Sequences) => &[Create, Alter, Drop, Grant, Revoke],
            Some(Folder::Processes) => &[Drop],
            _ => &[],
        }
    }

    fn reads(&self, object: &Scripted, verb: Verb, o: &ScriptOptions) -> Reads {
        plan(object.folder, verb, o)
            .into_iter()
            .map(|read| read.query(object, verb, o))
            .collect()
    }

    fn script(
        &self,
        object: &Scripted,
        verb: Verb,
        rows: &[Vec<Row>],
        o: &ScriptOptions,
    ) -> Result<Vec<String>, String> {
        let Scripted {
            folder,
            schema,
            name,
            table,
        } = object;
        let plan = plan(*folder, verb, o);
        let rows_of = |read: Read| -> &[Row] {
            plan.iter()
                .position(|r| *r == read)
                .and_then(|ix| rows.get(ix))
                .map_or(&[][..], Vec::as_slice)
        };
        let own = |object: &str| named(schema, object, o);
        let Some(folder) = folder else {
            return Ok(match verb {
                Drop => vec![ddl::drop_schema(schema, o.quote)],
                _ => {
                    let created = first(rows_of(Read::Ddl))
                        .map(|user| password_left_out(&user))
                        .unwrap_or_else(|| ddl::create_schema(schema, o.quote));
                    vec![requoted(&created, o.quote)]
                }
            });
        };
        let kind = drop_kind(*folder, schema);
        let dropped = || match folder {
            Folder::Constraints => format!(
                "ALTER TABLE {} DROP CONSTRAINT {}",
                own(table),
                ddl::name(name, o.quote)
            ),
            Folder::Tablespaces | Folder::Directories | Folder::Profiles => {
                format!("DROP {kind} {}", ddl::name(name, o.quote))
            }
            Folder::Jobs => format!(
                "BEGIN\n{}DBMS_SCHEDULER.DROP_JOB({});\nEND;",
                " ".repeat(o.indent),
                literal(&own(name))
            ),
            // Only its owner drops a link, by its name with its domain.
            Folder::DatabaseLinks => format!("DROP {kind} {name}"),
            _ => {
                let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
                let named = match folder {
                    _ if schema == "PUBLIC" => ddl::name(name, o.quote),
                    _ => own(name),
                };
                format!("DROP {kind} {exists}{named}")
            }
        };
        let gone = || format!("{} {schema}.{name} no longer exists.", folder.singular());
        match (folder, verb) {
            (Folder::Processes, _) => {
                return Ok(vec![format!(
                    "ALTER SYSTEM KILL SESSION '{}' IMMEDIATE",
                    session_id(name)?
                )]);
            }
            (_, Drop) => return Ok(vec![dropped()]),
            (_, SelectAll | Select | Insert | Update | Delete | Alter) if table_like(*folder) => {
                let columns = columns(rows_of(Read::Columns));
                if columns.is_empty() {
                    return Err(gone());
                }
                return Ok(vec![dml(&own(name), &columns, verb, o)]);
            }
            (Folder::Sequences, Alter) => {
                let row = rows_of(Read::Sequence).first().ok_or_else(gone)?;
                return Ok(vec![alter_sequence(&own(name), row)]);
            }
            (_, Grant | Revoke) => {
                let grants = Grants::of(rows_of(Read::Grants));
                return Ok(match verb {
                    Grant => grants.granted(&own(name), o.quote),
                    _ => grants.revoked(&own(name), o.quote),
                });
            }
            (_, Execute | ExecuteBind) => {
                let routine = Routine {
                    name: own(name),
                    function: *folder == Folder::Functions,
                    rows: rows_of(Read::Routine)
                        .first()
                        .is_some_and(|row| text(row, 0) == "YES"),
                    arguments: arguments(rows_of(Read::Arguments)),
                };
                return Ok(vec![match verb {
                    Execute => routine.execute(o),
                    _ => routine.execute_bind(o),
                }]);
            }
            _ => {}
        }
        if *folder == Folder::Directories {
            let path = first(rows_of(Read::Directory)).ok_or_else(gone)?;
            let replace = if verb == CreateOrReplace {
                "OR REPLACE "
            } else {
                ""
            };
            let mut statements = Vec::new();
            if o.drop_first && verb != CreateOrReplace {
                statements.push(dropped());
            }
            statements.push(format!(
                "CREATE {replace}DIRECTORY {} AS {}",
                ddl::name(name, o.quote),
                literal(&path)
            ));
            return Ok(statements);
        }
        // CREATE, CREATE OR REPLACE and CREATE (Full).
        let created = first(rows_of(Read::Ddl))
            .map(|ddl| password_left_out(&ddl))
            .ok_or_else(gone)?;
        // What a domain gives a column has no DDL of its own.
        if created.eq_ignore_ascii_case("begin NULL; end;") {
            return Err(format!(
                "{} {schema}.{name} comes with its column's domain; script the domain.",
                folder.singular()
            ));
        }
        let mut statements = Vec::new();
        if o.drop_first && verb != CreateOrReplace {
            statements.push(dropped());
        }
        let replaces = verb == CreateOrReplace;
        statements.extend(created_statements(&created, replaces, o.quote));
        if let Some(body) = first(rows_of(Read::Body)) {
            statements.extend(created_statements(&body, replaces, o.quote));
        }
        if verb == CreateFull {
            for read in [Read::Indexes, Read::Logs, Read::Triggers] {
                for row in rows_of(read) {
                    statements.extend(created_statements(&text(row, 0), false, o.quote));
                }
            }
            statements.extend(comments(&own(name), *folder, rows_of(Read::Comments), o));
        }
        if verb == CreateFull || (o.grants && verb != Drop) {
            statements.extend(Grants::of(rows_of(Read::Grants)).granted(&own(name), o.quote));
        }
        Ok(statements)
    }

    fn server_kinds(&self) -> &'static [ServerKind] {
        SERVER_KINDS
    }

    fn dependency_reads(&self, _database: &str, schema: Option<&str>) -> Reads {
        let schema = schema.unwrap_or_default().to_owned();
        vec![(
            DEPENDENCIES,
            vec![schema.clone(), schema.clone(), schema.clone(), schema],
        )]
    }
}

/// What uses what: the dictionary's dependencies, a package body standing
/// for its package, and the foreign keys, which Oracle writes in the table.
/// Takes the schema four times, empty for all of them.
const DEPENDENCIES: &str = "\
select d.owner, d.name, d.referenced_owner, d.referenced_name, ''
from all_dependencies d
where d.referenced_type <> 'NON-EXISTENT' and (? is null or d.owner = ?)
  and not (d.owner = d.referenced_owner and d.name = d.referenced_name)
union all
select c.owner, c.table_name, r.owner, r.table_name, ''
from all_constraints c
join all_constraints r on r.owner = c.r_owner and r.constraint_name = c.r_constraint_name
where c.constraint_type = 'R' and (? is null or c.owner = ?)";

/// What a script reads, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// The object's DDL, or its package's or type's specification.
    Ddl,
    /// A package's or type's body.
    Body,
    Columns,
    Indexes,
    /// A table's materialized view log.
    Logs,
    Triggers,
    Comments,
    Grants,
    Sequence,
    Arguments,
    /// Whether a function returns rows.
    Routine,
    /// A directory's path.
    Directory,
}

fn plan(folder: Option<Folder>, verb: Verb, o: &ScriptOptions) -> Vec<Read> {
    let Some(folder) = folder else {
        return match verb {
            Drop => vec![],
            _ => vec![Read::Ddl],
        };
    };
    match verb {
        Drop => vec![],
        _ if folder == Folder::Processes => vec![],
        SelectAll | Select | Insert | Update | Delete | Alter if table_like(folder) => {
            vec![Read::Columns]
        }
        Alter => vec![Read::Sequence],
        Grant | Revoke => vec![Read::Grants],
        Execute | ExecuteBind => vec![Read::Arguments, Read::Routine],
        // DBMS_METADATA leaves out Oracle's own directories.
        _ if folder == Folder::Directories => vec![Read::Directory],
        _ => {
            let mut reads = vec![Read::Ddl];
            if matches!(folder, Folder::Packages | Folder::Datatypes) {
                reads.push(Read::Body);
            }
            if verb == CreateFull {
                reads.extend([Read::Indexes, Read::Logs, Read::Triggers, Read::Comments]);
            }
            let granted = !matches!(
                folder,
                Folder::Indexes
                    | Folder::Constraints
                    | Folder::Triggers
                    | Folder::Synonyms
                    | Folder::Domains
                    | Folder::Tablespaces
                    | Folder::DatabaseLinks
                    | Folder::SystemTables
                    | Folder::SystemViews
                    | Folder::Directories
                    | Folder::Profiles
                    | Folder::Jobs
            );
            if granted && (verb == CreateFull || o.grants) {
                reads.push(Read::Grants);
            }
            reads
        }
    }
}

impl Read {
    fn query(
        self,
        object: &Scripted,
        verb: Verb,
        o: &ScriptOptions,
    ) -> (&'static str, Vec<String>) {
        let Scripted {
            folder,
            schema,
            name,
            ..
        } = object;
        let flag = |on: bool| if on { "1" } else { "0" }.to_owned();
        let (emit, full) = (flag(o.qualify), flag(verb == CreateFull));
        let pair = vec![schema.clone(), name.clone()];
        match self {
            Read::Ddl => {
                let (kind, schema) = match folder {
                    None => ("USER", String::new()),
                    Some(Folder::Tablespaces) => ("TABLESPACE", String::new()),
                    Some(Folder::Directories) => ("DIRECTORY", String::new()),
                    Some(Folder::Profiles) => ("PROFILE", String::new()),
                    Some(folder) => (metadata_kind(*folder), schema.clone()),
                };
                (DDL, vec![kind.into(), schema, name.clone(), emit, full])
            }
            Read::Body => {
                let kind = match folder {
                    Some(Folder::Packages) => "PACKAGE_BODY",
                    _ => "TYPE_BODY",
                };
                (
                    DDL,
                    vec![kind.into(), schema.clone(), name.clone(), emit, full],
                )
            }
            Read::Columns => (DATA_COLUMNS, pair),
            Read::Indexes => (INDEX_DDL, vec![emit, full, schema.clone(), name.clone()]),
            Read::Logs => (LOG_DDL, vec![emit, full, schema.clone(), name.clone()]),
            Read::Triggers => (TRIGGER_DDL, vec![emit, full, schema.clone(), name.clone()]),
            Read::Comments => (COMMENTS, pair),
            Read::Grants => (GRANTS, pair),
            Read::Sequence => (SEQUENCE, pair),
            Read::Arguments => (ARGUMENTS, pair),
            Read::Routine => (ROUTINE, pair),
            Read::Directory => (DIRECTORY, vec![name.clone()]),
        }
    }
}

/// DBMS_METADATA's DDL of an object, without touching the session's
/// settings: by its kind, schema (NULL for none) and name, with its schema
/// (`emit` 1) and storage (`full` 1). NULL when there is no such object; a
/// constraint can be a foreign key. A vector index gets its distance by
/// default, which the dictionary does not tell.
macro_rules! with_ddl {
    ($select:literal) => {
        concat!(
            "with function ddl(k varchar2, s varchar2, n varchar2, emit number, full number) return clob is
  d clob;
  function fetched(kind varchar2) return clob is
    h number;
    t number;
    r clob;
    procedure param(name varchar2, value boolean) is
    begin
      dbms_metadata.set_transform_param(t, name, value);
    exception
      when others then null;
    end;
  begin
    h := dbms_metadata.open(kind);
    if s is not null then
      dbms_metadata.set_filter(h, 'SCHEMA', s);
    end if;
    dbms_metadata.set_filter(h, 'NAME', n);
    t := dbms_metadata.add_transform(h, 'DDL');
    param('PRETTY', true);
    param('SQLTERMINATOR', false);
    param('SEGMENT_ATTRIBUTES', full = 1);
    param('EMIT_SCHEMA', emit = 1);
    r := dbms_metadata.fetch_clob(h);
    dbms_metadata.close(h);
    return r;
  end;
begin
  d := fetched(k);
  if d is null and k = 'CONSTRAINT' then
    d := fetched('REF_CONSTRAINT');
  end if;
  -- DBMS_METADATA writes a vector index as an index of the column.
  for i in (select index_subtype from all_indexes
            where owner = s and index_name = n and index_type = 'VECTOR' and k = 'INDEX') loop
    d := replace(d, 'CREATE INDEX', 'CREATE VECTOR INDEX') || case
      when i.index_subtype like 'NEIGHBOR_PARTITIONS%' then ' ORGANIZATION NEIGHBOR PARTITIONS'
      else ' ORGANIZATION INMEMORY NEIGHBOR GRAPH' end;
  end loop;
  return d;
end;
",
            $select
        )
    };
}

/// One row: the DDL. Takes the kind, schema, name, emit and full.
const DDL: &str = with_ddl!("select ddl(?, ?, ?, ?, ?) from dual");

/// The table's indexes but its constraints', with their storage. Takes emit,
/// full, the schema and the table.
const INDEX_DDL: &str = with_ddl!(
    "select ddl('INDEX', i.owner, i.index_name, ?, ?) from all_indexes i
where i.table_owner = ? and i.table_name = ? and i.index_type <> 'LOB'
and not exists (select 1 from all_constraints c
  where c.owner = i.table_owner and c.table_name = i.table_name and c.index_name = i.index_name)
order by i.index_name"
);

/// The table's materialized view log, which a fast refresh reads. Takes
/// emit, full, the schema and the table.
const LOG_DDL: &str = with_ddl!(
    "select ddl('MATERIALIZED_VIEW_LOG', l.log_owner, l.log_table, ?, ?) from all_mview_logs l
where l.log_owner = ? and l.master = ?"
);

/// The table's triggers. Takes emit, full, the schema and the table.
const TRIGGER_DDL: &str = with_ddl!(
    "select ddl('TRIGGER', g.owner, g.trigger_name, ?, ?) from all_triggers g
where g.table_owner = ? and g.table_name = ?
order by g.trigger_name"
);

/// The table's comment (no column), then its columns': (column, comment).
const COMMENTS: &str = "\
with t as (select ? s, ? n from dual)
select column_name, comments from (
  select null column_name, c.comments, 0 ix from all_tab_comments c
  join t on c.owner = t.s and c.table_name = t.n
  where c.comments is not null
  union all
  select c.column_name, c.comments, k.column_id from all_col_comments c
  join t on c.owner = t.s and c.table_name = t.n
  join all_tab_cols k on k.owner = c.owner and k.table_name = c.table_name
    and k.column_name = c.column_name
  where c.comments is not null
)
order by ix";

/// What is granted on the object: (grantee, privilege, grantable, column),
/// the column NULL for the whole object. The DBA views, as the owner is the
/// grantor of what an administrator grants on it; without access to them the
/// ALL views, which show the owner everything granted on its objects.
const GRANTS: &str = "\
with function dba_grants_of(s varchar2, n varchar2) return clob is
  r clob;
begin
  execute immediate 'select json_arrayagg(json_array(grantee, privilege, grantable,
      column_name null on null) returning clob) from (
    select grantee, privilege, grantable, null column_name from dba_tab_privs
    where owner = :s1 and table_name = :n1
    union all
    select grantee, privilege, grantable, column_name from dba_col_privs
    where owner = :s2 and table_name = :n2)' into r using s, n, s, n;
  return r;
exception
  when others then return null;
end;
t as (select ? s, ? n from dual),
d as (
  select j.grantee, j.privilege, j.grantable, j.column_name from t,
    json_table(dba_grants_of(t.s, t.n), '$[*]' columns (
      grantee varchar2(128) path '$[0]', privilege varchar2(40) path '$[1]',
      grantable varchar2(3) path '$[2]', column_name varchar2(128) path '$[3]')) j
)
select grantee, privilege, grantable, column_name from (
  select grantee, privilege, grantable, column_name from d
  union all
  select p.grantee, p.privilege, p.grantable, null from all_tab_privs p
  join t on p.table_schema = t.s and p.table_name = t.n
  where not exists (select 1 from d)
  union all
  select p.grantee, p.privilege, p.grantable, p.column_name from all_col_privs p
  join t on p.table_schema = t.s and p.table_name = t.n
  where not exists (select 1 from d)
)
order by grantee, column_name nulls first, privilege";

const SEQUENCE: &str = "\
select increment_by, min_value, max_value, cycle_flag, order_flag, cache_size
from all_sequences where sequence_owner = ? and sequence_name = ?";

/// A standalone routine's arguments, its result first: (name, IN/OUT/IN/OUT,
/// type, PL/SQL type, the type's owner and name).
const ARGUMENTS: &str = "\
select argument_name, in_out, data_type, pls_type, type_owner, type_name from all_arguments
where owner = ? and object_name = ? and package_name is null and data_level = 0
and data_type is not null
order by position";

/// One row: the directory's path. Takes its name.
const DIRECTORY: &str = "select directory_path from all_directories where directory_name = ?";

/// One row: whether the function is pipelined.
const ROUTINE: &str = "\
select pipelined from all_procedures
where owner = ? and object_name = ? and procedure_name is null";

fn table_like(folder: Folder) -> bool {
    matches!(
        folder,
        Folder::Tables
            | Folder::SystemTables
            | Folder::Views
            | Folder::SystemViews
            | Folder::MaterializedViews
    )
}

fn metadata_kind(folder: Folder) -> &'static str {
    match folder {
        Folder::Views | Folder::SystemViews => "VIEW",
        Folder::DatabaseLinks => "DB_LINK",
        Folder::MaterializedViews => "MATERIALIZED_VIEW",
        Folder::Indexes => "INDEX",
        Folder::Constraints => "CONSTRAINT",
        Folder::Triggers => "TRIGGER",
        Folder::Sequences => "SEQUENCE",
        Folder::Synonyms => "SYNONYM",
        Folder::Procedures => "PROCEDURE",
        Folder::Functions => "FUNCTION",
        Folder::Packages => "PACKAGE_SPEC",
        Folder::Datatypes => "TYPE_SPEC",
        Folder::Domains => "SQL_DOMAIN",
        Folder::Operators => "OPERATOR",
        Folder::Jobs => "PROCOBJ",
        _ => "TABLE",
    }
}

/// What DROP says the object is.
fn drop_kind(folder: Folder, schema: &str) -> &'static str {
    match folder {
        Folder::Views => "VIEW",
        Folder::MaterializedViews => "MATERIALIZED VIEW",
        Folder::Indexes => "INDEX",
        Folder::Triggers => "TRIGGER",
        Folder::Sequences => "SEQUENCE",
        Folder::Synonyms if schema == "PUBLIC" => "PUBLIC SYNONYM",
        Folder::Synonyms => "SYNONYM",
        Folder::Procedures => "PROCEDURE",
        Folder::Functions => "FUNCTION",
        Folder::Packages => "PACKAGE",
        Folder::Datatypes => "TYPE",
        Folder::Domains => "DOMAIN",
        Folder::Operators => "OPERATOR",
        Folder::DatabaseLinks if schema == "PUBLIC" => "PUBLIC DATABASE LINK",
        Folder::DatabaseLinks => "DATABASE LINK",
        Folder::Tablespaces => "TABLESPACE",
        Folder::Directories => "DIRECTORY",
        Folder::Profiles => "PROFILE",
        _ => "TABLE",
    }
}

/// The object's name, with its schema when the options say.
fn named(schema: &str, name: &str, o: &ScriptOptions) -> String {
    if o.qualify {
        ddl::qualified(schema, name, o.quote)
    } else {
        ddl::name(name, o.quote)
    }
}

/// The first row's first value, when there is one.
fn first(rows: &[Row]) -> Option<String> {
    rows.first()
        .map(|row| text(row, 0))
        .filter(|ddl| !ddl.trim().is_empty())
}

/// The statements of DBMS_METADATA's DDL: CREATE, or CREATE OR REPLACE
/// when `replaces`, without EDITIONABLE, which is the default; a trigger's
/// ALTER TRIGGER only when it disables it.
fn created_statements(ddl: &str, replaces: bool, quote: Quote) -> Vec<String> {
    let ddl = ddl.trim();
    let (created, altered) = match ddl.find("\nALTER TRIGGER ") {
        Some(at) if ddl.starts_with("CREATE") => (&ddl[..at], Some(ddl[at..].trim())),
        _ => (ddl, None),
    };
    let created = created.trim_end();
    let header_end = created.find(['\n', '(']).unwrap_or(created.len());
    let (header, rest) = created.split_at(header_end);
    let header = header.replacen(" EDITIONABLE ", " ", 1);
    let header = match header.strip_prefix("CREATE OR REPLACE ") {
        Some(after) if !replaces => format!("CREATE {after}"),
        Some(_) => header,
        None => match header.strip_prefix("CREATE ") {
            Some(after) if replaces => format!("CREATE OR REPLACE {after}"),
            _ => header,
        },
    };
    let mut statements = vec![requoted(&format!("{header}{rest}"), quote)];
    if let Some(altered) = altered.filter(|a| a.ends_with("DISABLE")) {
        statements.push(requoted(altered, quote));
    }
    statements
}

/// A user's or database link's DDL with a placeholder for its password,
/// not its hash.
fn password_left_out(ddl: &str) -> String {
    let ddl = ddl.trim();
    let marker = "IDENTIFIED BY VALUES '";
    match ddl.find(marker) {
        Some(at) => {
            let after = &ddl[at + marker.len()..];
            let end = after.find('\'').map_or(after.len(), |end| end + 1);
            format!("{}IDENTIFIED BY <password>{}", &ddl[..at], &after[end..])
        }
        None => ddl.to_owned(),
    }
}

/// `sql` with the quoted names that read the same without quotes unquoted,
/// when only names needing them are quoted. Strings and comments are left
/// as they are.
pub(crate) fn requoted(sql: &str, quote: Quote) -> String {
    if quote == Quote::Always {
        return sql.to_owned();
    }
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(at) = rest.find(['\'', '"', '-', '/']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = if rest.starts_with('"') {
            let Some(close) = rest[1..].find('"') else {
                break;
            };
            let name = &rest[1..close + 1];
            if ddl::bare(name) {
                out.push_str(name);
                rest = &rest[close + 2..];
                continue;
            }
            close + 2
        } else if rest.starts_with('\'') {
            ddl::string_end(rest, out.ends_with(['q', 'Q']))
        } else if rest.starts_with("--") {
            rest.find('\n').unwrap_or(rest.len())
        } else if let Some(comment) = rest.strip_prefix("/*") {
            comment.find("*/").map_or(rest.len(), |end| end + 4)
        } else {
            1
        };
        out.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A session as ALTER SYSTEM KILL SESSION takes it: "sid,serial#".
fn session_id(id: &str) -> Result<&str, String> {
    let numbers = id.split(',').collect::<Vec<_>>();
    if numbers.len() == 2
        && numbers
            .iter()
            .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    {
        Ok(id)
    } else {
        Err(format!("{id} is not a session id."))
    }
}

struct Column {
    name: String,
    /// Its place in the primary key.
    key: Option<u32>,
    /// Virtual, or an identity always generated.
    generated: bool,
}

fn columns(rows: &[Row]) -> Vec<Column> {
    rows.iter()
        .map(|row| Column {
            name: text(row, 0),
            key: text(row, 2).parse().ok(),
            generated: text(row, 3) == "1",
        })
        .collect()
}

/// SELECT, INSERT, UPDATE and DELETE templates, values to fill in written
/// `<column>`; ALTER adds a column.
fn dml(table: &str, columns: &[Column], verb: Verb, o: &ScriptOptions) -> String {
    let indent = " ".repeat(o.indent);
    let name = |c: &Column| ddl::name(&c.name, o.quote);
    let mut key: Vec<&Column> = columns.iter().filter(|c| c.key.is_some()).collect();
    key.sort_by_key(|c| c.key);
    let condition = if key.is_empty() {
        "WHERE <condition>".to_owned()
    } else {
        let terms: Vec<String> = key
            .iter()
            .map(|c| format!("{} = <{}>", name(c), c.name))
            .collect();
        format!("WHERE {}", terms.join(" AND "))
    };
    let writable: Vec<&Column> = columns.iter().filter(|c| !c.generated).collect();
    match verb {
        SelectAll => format!("SELECT *\nFROM {table}"),
        Select => {
            let names: Vec<String> = columns.iter().map(name).collect();
            if o.format_select {
                let separator = format!(",\n{indent}");
                format!("SELECT\n{indent}{}\nFROM {table}", names.join(&separator))
            } else {
                format!("SELECT {}\nFROM {table}", names.join(", "))
            }
        }
        Insert => {
            let names: Vec<String> = writable.iter().map(|c| name(c)).collect();
            let values: Vec<String> = writable.iter().map(|c| format!("<{}>", c.name)).collect();
            format!(
                "INSERT INTO {table}({})\n{indent}VALUES({})",
                names.join(", "),
                values.join(", ")
            )
        }
        Update => {
            let set: Vec<String> = writable
                .iter()
                .filter(|c| c.key.is_none())
                .map(|c| format!("{} = <{}>", name(c), c.name))
                .collect();
            format!(
                "UPDATE {table}\nSET {}\n{condition}",
                set.join(&format!(",\n{indent}"))
            )
        }
        Delete => format!("DELETE FROM {table}\n{condition}"),
        _ => format!("\nALTER TABLE {table}\n{indent}ADD <COLUMN_NAME> <DATATYPE>"),
    }
}

/// The sequence's settings but where it starts, which ALTER cannot change.
fn alter_sequence(sequence: &str, row: &Row) -> String {
    let cache = match text(row, 5).as_str() {
        "0" | "" => "NOCACHE".to_owned(),
        size => format!("CACHE {size}"),
    };
    let cycle = if text(row, 3) == "Y" {
        "CYCLE"
    } else {
        "NOCYCLE"
    };
    let order = if text(row, 4) == "Y" {
        "ORDER"
    } else {
        "NOORDER"
    };
    format!(
        "ALTER SEQUENCE {sequence}\nINCREMENT BY {} MINVALUE {} MAXVALUE {} {cycle} {cache} {order}",
        text(row, 0),
        text(row, 1),
        text(row, 2)
    )
}

/// COMMENT ON the table or view and its columns.
fn comments(table: &str, folder: Folder, rows: &[Row], o: &ScriptOptions) -> Vec<String> {
    let kind = match folder {
        Folder::MaterializedViews => "MATERIALIZED VIEW",
        _ => "TABLE",
    };
    rows.iter()
        .map(|row| {
            let comment = literal(&text(row, 1));
            match text(row, 0).as_str() {
                "" => format!("COMMENT ON {kind} {table} IS {comment}"),
                column => format!(
                    "COMMENT ON COLUMN {table}.{} IS {comment}",
                    ddl::name(column, o.quote)
                ),
            }
        })
        .collect()
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// PUBLIC is a keyword, not a name.
fn grantee(name: &str, quote: Quote) -> String {
    if name == "PUBLIC" {
        name.to_owned()
    } else {
        ddl::name(name, quote)
    }
}

/// The rows of [`GRANTS`].
struct Grants(Vec<(String, String, bool, String)>);

impl Grants {
    fn of(rows: &[Row]) -> Self {
        Self(
            rows.iter()
                .map(|row| {
                    (
                        text(row, 0),
                        text(row, 1),
                        text(row, 2) == "YES",
                        text(row, 3),
                    )
                })
                .collect(),
        )
    }

    /// A GRANT per grantee of what it has on the whole object, another of
    /// what it can grant on, then one per privilege on columns.
    fn granted(&self, object: &str, quote: Quote) -> Vec<String> {
        let mut statements = Vec::new();
        for to in self.grantees() {
            for option in [false, true] {
                let on_object: Vec<&str> = self
                    .0
                    .iter()
                    .filter(|g| g.0 == to && g.2 == option && g.3.is_empty())
                    .map(|g| g.1.as_str())
                    .collect();
                let suffix = if option { " WITH GRANT OPTION" } else { "" };
                if !on_object.is_empty() {
                    statements.push(format!(
                        "GRANT {} ON {object} TO {}{suffix}",
                        on_object.join(", "),
                        grantee(to, quote)
                    ));
                }
                let mut privileges: Vec<&str> = self
                    .0
                    .iter()
                    .filter(|g| g.0 == to && g.2 == option && !g.3.is_empty())
                    .map(|g| g.1.as_str())
                    .collect();
                privileges.sort_unstable();
                privileges.dedup();
                for privilege in privileges {
                    let columns: Vec<String> = self
                        .0
                        .iter()
                        .filter(|g| g.0 == to && g.2 == option && g.1 == privilege)
                        .filter(|g| !g.3.is_empty())
                        .map(|g| ddl::name(&g.3, quote))
                        .collect();
                    statements.push(format!(
                        "GRANT {privilege}({}) ON {object} TO {}{suffix}",
                        columns.join(", "),
                        grantee(to, quote)
                    ));
                }
            }
        }
        statements
    }

    /// Revoking a privilege on the object revokes it on its columns too.
    fn revoked(&self, object: &str, quote: Quote) -> Vec<String> {
        self.grantees()
            .into_iter()
            .map(|from| {
                let mut privileges: Vec<&str> = self
                    .0
                    .iter()
                    .filter(|g| g.0 == from)
                    .map(|g| g.1.as_str())
                    .collect();
                privileges.sort_unstable();
                privileges.dedup();
                format!(
                    "REVOKE {} ON {object} FROM {}",
                    privileges.join(", "),
                    grantee(from, quote)
                )
            })
            .collect()
    }

    fn grantees(&self) -> Vec<&str> {
        let mut grantees: Vec<&str> = self.0.iter().map(|g| g.0.as_str()).collect();
        grantees.dedup();
        grantees
    }
}

/// A row of [`ARGUMENTS`]; the result has no name.
struct Argument {
    name: String,
    mode: String,
    data_type: String,
    pls_type: String,
    type_owner: String,
    type_name: String,
}

fn arguments(rows: &[Row]) -> Vec<Argument> {
    rows.iter()
        .map(|row| Argument {
            name: text(row, 0),
            mode: text(row, 1),
            data_type: text(row, 2),
            pls_type: text(row, 3),
            type_owner: text(row, 4),
            type_name: text(row, 5),
        })
        .collect()
}

impl Argument {
    fn is_result(&self) -> bool {
        self.name.is_empty()
    }

    fn returned(&self) -> bool {
        !self.is_result() && self.mode != "IN"
    }

    fn placeholder(&self) -> String {
        format!("<{}>", self.name)
    }

    fn variable(&self, quote: Quote) -> String {
        if self.is_result() {
            "result".into()
        } else {
            ddl::name(&self.name, quote)
        }
    }

    /// The type a variable for it is declared with.
    fn declared(&self, quote: Quote) -> String {
        if !self.type_name.is_empty() {
            return ddl::qualified(&self.type_owner, &self.type_name, quote);
        }
        let data_type = if self.pls_type.is_empty() {
            &self.data_type
        } else {
            &self.pls_type
        };
        match data_type.as_str() {
            "VARCHAR2" | "CHAR" | "RAW" => format!("{data_type}(32767)"),
            "NVARCHAR2" | "NCHAR" => format!("{data_type}(16383)"),
            "PL/SQL BOOLEAN" => "BOOLEAN".into(),
            "REF CURSOR" => "SYS_REFCURSOR".into(),
            other => other.into(),
        }
    }

    /// DBMS_OUTPUT can print it.
    fn printable(&self) -> bool {
        self.type_name.is_empty()
            && !matches!(
                self.data_type.as_str(),
                "REF CURSOR" | "PL/SQL RECORD" | "PL/SQL TABLE" | "BLOB" | "RAW" | "LONG RAW"
            )
    }
}

struct Routine {
    name: String,
    function: bool,
    /// Pipelined: its rows are selected.
    rows: bool,
    arguments: Vec<Argument>,
}

impl Routine {
    fn passed(&self) -> impl Iterator<Item = &Argument> {
        self.arguments.iter().filter(|a| !a.is_result())
    }

    fn result(&self) -> Option<&Argument> {
        self.arguments.iter().find(|a| a.is_result())
    }

    fn returns_rows(&self) -> bool {
        self.rows
            || self
                .result()
                .is_some_and(|r| matches!(r.data_type.as_str(), "TABLE" | "VARRAY"))
    }

    fn call(&self, values: impl Iterator<Item = String>) -> String {
        format!("{}({})", self.name, values.collect::<Vec<_>>().join(", "))
    }

    /// A procedure by CALL, a function in a SELECT; OUT arguments need a
    /// block with variables.
    fn execute(&self, o: &ScriptOptions) -> String {
        if self.passed().any(Argument::returned) {
            return self.block(o, false);
        }
        let call = self.call(self.passed().map(Argument::placeholder));
        match (self.function, self.returns_rows()) {
            (false, _) => format!("CALL {call}"),
            (true, true) => format!("SELECT *\nFROM TABLE({call})"),
            (true, false) => format!("SELECT {call}\nFROM DUAL"),
        }
    }

    /// A function's arguments as the columns of a WITH query it is called
    /// from; a procedure in a block with a variable for each, printing its
    /// OUT ones.
    fn execute_bind(&self, o: &ScriptOptions) -> String {
        if !self.function || self.passed().any(Argument::returned) {
            return self.block(o, true);
        }
        let indent = " ".repeat(o.indent);
        let names: Vec<String> = self.passed().map(|a| a.variable(o.quote)).collect();
        let call = self.call(names.iter().map(|name| format!("ARGS.{name}")));
        let args = if names.is_empty() {
            "SELECT 1 NONE FROM DUAL".to_owned()
        } else {
            let columns: Vec<String> = self
                .passed()
                .zip(&names)
                .map(|(a, name)| format!("{} {name}", a.placeholder()))
                .collect();
            format!("SELECT {} FROM DUAL", columns.join(", "))
        };
        let select = if self.returns_rows() {
            format!("SELECT r.*\nFROM ARGS, TABLE({call}) r")
        } else {
            format!("SELECT {call}\nFROM ARGS")
        };
        format!("WITH ARGS AS (\n{indent}{args}\n)\n{select}")
    }

    /// An anonymous block declaring the OUT arguments, or all of them when
    /// `bind`, printing what the call returns.
    fn block(&self, o: &ScriptOptions, bind: bool) -> String {
        let indent = " ".repeat(o.indent);
        let declared: Vec<String> = self
            .arguments
            .iter()
            .filter(|a| bind || a.returned() || (a.is_result() && self.function))
            .map(|a| {
                let variable = a.variable(o.quote);
                match a.mode.as_str() {
                    "IN" | "IN/OUT" if !a.is_result() => {
                        format!("{variable} {} := {};", a.declared(o.quote), a.placeholder())
                    }
                    _ => format!("{variable} {};", a.declared(o.quote)),
                }
            })
            .collect();
        let values = self.passed().map(|a| {
            if bind || a.returned() {
                a.variable(o.quote)
            } else {
                a.placeholder()
            }
        });
        let call = self.call(values);
        let mut body = vec![match self.result() {
            Some(_) if self.function => format!("result := {call};"),
            _ => format!("{call};"),
        }];
        let printed = self
            .arguments
            .iter()
            .filter(|a| a.returned() || (a.is_result() && self.function))
            .filter(|a| a.printable());
        for a in printed {
            let variable = a.variable(o.quote);
            body.push(format!(
                "DBMS_OUTPUT.PUT_LINE('{} = ' || {variable});",
                variable.replace('\'', "''")
            ));
        }
        let gap = format!("\n{indent}");
        let declare = if declared.is_empty() {
            String::new()
        } else {
            format!("DECLARE{gap}{}\n", declared.join(&gap))
        };
        format!("{declare}BEGIN{gap}{}\nEND;", body.join(&gap))
    }
}

/// The profiles, tablespaces and directories users name come first; what
/// Oracle maintains, and the tablespaces every database has, are left out.
const SERVER_KINDS: &[ServerKind] = &[
    ServerKind {
        folder: Folder::Profiles,
        label: "Profiles",
        singular: "Profile",
        list: "\
select distinct null, profile from dba_profiles
where profile <> 'DEFAULT' and profile not like 'ORA\\_%' escape '\\'
order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Tablespaces,
        label: "Tablespaces",
        singular: "Tablespace",
        list: "\
select null, tablespace_name from dba_tablespaces
where contents <> 'UNDO' and tablespace_name not in ('SYSTEM', 'SYSAUX', 'TEMP', 'USERS')
order by 2",
        drop: Some(|name, quote| {
            format!(
                "DROP TABLESPACE {} INCLUDING CONTENTS AND DATAFILES",
                ddl::name(name, quote)
            )
        }),
    },
    ServerKind {
        folder: Folder::Directories,
        label: "Directories",
        singular: "Directory",
        list: "\
select null, object_name from dba_objects
where object_type = 'DIRECTORY' and oracle_maintained = 'N'
order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Roles,
        label: "Roles",
        singular: "Role",
        list: "select null, role from dba_roles where oracle_maintained = 'N' order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Users,
        label: "Users",
        singular: "User",
        list: "select null, username from dba_users where oracle_maintained = 'N' order by 2",
        drop: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_needless_quotes() {
        let ddl = "CREATE TABLE \"HYDRO\".\"Gauges\" (\"LEVEL\" NUMBER, \"CODE\" VARCHAR2(5) \
                   DEFAULT 'say \"HI\"' -- \"NOTE\"\n)";
        assert_eq!(
            requoted(ddl, Quote::Needed),
            "CREATE TABLE HYDRO.\"Gauges\" (\"LEVEL\" NUMBER, CODE VARCHAR2(5) \
             DEFAULT 'say \"HI\"' -- \"NOTE\"\n)"
        );
        assert_eq!(
            requoted("q'[it's \"A\"]' \"B\"", Quote::Needed),
            "q'[it's \"A\"]' B"
        );
        assert_eq!(requoted("'a''\"B\"' \"C\"", Quote::Needed), "'a''\"B\"' C");
        assert_eq!(requoted(ddl, Quote::Always), ddl);
    }

    #[test]
    fn created_as_asked() {
        let package = "\n  CREATE OR REPLACE EDITIONABLE PACKAGE \"HYDRO\".\"P\" as\nend;";
        assert_eq!(
            created_statements(package, false, Quote::Needed),
            ["CREATE PACKAGE HYDRO.P as\nend;"]
        );
        assert_eq!(
            created_statements(package, true, Quote::Always),
            ["CREATE OR REPLACE PACKAGE \"HYDRO\".\"P\" as\nend;"]
        );
        let trigger = "CREATE OR REPLACE EDITIONABLE TRIGGER \"T\"\nbegin null; end;\n\
                       ALTER TRIGGER \"T\" DISABLE";
        assert_eq!(
            created_statements(trigger, true, Quote::Needed),
            [
                "CREATE OR REPLACE TRIGGER T\nbegin null; end;",
                "ALTER TRIGGER T DISABLE"
            ]
        );
        assert_eq!(
            password_left_out("CREATE USER \"A\" IDENTIFIED BY VALUES 'S:00;T:11' DEFAULT"),
            "CREATE USER \"A\" IDENTIFIED BY <password> DEFAULT"
        );
    }
}
