//! Script Object for MySQL and MariaDB.

use super::script::{self, ViewSource};
use super::{MySql, ddl, event, legacy, routine, sequence, table, trigger};
use crate::Folder;
use crate::Row;
use crate::scripts::{ColumnPrivilege, Reads, ScriptOptions, Scripted, Scripts, Verb};
use crate::server_script::ServerKind;
use crate::tree::text;

use Verb::*;

const TABLE_TYPE: &str =
    "select table_type from information_schema.tables where table_schema = ? and table_name = ?";

const DATA: &[Verb] = &[SelectAll, Select, Insert, Update, Delete];
const LEGACY_TABLE: &[Verb] = &[SelectAll, Select, Insert, Update, Delete, Create, Drop];
const PRIVILEGES: &[Verb] = &[Grant, Revoke];

impl Scripts for MySql {
    fn menu(&self, folder: Option<Folder>) -> &'static [&'static [Verb]] {
        if self.legacy {
            return match folder {
                None => &[&[Create, Drop]],
                Some(Folder::Tables) => &[DATA, &[Create, Drop]],
                Some(Folder::Processes) => &[&[Drop]],
                _ => &[],
            };
        }
        match folder {
            None => &[&[Create, Drop]],
            Some(Folder::Tables) => &[DATA, &[Create, CreateFull, Alter, Drop], PRIVILEGES],
            Some(Folder::Views) => &[
                &[SelectAll, Select],
                &[Create, CreateOrReplace, Alter, Drop],
                PRIVILEGES,
            ],
            // MySQL replaces no routine or trigger, MariaDB does.
            Some(Folder::Procedures | Folder::Functions | Folder::Packages) if self.maria => {
                &[&[Create, CreateOrReplace, Drop], PRIVILEGES]
            }
            Some(Folder::Procedures | Folder::Functions) => &[&[Create, Drop], PRIVILEGES],
            Some(Folder::Sequences) => &[&[Create, Alter, Drop], PRIVILEGES],
            Some(Folder::Events) => &[&[Create, Alter, Drop]],
            Some(Folder::Indexes) => &[&[Create, Alter, Drop]],
            Some(Folder::Constraints) => &[&[Create, Drop]],
            Some(Folder::Triggers) if self.maria => &[&[Create, CreateOrReplace, Drop]],
            Some(Folder::Triggers | Folder::Tablespaces) => &[&[Create, Drop]],
            Some(Folder::Processes) => &[&[Drop]],
            _ => &[],
        }
    }

    fn scripted(&self, folder: Option<Folder>) -> &'static [Verb] {
        if self.legacy {
            return match folder {
                None => &[Create, Drop],
                Some(Folder::Tables) => LEGACY_TABLE,
                Some(Folder::Processes) => &[Drop],
                _ => &[],
            };
        }
        match folder {
            Some(Folder::Triggers) if self.maria => &[Create, CreateOrReplace, Drop],
            None | Some(Folder::Constraints | Folder::Tablespaces | Folder::Triggers) => {
                &[Create, Drop]
            }
            Some(Folder::Indexes) => &[Create, Alter, Drop],
            Some(Folder::Processes) => &[Drop],
            Some(Folder::Tables) => &[
                SelectAll, Select, Insert, Update, Delete, Create, CreateFull, Alter, Drop, Grant,
                Revoke,
            ],
            Some(Folder::Views) => &[
                SelectAll,
                Select,
                Create,
                CreateOrReplace,
                Alter,
                Drop,
                Grant,
                Revoke,
            ],
            Some(Folder::Sequences) if self.maria => &[Create, Alter, Drop, Grant, Revoke],
            Some(Folder::Procedures | Folder::Functions | Folder::Packages) if self.maria => {
                &[Create, CreateOrReplace, Drop, Grant, Revoke]
            }
            Some(Folder::Procedures | Folder::Functions) => &[Create, Drop, Grant, Revoke],
            Some(Folder::Events) => &[Create, Alter, Drop],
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
                vec![(TABLESPACE_FILE, vec![name.clone()])]
            }
            Some(Folder::Tablespaces) => vec![],
            Some(Folder::Indexes) => {
                let mut reads = vec![(
                    self.indexes(),
                    vec![schema.clone(), table.clone(), name.clone()],
                )];
                if self.maria && verb == Alter {
                    reads.push((TABLE_TYPE, vec![schema.clone(), table.clone()]));
                }
                reads
            }
            Some(Folder::Triggers) => trigger::reads(schema, table, name),
            Some(Folder::Sequences) => sequence::reads(schema, name),
            Some(Folder::Procedures | Folder::Functions | Folder::Packages) => {
                routine::reads(self.maria, schema, name)
            }
            Some(Folder::Events) => event::reads(schema, name),
            Some(Folder::Constraints) => {
                let params = vec![schema.clone(), table.clone()];
                vec![
                    (self.columns(), params.clone()),
                    (self.constraints(), params),
                    (
                        self.indexes(),
                        vec![schema.clone(), table.clone(), name.clone()],
                    ),
                ]
            }
            Some(folder) => self
                .relation_reads(*folder, verb, o)
                .into_iter()
                .map(|(sql, read)| {
                    let params = match read {
                        Read::Indexes => vec![schema.clone(), name.clone(), String::new()],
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
                    ddl::drop_database(schema, o.quote),
                    ddl::create_database(schema, o.quote),
                ],
                Create => vec![ddl::create_database(schema, o.quote)],
                _ => vec![ddl::drop_database(schema, o.quote)],
            },
            Some(Folder::Indexes) => {
                let gone = || format!("The index {name} of {schema}.{table} no longer exists.");
                let index = table::indexes(schema, table, &rows[0])
                    .into_iter()
                    .next()
                    .ok_or_else(gone)?;
                match verb {
                    Drop => vec![script::drop_index(&index, o)],
                    Alter => {
                        let alter = script::alter_index(&index, o);
                        // MariaDB keeps a versioned table's keys unless told to.
                        let versioned = rows
                            .get(1)
                            .and_then(|r| r.first())
                            .is_some_and(|r| text(r, 0) == "SYSTEM VERSIONED");
                        if versioned {
                            vec![format!(
                                "SET STATEMENT system_versioning_alter_history = KEEP FOR\n{alter}"
                            )]
                        } else {
                            vec![alter]
                        }
                    }
                    _ if o.drop_first => {
                        vec![
                            script::drop_index(&index, o),
                            script::create_index(&index, o),
                        ]
                    }
                    _ => vec![script::create_index(&index, o)],
                }
            }
            Some(Folder::Constraints) => {
                let def = table::table_def(
                    self.maria,
                    schema,
                    table,
                    [&[], &rows[0], &rows[1], &[], &[]],
                );
                let indexes = table::indexes(schema, table, &rows[2]);
                let gone =
                    || format!("The constraint {name} of {schema}.{table} no longer exists.");
                match verb {
                    Drop => vec![script::drop_constraint(&def, name, o)],
                    _ => script::create_constraint(&def, name, &indexes, o).ok_or_else(gone)?,
                }
            }
            Some(Folder::Tablespaces) => match verb {
                Drop => vec![format!("DROP TABLESPACE {}", ddl::name(name, o.quote))],
                _ => {
                    let row = rows[0]
                        .first()
                        .ok_or_else(|| format!("The tablespace {name} no longer exists."))?;
                    let file = text(row, 0);
                    vec![format!(
                        "CREATE TABLESPACE {} ADD DATAFILE {} ENGINE={}",
                        ddl::name(name, o.quote),
                        table::literal(file.trim_start_matches("./")),
                        text(row, 1)
                    )]
                }
            },
            Some(Folder::Processes) => vec![format!("KILL {}", process_id(name)?)],
            Some(Folder::Triggers) => trigger::table_script(object, verb, rows, o)?,
            Some(Folder::Sequences) => sequence::script(schema, name, verb, rows, o)?,
            Some(Folder::Events) => event::script(schema, name, verb, rows, o)?,
            Some(folder @ (Folder::Procedures | Folder::Functions | Folder::Packages)) => {
                routine::script(self.maria, *folder, schema, name, verb, rows, o)?
            }
            Some(folder) => self.relation_script(*folder, verb, schema, name, rows, o)?,
        })
    }

    fn server_kinds(&self) -> &'static [ServerKind] {
        if self.legacy {
            &[]
        } else if self.maria {
            super::MARIADB_SERVER_KINDS
        } else {
            super::MYSQL_SERVER_KINDS
        }
    }

    fn dependency_reads(&self, database: &str, schema: Option<&str>) -> Reads {
        if self.legacy {
            return Vec::new();
        }
        let database = schema.unwrap_or(database).to_owned();
        let sql = if self.maria {
            MARIADB_DEPENDENCIES
        } else {
            MYSQL_DEPENDENCIES
        };
        vec![(sql, vec![database.clone(), database.clone(), database])]
    }
}

/// What uses what: foreign keys, then what views read. Takes the database
/// three times.
macro_rules! dependencies {
    ($views:literal) => {
        concat!(
            "select f.constraint_schema, f.table_name, f.unique_constraint_schema,
  f.referenced_table_name, ''
from information_schema.referential_constraints f
where f.constraint_schema = ?
union all
",
            $views
        )
    };
}

const MYSQL_DEPENDENCIES: &str = dependencies!(
    "select u.view_schema, u.view_name, u.table_schema, u.table_name, ''
from information_schema.view_table_usage u
where u.view_schema = ?
union all
select u.table_schema, u.table_name, u.specific_schema, u.specific_name, ''
from information_schema.view_routine_usage u
where u.table_schema = ?"
);

/// MariaDB keeps no usage of views; their query names what they read
/// quoted and qualified, a routine before its arguments.
const MARIADB_DEPENDENCIES: &str = dependencies!(
    "select v.table_schema, v.table_name, t.table_schema, t.table_name, ''
from information_schema.views v
join information_schema.tables t on v.view_definition
  like concat('%`', replace(t.table_schema, '_', '\\_'), '`.`', replace(t.table_name, '_', '\\_'), '`%')
where v.table_schema = ? and not (t.table_schema = v.table_schema and t.table_name = v.table_name)
union all
select v.table_schema, v.table_name, r.routine_schema, r.routine_name, ''
from information_schema.views v
join information_schema.routines r on v.view_definition
  like concat('%`', replace(r.routine_schema, '_', '\\_'), '`.`', replace(r.routine_name, '_', '\\_'), '`(%')
where v.table_schema = ?"
);

/// One row: (data file, engine) of a general tablespace. Takes its name.
const TABLESPACE_FILE: &str = "\
select file_name, engine from information_schema.files
where tablespace_name = ? and file_type = 'TABLESPACE'";

/// A session's id, which scripts write as they read it.
pub(crate) fn process_id(id: &str) -> Result<&str, String> {
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
        Ok(id)
    } else {
        Err(format!("{id} is not a session id."))
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Read {
    Table,
    Columns,
    Constraints,
    Grants,
    Partitions,
    Indexes,
    Triggers,
    View,
    Privileges,
    /// MySQL 4.x's CREATE TABLE.
    Shown,
}

impl MySql {
    pub(super) fn table(&self) -> &'static str {
        if self.legacy {
            legacy::TABLE
        } else if self.maria {
            table::MARIADB_TABLE
        } else {
            table::MYSQL_TABLE
        }
    }

    pub(super) fn columns(&self) -> &'static str {
        if self.legacy {
            legacy::COLUMNS
        } else if self.maria {
            table::MARIADB_COLUMNS
        } else {
            table::MYSQL_COLUMNS
        }
    }

    pub(super) fn constraints(&self) -> &'static str {
        if self.legacy {
            legacy::CONSTRAINTS
        } else if self.maria {
            table::MARIADB_CONSTRAINTS
        } else {
            table::MYSQL_CONSTRAINTS
        }
    }

    pub(super) fn grants(&self) -> &'static str {
        if self.legacy {
            legacy::NONE
        } else if self.maria {
            table::MARIADB_GRANTS
        } else {
            table::GRANTS
        }
    }

    fn column_grants(&self) -> &'static str {
        if self.legacy {
            legacy::NONE
        } else if self.maria {
            table::MARIADB_COLUMN_GRANTS
        } else {
            table::COLUMN_GRANTS
        }
    }

    pub(super) fn indexes(&self) -> &'static str {
        if self.legacy {
            legacy::INDEXES
        } else if self.maria {
            table::MARIADB_INDEXES
        } else {
            table::MYSQL_INDEXES
        }
    }

    fn relation_reads(
        &self,
        folder: Folder,
        verb: Verb,
        o: &ScriptOptions,
    ) -> Vec<(&'static str, Read)> {
        let view = folder == Folder::Views;
        let creates = matches!(verb, Create | CreateFull | CreateOrReplace | Alter);
        if self.legacy {
            let mut reads = vec![
                (self.table(), Read::Table),
                (self.columns(), Read::Columns),
                (self.constraints(), Read::Constraints),
            ];
            if creates {
                reads.push((legacy::CREATE, Read::Shown));
            }
            return reads;
        }
        let mut reads = vec![
            (self.table(), Read::Table),
            (self.columns(), Read::Columns),
            (self.constraints(), Read::Constraints),
            (self.grants(), Read::Grants),
        ];
        if creates && !view {
            reads.push((table::PARTITIONS, Read::Partitions));
            reads.push((self.indexes(), Read::Indexes));
        }
        if verb == CreateFull {
            reads.push((table::TRIGGERS, Read::Triggers));
        }
        if view && creates {
            reads.push((table::VIEW, Read::View));
        }
        if matches!(verb, Grant | Revoke | CreateFull) || (o.grants && creates) {
            reads.push((self.column_grants(), Read::Privileges));
        }
        reads
    }

    fn relation_script(
        &self,
        folder: Folder,
        verb: Verb,
        schema: &str,
        name: &str,
        rows: &[Vec<Row>],
        o: &ScriptOptions,
    ) -> Result<Vec<String>, String> {
        let reads = self.relation_reads(folder, verb, o);
        let rows_of = |read: Read| -> &[Row] {
            reads
                .iter()
                .position(|(_, r)| *r == read)
                .and_then(|ix| rows.get(ix))
                .map_or(&[][..], Vec::as_slice)
        };
        let def = table::table_def(
            self.maria,
            schema,
            name,
            [
                rows_of(Read::Table),
                rows_of(Read::Columns),
                rows_of(Read::Constraints),
                rows_of(Read::Grants),
                rows_of(Read::Partitions),
            ],
        );
        if def.columns.is_empty() {
            return Err(format!("{schema}.{name} no longer exists."));
        }
        let privileges = if self.maria {
            table::privilege_rows(rows_of(Read::Privileges), 2)
        } else {
            rows_of(Read::Privileges).to_vec()
        };
        let privileges: Vec<ColumnPrivilege> = privileges
            .iter()
            .filter_map(ColumnPrivilege::from_row)
            .collect();
        if self.legacy && matches!(verb, Create | CreateFull) {
            let shown = rows_of(Read::Shown).first().map(|row| text(row, 1));
            let shown = shown.ok_or_else(|| format!("{schema}.{name} no longer exists."))?;
            return Ok(script::create_as_shown(&def, o, &shown));
        }
        let indexes = table::indexes(schema, name, rows_of(Read::Indexes));
        let view = folder == Folder::Views;
        Ok(match verb {
            Create | CreateOrReplace | Alter if view => {
                let row = rows_of(Read::View)
                    .first()
                    .ok_or_else(|| format!("The definition of {schema}.{name} is not readable."))?;
                let source = ViewSource {
                    query: text(row, 0),
                    check_option: text(row, 1),
                    security: text(row, 2),
                };
                let verb = match verb {
                    Create => "CREATE",
                    CreateOrReplace => "CREATE OR REPLACE",
                    _ => "ALTER",
                };
                script::create_view(&def, &source, verb, o, &privileges)
            }
            Drop if view => vec![script::drop_view(&def, o)],
            SelectAll => vec![script::select_all(&def, o)],
            Select => vec![script::select(&def, o)],
            Insert => vec![script::insert(&def, o)],
            Update => vec![script::update(&def, o)],
            Delete => vec![script::delete(&def, o)],
            Create | CreateOrReplace => script::create(&def, o, &indexes, None, &privileges),
            CreateFull => {
                let extras = script::Extras {
                    triggers: rows_of(Read::Triggers)
                        .iter()
                        .map(|row| [0, 1, 2, 3].map(|ix| text(row, ix)))
                        .collect(),
                };
                script::create(&def, o, &indexes, Some(&extras), &privileges)
            }
            Drop => vec![script::drop(&def, o)],
            Grant => script::grant(&def, o, &privileges),
            Revoke => script::revoke(&def, o, &privileges),
            Alter => vec![script::alter(&def, o)],
            // Only procedures and functions run.
            Execute | ExecuteBind => Vec::new(),
        })
    }
}
