//! Script Object for PostgreSQL.

use super::{
    Postgres, aggregate, datatype, ddl, domain, index, operator, routine, script, sequence, table,
    trigger,
};
use crate::Row;
use crate::scripts::{ColumnPrivilege, Reads, ScriptOptions, Scripted, Scripts, Verb};
use crate::server_script::ServerKind;
use crate::{Folder, Kind};

use Verb::*;

const DATA: &[Verb] = &[SelectAll, Select, Insert, Update, Delete];
const READ: &[Verb] = &[SelectAll, Select];
const DDL_FULL: &[Verb] = &[Create, CreateFull, Alter, Drop];
const DDL: &[Verb] = &[Create, Alter, Drop];
const PRIVILEGES: &[Verb] = &[Grant, Revoke];
const RUN: &[Verb] = &[Execute, ExecuteBind];

impl Scripts for Postgres {
    fn menu(&self, folder: Option<Folder>) -> &'static [&'static [Verb]] {
        match folder {
            None => &[&[Create, Drop]],
            Some(Folder::Tables) => &[DATA, DDL_FULL, PRIVILEGES],
            Some(Folder::Views) => &[&[Select], &[Create, CreateOrReplace, Drop], PRIVILEGES],
            Some(Folder::MaterializedViews) => &[READ, &[Create, Drop], PRIVILEGES],
            // DROP is scripted, not on the menu.
            Some(Folder::SystemTables) => &[READ, &[Create, Drop]],
            Some(Folder::SystemViews) => &[READ, &[Create], PRIVILEGES],
            // A system function's definition is worth reading; a system
            // aggregate's or operator's only names internal functions.
            Some(Folder::SystemFunctions | Folder::SystemProcedures) => &[&[Create], RUN],
            Some(Folder::Procedures | Folder::Functions) => {
                &[&[Create, CreateOrReplace, Drop], RUN, PRIVILEGES]
            }
            Some(Folder::Sequences | Folder::Aggregates | Folder::Domains | Folder::Datatypes) => {
                &[DDL, PRIVILEGES]
            }
            Some(Folder::Synonyms) => &[&[Create, Drop], PRIVILEGES],
            Some(Folder::Defaults) => &[&[Create, Drop]],
            Some(Folder::Indexes) => &[&[Create, CreateFull, Drop]],
            Some(Folder::Constraints) => &[&[Create, Drop]],
            Some(Folder::Triggers | Folder::Rules) => &[&[Create, CreateOrReplace, Drop]],
            Some(Folder::Operators) => &[DDL],
            Some(
                Folder::Packages
                | Folder::Events
                | Folder::Users
                | Folder::Roles
                | Folder::Databases
                | Folder::Schemas
                | Folder::SystemSchemas
                | Folder::DatabaseLinks
                | Folder::Nicknames
                | Folder::Modules
                | Folder::Variables
                | Folder::BufferPools
                | Folder::Wrappers
                | Folder::Groups
                | Folder::Datafiles
                | Folder::Directories
                | Folder::RedoLogs
                | Folder::Profiles
                | Folder::Jobs
                | Folder::Locks
                | Folder::Snapshots
                | Folder::BackupDevices
                | Folder::ServerTriggers
                | Folder::AgentLogs
                | Folder::ServerLogs
                | Folder::Agent
                | Folder::AgentAlerts
                | Folder::AgentOperators
                | Folder::LinkedServers
                | Folder::RemoteServers
                | Folder::ServerAudits
                | Folder::ServerAuditSpecifications
                | Folder::Assemblies
                | Folder::XmlSchemaCollections
                | Folder::AsymmetricKeys
                | Folder::Certificates
                | Folder::SymmetricKeys
                | Folder::AuditSpecifications
                | Folder::SystemIndexes
                | Folder::DatabaseTriggers
                | Folder::Languages
                | Folder::SystemAggregates
                | Folder::SystemOperators,
            ) => &[],
            Some(Folder::Tablespaces) => &[&[Create, Drop]],
            Some(Folder::Processes) => &[&[Drop]],
        }
    }

    fn scripted(&self, folder: Option<Folder>) -> &'static [Verb] {
        match folder {
            None | Some(Folder::Constraints | Folder::Tablespaces) => &[Create, Drop],
            Some(Folder::Processes) => &[Drop],
            Some(Folder::Tables) => &[
                SelectAll, Select, Insert, Update, Delete, Create, CreateFull, Alter, Drop, Grant,
                Revoke,
            ],
            Some(Folder::SystemTables) => &[SelectAll, Select, Create, Drop],
            Some(Folder::SystemViews) => &[SelectAll, Select, Create, Grant, Revoke],
            Some(Folder::Views) => &[Select, Create, CreateOrReplace, Drop, Grant, Revoke],
            Some(Folder::MaterializedViews) => &[SelectAll, Select, Create, Drop, Grant, Revoke],
            Some(Folder::Indexes) => &[Create, CreateFull, Drop],
            Some(Folder::Triggers | Folder::Rules) => &[Create, CreateOrReplace, Drop],
            Some(Folder::Datatypes | Folder::Domains | Folder::Aggregates) => {
                &[Create, Alter, Drop, Grant, Revoke]
            }
            Some(Folder::Operators) => &[Create, Alter, Drop],
            Some(Folder::Sequences) => &[Create, Alter, Drop, Grant, Revoke],
            Some(Folder::Functions | Folder::Procedures) => &[
                Create,
                CreateOrReplace,
                Drop,
                Execute,
                ExecuteBind,
                Grant,
                Revoke,
            ],
            Some(Folder::SystemFunctions) => &[Create, Execute, ExecuteBind],
            _ => &[],
        }
    }

    fn reads(&self, object: &Scripted, verb: Verb, o: &ScriptOptions) -> Reads {
        let Scripted {
            folder,
            schema,
            name,
            table,
        } = object;
        match folder {
            None | Some(Folder::Processes) => vec![],
            Some(Folder::Tablespaces) if verb == Create => {
                vec![(TABLESPACE, vec![name.clone()])]
            }
            Some(Folder::Tablespaces) => vec![],
            Some(Folder::Indexes) => {
                let params = vec![schema.clone(), name.clone()];
                vec![
                    (index::INDEX, params.clone()),
                    (index::INDEX_COLUMNS, params),
                ]
            }
            Some(Folder::Constraints) => {
                let params = vec![schema.clone(), table.clone()];
                vec![
                    (table::COLUMNS, params.clone()),
                    (table::CONSTRAINTS, params),
                ]
            }
            Some(folder @ (Folder::Triggers | Folder::Rules)) => {
                trigger::reads(trigger_kind(*folder), schema, table, name)
            }
            Some(Folder::Domains) => domain::reads(schema, name),
            Some(Folder::Sequences) => sequence::reads(schema, name),
            Some(Folder::Operators) => operator::reads(schema, name),
            Some(Folder::Aggregates) => aggregate::reads(schema, name),
            Some(Folder::Functions | Folder::Procedures | Folder::SystemFunctions) => {
                routine::script_reads(schema, name)
            }
            Some(Folder::Datatypes) => match verb {
                Create | Alter => datatype::reads(schema, name),
                Grant | Revoke => datatype::grant_reads(schema, name),
                _ => vec![],
            },
            Some(folder) => {
                let params = vec![schema.clone(), name.clone()];
                relation_reads(*folder, verb, o)
                    .into_iter()
                    .map(|(sql, _)| (sql, params.clone()))
                    .collect()
            }
        }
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
        Ok(match folder {
            None => match verb {
                Create if o.drop_first => vec![
                    ddl::drop_schema(schema, o.quote),
                    ddl::create_schema(schema, o.quote),
                ],
                Create => vec![ddl::create_schema(schema, o.quote)],
                _ => vec![ddl::drop_schema(schema, o.quote)],
            },
            Some(Folder::Indexes) => {
                let def = index::index_def(schema, name, &rows[0], &rows[1])
                    .ok_or_else(|| format!("The index {schema}.{name} no longer exists."))?;
                match verb {
                    CreateFull => script::create_index(&def, o, true),
                    Drop => vec![script::drop_index(&def, o)],
                    _ => script::create_index(&def, o, false),
                }
            }
            Some(Folder::Constraints) => {
                let def = table::table_def(schema, table, &[], &rows[0], &rows[1], &[]);
                let gone =
                    || format!("The constraint {name} of {schema}.{table} no longer exists.");
                match verb {
                    Drop => vec![script::drop_constraint(&def, name, o)],
                    _ => script::create_constraint(&def, name, o).ok_or_else(gone)?,
                }
            }
            Some(Folder::Tablespaces) => match verb {
                Drop => vec![format!("DROP TABLESPACE {}", ddl::name(name, o.quote))],
                _ => {
                    let row = rows[0]
                        .first()
                        .ok_or_else(|| format!("The tablespace {name} no longer exists."))?;
                    let location = crate::tree::text(row, 1);
                    if location.is_empty() {
                        return Err(format!("The tablespace {name} comes with the server."));
                    }
                    vec![format!(
                        "CREATE TABLESPACE {} OWNER {} LOCATION '{}'",
                        ddl::name(name, o.quote),
                        ddl::name(&crate::tree::text(row, 0), o.quote),
                        location.replace('\'', "''")
                    )]
                }
            },
            Some(Folder::Processes) => vec![format!(
                "SELECT pg_terminate_backend({})",
                crate::mysql::process_id(name)?
            )],
            Some(folder @ (Folder::Triggers | Folder::Rules)) => {
                trigger_script(trigger_kind(*folder), object, verb, rows, o)?
            }
            Some(Folder::Domains) => domain::script(schema, name, verb, rows, o)?,
            Some(Folder::Sequences) => sequence::script(schema, name, verb, rows, o)?,
            Some(Folder::Operators) => operator::script(schema, name, verb, rows, o)?,
            Some(Folder::Aggregates) => aggregate::script(schema, name, verb, rows, o)?,
            Some(folder @ (Folder::Functions | Folder::Procedures | Folder::SystemFunctions)) => {
                routine::script(*folder, schema, name, verb, rows, o)?
            }
            Some(Folder::Datatypes) => match verb {
                Drop => vec![datatype::drop(schema, name, o)],
                Alter => datatype::alter_script(schema, name, rows, o)?,
                Grant | Revoke => datatype::grant_script(schema, name, &rows[0], verb == Grant, o),
                _ => datatype::create(schema, name, rows, o)?,
            },
            Some(folder) => relation_script(*folder, verb, schema, name, rows, o),
        })
    }

    fn dependency_reads(&self, _database: &str, schema: Option<&str>) -> Reads {
        let schema = schema.unwrap_or_default().to_owned();
        vec![(
            DEPENDENCIES,
            vec![schema.clone(), schema.clone(), schema.clone(), schema],
        )]
    }

    /// SQL functions are checked as they are made; what they read may come
    /// after them, as pg_dump has it too.
    fn server_kinds(&self) -> &'static [ServerKind] {
        SERVER_KINDS
    }

    fn generator_preamble(&self) -> &'static [&'static str] {
        &["SET check_function_bodies = false"]
    }

    fn member_objects(&self) -> Option<&'static str> {
        Some(EXTENSION_MEMBERS)
    }
}

/// The relations, routines, types and operators extensions made.
const EXTENSION_MEMBERS: &str = "select n.nspname, c.relname from pg_catalog.pg_depend d
join pg_catalog.pg_class c on c.oid = d.objid
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where d.classid = 'pg_class'::regclass and d.deptype = 'e'
union all
select n.nspname, p.proname from pg_catalog.pg_depend d
join pg_catalog.pg_proc p on p.oid = d.objid
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
where d.classid = 'pg_proc'::regclass and d.deptype = 'e'
union all
select n.nspname, t.typname from pg_catalog.pg_depend d
join pg_catalog.pg_type t on t.oid = d.objid
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
where d.classid = 'pg_type'::regclass and d.deptype = 'e'
union all
select n.nspname, o.oprname from pg_catalog.pg_depend d
join pg_catalog.pg_operator o on o.oid = d.objid
join pg_catalog.pg_namespace n on n.oid = o.oprnamespace
where d.classid = 'pg_operator'::regclass and d.deptype = 'e'";

/// What each object uses, from pg_depend: a view's rule, a column's default
/// and a constraint stand for their table or domain, an array type for its
/// element, a table's row type for the table. A foreign key's index comes
/// with its table. Then the sequences that come with a table: an identity
/// column's, a serial column's. Takes the schema four times, empty for all
/// of them.
const DEPENDENCIES: &str = "\
with named as (
  select 'pg_class'::regclass as cls, c.oid, c.relnamespace as ns, c.relname as name,
    c.relkind::text as kind
  from pg_catalog.pg_class c
  union all
  select 'pg_proc'::regclass, p.oid, p.pronamespace, p.proname, '' from pg_catalog.pg_proc p
  union all
  select 'pg_operator'::regclass, o.oid, o.oprnamespace, o.oprname, ''
  from pg_catalog.pg_operator o
  union all
  select 'pg_type'::regclass, t.oid, coalesce(r.relnamespace, e.typnamespace, t.typnamespace),
    coalesce(r.relname, e.typname, t.typname), ''
  from pg_catalog.pg_type t
  left join pg_catalog.pg_class r on r.oid = t.typrelid
  left join pg_catalog.pg_type e on e.oid = t.typelem and t.typcategory = 'A'
),
owned as (
  select d.refclassid, d.refobjid,
    case
      when d.classid in ('pg_rewrite'::regclass, 'pg_attrdef'::regclass) then 'pg_class'::regclass
      when d.classid = 'pg_constraint'::regclass and k.conrelid = 0 then 'pg_type'::regclass
      when d.classid = 'pg_constraint'::regclass then 'pg_class'::regclass
      else d.classid
    end as cls,
    case
      when d.classid = 'pg_rewrite'::regclass then w.ev_class
      when d.classid = 'pg_attrdef'::regclass then a.adrelid
      when d.classid = 'pg_constraint'::regclass and k.conrelid = 0 then k.contypid
      when d.classid = 'pg_constraint'::regclass then k.conrelid
      else d.objid
    end as oid
  from pg_catalog.pg_depend d
  left join pg_catalog.pg_rewrite w on d.classid = 'pg_rewrite'::regclass and w.oid = d.objid
  left join pg_catalog.pg_attrdef a on d.classid = 'pg_attrdef'::regclass and a.oid = d.objid
  left join pg_catalog.pg_constraint k on d.classid = 'pg_constraint'::regclass and k.oid = d.objid
  where d.deptype = 'n'
)
select distinct un.nspname, u.name, rn.nspname, r.name, ''
from owned o
join named u on u.cls = o.cls and u.oid = o.oid
join named r on r.cls = o.refclassid and r.oid = o.refobjid
join pg_catalog.pg_namespace un on un.oid = u.ns
join pg_catalog.pg_namespace rn on rn.oid = r.ns
where r.kind not in ('i', 'I') and (cast(? as text) = '' or un.nspname = ?)
union all
select sn.nspname, s.relname, tn.nspname, t.relname, 'part'
from pg_catalog.pg_depend d
join pg_catalog.pg_class s on s.oid = d.objid and s.relkind = 'S'
join pg_catalog.pg_class t on t.oid = d.refobjid
join pg_catalog.pg_attribute a on a.attrelid = t.oid and a.attnum = d.refobjsubid
join pg_catalog.pg_namespace sn on sn.oid = s.relnamespace
join pg_catalog.pg_namespace tn on tn.oid = t.relnamespace
where d.classid = 'pg_class'::regclass and d.refclassid = 'pg_class'::regclass
  and (d.deptype = 'i' or (d.deptype = 'a' and s.relname = t.relname || '_' || a.attname || '_seq'))
  and (cast(? as text) = '' or sn.nspname = ?)";

fn trigger_kind(folder: Folder) -> Kind {
    match folder {
        Folder::Rules => Kind::Rule,
        _ => Kind::Trigger,
    }
}

/// A table's trigger or rule; CREATE OR REPLACE TRIGGER needs PostgreSQL
/// 14. A constraint trigger is written as PostgreSQL writes it, and has no
/// CREATE OR REPLACE.
fn trigger_script(
    kind: Kind,
    object: &Scripted,
    verb: Verb,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let Scripted {
        schema,
        name,
        table,
        ..
    } = object;
    let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
    let drop = format!(
        "DROP {} {exists}{} ON {}",
        trigger::keyword(kind),
        ddl::name(name, o.quote),
        table::qualified(schema, table, o.quote)
    );
    if verb == Drop {
        return Ok(vec![drop]);
    }
    let gone = || format!("{schema}.{name} on {table} no longer exists.");
    let (create, replaceable) = match trigger::trigger_def(kind, schema, table, name, rows) {
        Some(def) => (trigger::create(kind, &def, o.quote), true),
        None => {
            let row = rows
                .first()
                .and_then(|rows| rows.first())
                .ok_or_else(gone)?;
            (crate::tree::text(row, 0), false)
        }
    };
    Ok(match verb {
        CreateOrReplace if replaceable => {
            vec![create.replacen("CREATE", "CREATE OR REPLACE", 1)]
        }
        CreateOrReplace => {
            return Err(format!(
                "PostgreSQL replaces no constraint trigger: script CREATE of {name} \
                 with Script DROP on CREATE."
            ));
        }
        _ if o.drop_first => vec![drop, create],
        _ => vec![create],
    })
}

/// One row: (owner, location) of a tablespace. Takes its name.
const TABLESPACE: &str = "\
select pg_get_userbyid(spcowner), pg_tablespace_location(oid)
from pg_tablespace where spcname = ?";

/// What a table or view's script reads, each taking its schema and name,
/// with what the read is for.
fn relation_reads(folder: Folder, verb: Verb, o: &ScriptOptions) -> Vec<(&'static str, Read)> {
    let view = matches!(folder, Folder::Views | Folder::SystemViews);
    let materialized = folder == Folder::MaterializedViews;
    let creates = matches!(verb, Create | CreateOrReplace);
    let mut reads = vec![
        (table::TABLE, Read::Table),
        (table::COLUMNS, Read::Columns),
        (table::CONSTRAINTS, Read::Constraints),
        (table::GRANTS, Read::Grants),
    ];
    if verb == CreateFull || (materialized && creates) {
        reads.push((table::INDEXES, Read::Indexes));
    }
    if verb == CreateFull {
        reads.push((table::TRIGGERS, Read::Triggers));
    }
    if (view || materialized) && creates {
        reads.push((table::VIEW_QUERY, Read::Query));
    }
    if matches!(verb, Grant | Revoke | CreateFull) || (o.grants && creates) {
        reads.push((table::COLUMN_PRIVILEGES, Read::Privileges));
    }
    reads
}

#[derive(PartialEq)]
enum Read {
    Table,
    Columns,
    Constraints,
    Grants,
    Indexes,
    Triggers,
    Query,
    Privileges,
}

fn relation_script(
    folder: Folder,
    verb: Verb,
    schema: &str,
    name: &str,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Vec<String> {
    let reads = relation_reads(folder, verb, o);
    let rows_of = |read: Read| -> &[Row] {
        reads
            .iter()
            .position(|(_, r)| *r == read)
            .and_then(|ix| rows.get(ix))
            .map_or(&[][..], Vec::as_slice)
    };
    let def = table::table_def(
        schema,
        name,
        rows_of(Read::Table),
        rows_of(Read::Columns),
        rows_of(Read::Constraints),
        rows_of(Read::Grants),
    );
    let privileges: Vec<ColumnPrivilege> = rows_of(Read::Privileges)
        .iter()
        .filter_map(ColumnPrivilege::from_row)
        .collect();
    let indexes: Vec<script::Index> = rows_of(Read::Indexes)
        .iter()
        .map(script::Index::from_row)
        .collect();
    let query = |ix: usize| {
        rows_of(Read::Query)
            .first()
            .and_then(|row| row.get(ix).cloned().flatten())
            .unwrap_or_default()
    };
    let view = matches!(folder, Folder::Views | Folder::SystemViews);
    let materialized = folder == Folder::MaterializedViews;
    match verb {
        Create if materialized => script::create_materialized_view(
            &def,
            &query(0),
            query(1) == "1",
            &indexes,
            o,
            &privileges,
        ),
        Create | CreateOrReplace if view => {
            script::create_view(&def, &query(0), verb == CreateOrReplace, o, &privileges)
        }
        Drop if materialized => vec![script::drop_materialized_view(&def, o)],
        Drop if view => vec![script::drop_view(&def, o)],
        SelectAll => vec![script::select_all(&def, o)],
        Select => vec![script::select(&def, o)],
        Insert => vec![script::insert(&def, o)],
        Update => vec![script::update(&def, o)],
        Delete => vec![script::delete(&def, o)],
        Create | CreateOrReplace => script::create(&def, o, None, &privileges),
        CreateFull => {
            let extras = script::Extras {
                indexes,
                triggers: rows_of(Read::Triggers)
                    .iter()
                    .filter_map(|row| row.first().cloned().flatten())
                    .collect(),
            };
            script::create(&def, o, Some(&extras), &privileges)
        }
        Drop => vec![script::drop(&def, o)],
        Grant => script::grant(&def, o, &privileges),
        Revoke => script::revoke(&def, o, &privileges),
        Alter => vec![script::alter(&def, o)],
        // Only procedures and functions run.
        Execute | ExecuteBind => Vec::new(),
    }
}

/// Roles first, as they own the tablespaces and databases; the built-in
/// roles, the bootstrap superuser and the databases and tablespaces every
/// server has are left out.
const SERVER_KINDS: &[ServerKind] = &[
    ServerKind {
        folder: Folder::Roles,
        label: "Roles",
        singular: "Role",
        list: "select '', rolname from pg_roles where not rolcanlogin and rolname !~ '^pg_' order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Users,
        label: "Users",
        singular: "User",
        list: "select '', rolname from pg_roles where rolcanlogin and oid <> 10 order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Tablespaces,
        label: "Tablespaces",
        singular: "Tablespace",
        list: "\
select '', spcname from pg_tablespace where spcname not in ('pg_default', 'pg_global')
order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Databases,
        label: "Databases",
        singular: "Database",
        list: "\
select '', datname from pg_database where datname not in ('postgres', 'template0', 'template1')
order by 2",
        drop: None,
    },
];
