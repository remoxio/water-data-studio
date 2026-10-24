//! Script Object for SQL Server.

use super::{
    SqlServer, bound, datatype, ddl, routine, script, sequence, server, synonym, table, trigger,
};
use crate::Folder;
use crate::Row;
use crate::scripts::{ColumnPrivilege, Command, Reads, ScriptOptions, Scripted, Scripts, Verb};
use crate::server_script::ServerKind;
use crate::tree::text;

use Verb::*;

const DATA: &[Verb] = &[SelectAll, Select, Insert, Update, Delete];
const READ: &[Verb] = &[SelectAll, Select];
const DDL: &[Verb] = &[Create, Alter, Drop];
const PRIVILEGES: &[Verb] = &[Grant, Revoke];

impl Scripts for SqlServer {
    fn menu(&self, folder: Option<Folder>) -> &'static [&'static [Verb]] {
        match folder {
            None => &[&[Create, Drop]],
            Some(Folder::Tables) => &[DATA, &[Create, CreateFull, Alter, Drop], PRIVILEGES],
            Some(Folder::Views) => &[&[Select], DDL, PRIVILEGES],
            Some(Folder::SystemTables) => &[READ, &[Create, Drop]],
            Some(Folder::SystemViews) => &[READ, &[Create]],
            Some(Folder::SystemFunctions | Folder::SystemProcedures) => &[&[Create]],
            Some(Folder::Sequences | Folder::Procedures | Folder::Functions) => &[DDL, PRIVILEGES],
            // SQL Server alters no type.
            Some(Folder::Datatypes) => &[&[Create, Drop], PRIVILEGES],
            Some(Folder::Synonyms) => &[&[Create, Drop], PRIVILEGES],
            Some(Folder::Defaults) => &[&[Create, Drop]],
            Some(Folder::Indexes) => &[&[Create, CreateFull, Drop]],
            Some(Folder::SystemIndexes) => &[&[Create, CreateFull]],
            Some(Folder::Constraints) => &[&[Create, Drop]],
            Some(Folder::Triggers) => &[DDL],
            // Bound where they are, so made anew, not altered.
            Some(Folder::Rules) => &[&[Create, Drop]],
            Some(Folder::DatabaseTriggers) => &[&[Create, Drop]],
            Some(
                Folder::MaterializedViews
                | Folder::Languages
                | Folder::Aggregates
                | Folder::SystemAggregates
                | Folder::Operators
                | Folder::SystemOperators
                | Folder::Domains
                | Folder::Packages
                | Folder::Events
                | Folder::Tablespaces
                | Folder::Users
                | Folder::Roles
                | Folder::Databases
                | Folder::Assemblies
                | Folder::XmlSchemaCollections
                | Folder::AsymmetricKeys
                | Folder::Certificates
                | Folder::SymmetricKeys
                | Folder::AuditSpecifications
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
                | Folder::Locks
                | Folder::AgentLogs
                | Folder::ServerLogs
                | Folder::Agent,
            ) => &[],
            Some(Folder::Schemas) => &[&[Create, Drop]],
            Some(
                Folder::Snapshots
                | Folder::BackupDevices
                | Folder::ServerTriggers
                | Folder::AgentAlerts
                | Folder::AgentOperators
                | Folder::LinkedServers
                | Folder::RemoteServers
                | Folder::ServerAudits
                | Folder::ServerAuditSpecifications
                | Folder::Jobs,
            ) => &[&[Create, Drop]],
            Some(Folder::Processes) => &[&[Drop]],
        }
    }

    fn commands(&self, folder: Folder) -> &'static [Command] {
        server::commands(folder)
    }

    fn command(&self, object: &Scripted, command: &Command, quote: crate::Quote) -> String {
        let folder = object.folder.unwrap_or(Folder::Jobs);
        server::command(folder, &object.name, &object.table, command, quote)
    }

    fn scripted(&self, folder: Option<Folder>) -> &'static [Verb] {
        match folder {
            None | Some(Folder::Constraints) => &[Create, Drop],
            Some(Folder::Tables) => &[
                SelectAll, Select, Insert, Update, Delete, Create, CreateFull, Alter, Drop, Grant,
                Revoke,
            ],
            Some(Folder::SystemTables) => &[SelectAll, Select, Create, Drop],
            Some(Folder::SystemViews) => &[SelectAll, Select],
            Some(Folder::Sequences | Folder::Procedures | Folder::Functions) => {
                &[Create, Alter, Drop, Grant, Revoke]
            }
            Some(Folder::SystemProcedures | Folder::SystemFunctions) => &[Create],
            Some(Folder::Datatypes | Folder::Synonyms) => &[Create, Drop, Grant, Revoke],
            Some(Folder::Defaults | Folder::Rules) => &[Create, Drop],
            Some(Folder::Views) => &[Select, Create, Alter, Drop, Grant, Revoke],
            Some(Folder::Indexes) => &[Create, CreateFull, Drop],
            Some(Folder::SystemIndexes) => &[Create, CreateFull],
            Some(Folder::Triggers) => DDL,
            Some(Folder::DatabaseTriggers) => &[Create, Drop],
            Some(Folder::Processes) => &[Drop],
            Some(folder) => server::scripted(folder),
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
            Some(folder) if !server::scripted(*folder).is_empty() && folder.is_server_level() => {
                server::reads(*folder, name, verb)
            }
            Some(Folder::DatabaseTriggers) => {
                vec![(trigger::DATABASE_DEFINITION, vec![name.clone()])]
            }
            Some(Folder::Triggers) => trigger::reads(schema, table, name),
            Some(Folder::Sequences) => sequence::reads(schema, name),
            Some(Folder::Datatypes) => datatype::reads(schema, name),
            Some(Folder::Synonyms) => synonym::reads(schema, name),
            Some(folder @ (Folder::Defaults | Folder::Rules)) => {
                bound::reads(*folder, schema, name)
            }
            Some(
                Folder::Procedures
                | Folder::Functions
                | Folder::SystemProcedures
                | Folder::SystemFunctions,
            ) => routine::reads(schema, name),
            Some(Folder::Indexes | Folder::SystemIndexes) => {
                let params = vec![schema.clone(), table.clone(), name.clone()];
                vec![
                    (table::INDEXES, params.clone()),
                    (table::INDEX_KEYS, params),
                ]
            }
            Some(Folder::Constraints) => {
                let params = vec![schema.clone(), table.clone()];
                vec![
                    (table::COLUMNS, params.clone()),
                    (table::CONSTRAINTS, params),
                ]
            }
            Some(folder) => relation_reads(*folder, verb, o)
                .into_iter()
                .map(|(sql, read)| {
                    let params = match read {
                        Read::Indexes | Read::IndexKeys => {
                            vec![schema.clone(), name.clone(), String::new()]
                        }
                        _ => vec![schema.clone(), name.clone()],
                    };
                    (sql, params)
                })
                .collect(),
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
            Some(Folder::Indexes | Folder::SystemIndexes) => {
                let gone = || format!("The index {name} of {schema}.{table} no longer exists.");
                let index = table::indexes(schema, table, &rows[0], &rows[1])
                    .into_iter()
                    .next()
                    .ok_or_else(gone)?;
                index_script(&index, verb, o)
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
            Some(Folder::Processes) => {
                vec![format!("KILL {}", crate::mysql::process_id(name)?)]
            }
            Some(folder) if !server::scripted(*folder).is_empty() && folder.is_server_level() => {
                server::script(*folder, name, verb, rows, o.quote)?
            }
            Some(Folder::DatabaseTriggers) => trigger::database_script(name, verb, &rows[0], o)?,
            Some(Folder::Triggers) => trigger::table_script(object, verb, &rows[0], o)?,
            Some(Folder::Sequences) => sequence::script(schema, name, verb, rows, o)?,
            Some(Folder::Datatypes) => datatype::script(schema, name, verb, rows, o)?,
            Some(Folder::Synonyms) => synonym::script(schema, name, verb, rows, o)?,
            Some(folder @ (Folder::Defaults | Folder::Rules)) => {
                bound::script(*folder, schema, name, verb, rows, o)?
            }
            Some(
                folder @ (Folder::Procedures
                | Folder::Functions
                | Folder::SystemProcedures
                | Folder::SystemFunctions),
            ) => routine::script(*folder, schema, name, verb, rows, o)?,
            Some(folder) => relation_script(*folder, verb, schema, name, rows, o)?,
        })
    }

    /// Defaults and rules are bound to the types and columns made after them.
    fn server_kinds(&self) -> &'static [ServerKind] {
        SERVER_KINDS
    }

    fn generator_first(&self) -> &'static [Folder] {
        &[Folder::Defaults, Folder::Rules]
    }

    fn dependency_reads(&self, _database: &str, schema: Option<&str>) -> Reads {
        let schema = schema.unwrap_or_default().to_owned();
        vec![(DEPENDENCIES, vec![schema.clone(), schema])]
    }

    fn member_objects(&self) -> Option<&'static str> {
        Some(DROPPED_LEDGER)
    }

    fn keeps_batch_text(&self) -> bool {
        true
    }
}

/// What a dropped ledger table leaves behind, kept by the server. The
/// columns came with SQL Server 2022: read through JSON.
const DROPPED_LEDGER: &str = "\
select schema_name(t.schema_id), t.name from sys.tables t
where json_value((select x.* from sys.tables x where x.object_id = t.object_id
  for json path, without_array_wrapper), '$.is_dropped_ledger_table') = 'true'
union all
select schema_name(v.schema_id), v.name from sys.views v
where json_value((select x.* from sys.views x where x.object_id = v.object_id
  for json path, without_array_wrapper), '$.is_dropped_ledger_view') = 'true'";

/// What uses what: the expression dependencies, a default or check
/// constraint standing for its table, and the foreign keys. Then what comes
/// with a table: a history table, a ledger view. Takes the schema twice,
/// empty for all of them.
const DEPENDENCIES: &str = "\
select distinct object_schema_name(u.object_id), u.name,
  coalesce(d.referenced_schema_name, object_schema_name(d.referenced_id)), d.referenced_entity_name, ''
from sys.sql_expression_dependencies d
join sys.objects r on r.object_id = d.referencing_id
join sys.objects u on u.object_id = case when r.type in ('D', 'C') then r.parent_object_id
  else r.object_id end
where d.referenced_entity_name is not null and (? = '' or object_schema_name(u.object_id) = ?)
union
select object_schema_name(f.parent_object_id), object_name(f.parent_object_id),
  object_schema_name(f.referenced_object_id), object_name(f.referenced_object_id), ''
from sys.foreign_keys f
union
select schema_name(h.schema_id), h.name, schema_name(t.schema_id), t.name, 'part'
from sys.tables t join sys.tables h on h.object_id = t.history_table_id
union
select schema_name(v.schema_id), v.name, schema_name(t.schema_id), t.name, 'part'
from sys.tables t join sys.views v on v.object_id = cast(json_value((select x.* from sys.tables x
  where x.object_id = t.object_id for json path, without_array_wrapper), '$.ledger_view_id') as int)";

/// The index of a primary key or unique constraint is scripted as the
/// constraint.
fn index_script(index: &table::Index, verb: Verb, o: &ScriptOptions) -> Vec<String> {
    let def = &index.def;
    if !index.constraint.is_empty() {
        let constraint = crate::table::ConstraintDef {
            name: def.name.clone(),
            kind: if index.constraint == "PK" {
                crate::table::ConstraintKind::PrimaryKey
            } else {
                crate::table::ConstraintKind::Unique
            },
            columns: def.columns.iter().map(|c| c.name.clone()).collect(),
            index_type: def.method.clone(),
            ..Default::default()
        };
        let table = crate::table::TableDef {
            schema: def.schema.clone(),
            name: def.table.clone(),
            constraints: vec![constraint],
            ..Default::default()
        };
        return match verb {
            Drop => vec![script::drop_constraint(&table, &def.name, o)],
            _ => script::create_constraint(&table, &def.name, o).unwrap_or_default(),
        };
    }
    match verb {
        Drop => vec![script::drop_index(index, o)],
        CreateFull => script::create_index(index, o, true),
        _ => script::create_index(index, o, false),
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Read {
    Table,
    Columns,
    Constraints,
    Grants,
    Indexes,
    IndexKeys,
    Triggers,
    Definition,
    Privileges,
    ExtendedProperties,
}

fn relation_reads(folder: Folder, verb: Verb, o: &ScriptOptions) -> Vec<(&'static str, Read)> {
    let view = matches!(folder, Folder::Views | Folder::SystemViews);
    let creates = matches!(verb, Create | Alter);
    let mut reads = vec![
        (table::TABLE, Read::Table),
        (table::COLUMNS, Read::Columns),
        (table::CONSTRAINTS, Read::Constraints),
        (table::GRANTS, Read::Grants),
    ];
    if verb == CreateFull {
        reads.push((table::INDEXES, Read::Indexes));
        reads.push((table::INDEX_KEYS, Read::IndexKeys));
        reads.push((table::TRIGGERS, Read::Triggers));
        reads.push((table::EXTENDED_PROPERTIES, Read::ExtendedProperties));
    }
    if view && creates {
        reads.push((table::DEFINITION, Read::Definition));
    }
    if matches!(verb, Grant | Revoke | CreateFull) || (o.grants && creates) {
        reads.push((table::COLUMN_PRIVILEGES, Read::Privileges));
    }
    reads
}

fn relation_script(
    folder: Folder,
    verb: Verb,
    schema: &str,
    name: &str,
    rows: &[Vec<Row>],
    o: &ScriptOptions,
) -> Result<Vec<String>, String> {
    let reads = relation_reads(folder, verb, o);
    let rows_of = |read: Read| -> &[Row] {
        reads
            .iter()
            .position(|(_, r)| *r == read)
            .and_then(|ix| rows.get(ix))
            .map_or(&[][..], Vec::as_slice)
    };
    let mut def = table::table_def(
        schema,
        name,
        rows_of(Read::Table),
        rows_of(Read::Columns),
        rows_of(Read::Constraints),
        rows_of(Read::Grants),
    );
    table::add_extended_properties(&mut def, rows_of(Read::ExtendedProperties));
    if def.columns.is_empty() {
        return Err(format!("{schema}.{name} no longer exists."));
    }
    let privileges: Vec<ColumnPrivilege> = rows_of(Read::Privileges)
        .iter()
        .filter_map(ColumnPrivilege::from_row)
        .collect();
    let view = matches!(folder, Folder::Views | Folder::SystemViews);
    Ok(match verb {
        Create | Alter if view => {
            let definition = rows_of(Read::Definition)
                .first()
                .and_then(|row| row.first().cloned().flatten())
                .ok_or_else(|| format!("The definition of {schema}.{name} is not readable."))?;
            script::create_view(&def, &definition, verb == Alter, o, &privileges)
        }
        Drop if view => vec![script::drop_view(&def, o)],
        SelectAll => vec![script::select_all(&def, o)],
        Select => vec![script::select(&def, o)],
        Insert => vec![script::insert(&def, o)],
        Update => vec![script::update(&def, o)],
        Delete => vec![script::delete(&def, o)],
        Create | CreateOrReplace => script::create(&def, o, None, &privileges),
        CreateFull => {
            let extras = script::Extras {
                indexes: table::indexes(
                    schema,
                    name,
                    rows_of(Read::Indexes),
                    rows_of(Read::IndexKeys),
                ),
                triggers: rows_of(Read::Triggers)
                    .iter()
                    .map(|row| {
                        let qualify =
                            |schema: String| if o.qualify { schema } else { String::new() };
                        let trigger =
                            ddl::qualified(&qualify(text(row, 1)), &text(row, 2), o.quote);
                        let table = ddl::qualified(&qualify(schema.to_owned()), name, o.quote);
                        trigger::with_opening(&text(row, 0), &trigger, &table)
                    })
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
    })
}

/// What others name comes first: the server roles and logins before the
/// databases they own, the audits before their specifications, the
/// operators and jobs before the alerts that notify them and run them.
/// What the server comes with is left out: sa, the fixed roles, the
/// Windows' own logins, the system databases, the server itself.
const SERVER_KINDS: &[ServerKind] = &[
    ServerKind {
        folder: Folder::BackupDevices,
        label: "Backup Devices",
        singular: "Backup Device",
        list: "select '', name from sys.backup_devices order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Roles,
        label: "Server Roles",
        singular: "Server Role",
        list: "\
select '', name from sys.server_principals
where type = 'R' and is_fixed_role = 0 and principal_id > 10 and name not like '##%'
order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Users,
        label: "Logins",
        singular: "Login",
        list: "\
select '', name from sys.server_principals
where type in ('S', 'U', 'G', 'E', 'X', 'C', 'K') and principal_id > 1
  and name not like '##%' and name not like 'BUILTIN\\%'
  and name not like 'NT AUTHORITY\\%' and name not like 'NT SERVICE\\%'
order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Databases,
        label: "Databases",
        singular: "Database",
        list: "\
select '', name from sys.databases where database_id > 4 and source_database_id is null
order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::ServerAudits,
        label: "Server Audits",
        singular: "Server Audit",
        list: "select '', name from sys.server_audits order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::ServerAuditSpecifications,
        label: "Server Audit Specifications",
        singular: "Server Audit Specification",
        list: "select '', name from sys.server_audit_specifications order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::LinkedServers,
        label: "Linked Servers",
        singular: "Linked Server",
        list: "select '', name from sys.servers where is_linked = 1 order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::RemoteServers,
        label: "Remote Servers",
        singular: "Remote Server",
        list: "select '', name from sys.servers where is_linked = 0 and server_id <> 0 order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::ServerTriggers,
        label: "Server Triggers",
        singular: "Server Trigger",
        list: "select '', name from sys.server_triggers order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::AgentOperators,
        label: "Operators",
        singular: "Operator",
        list: "select '', name from msdb.dbo.sysoperators order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::Jobs,
        label: "Jobs",
        singular: "Job",
        list: "\
select '', name from msdb.dbo.sysjobs where name <> 'syspolicy_purge_history' order by 2",
        drop: None,
    },
    ServerKind {
        folder: Folder::AgentAlerts,
        label: "Alerts",
        singular: "Alert",
        list: "select '', name from msdb.dbo.sysalerts order by 2",
        drop: None,
    },
];
