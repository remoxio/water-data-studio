//! Script Object for Db2. CREATE is built from the catalog: a table from
//! its definition as the table form reads it; a view, MQT, trigger or SQL
//! routine is the statement Db2 kept of it.

use super::forms::{
    alter_grants, index_options, made_by, named_after, routine_name, sequence_options,
};
use super::{DATA_COLUMNS, Db2, ddl, table};
use crate::forms::Forms;
use crate::index::{IndexColumn, IndexDef};
use crate::scripts::{Reads, ScriptOptions, Scripted, Scripts, Verb};
use crate::tree::text;
use crate::{Folder, Kind, Row};

use Verb::*;

const DATA: &[Verb] = &[SelectAll, Select, Insert, Update, Delete];
const PRIVILEGES: &[Verb] = &[Grant, Revoke];
const REPLACED: &[Verb] = &[Create, CreateOrReplace, Drop];

impl Scripts for Db2 {
    fn menu(&self, folder: Option<Folder>) -> &'static [&'static [Verb]] {
        match folder {
            None | Some(Folder::Indexes | Folder::Constraints) => &[&[Create, Drop]],
            Some(Folder::Tables) => &[DATA, &[Create, CreateFull, Alter, Drop], PRIVILEGES],
            Some(Folder::Views) => &[&[SelectAll, Select], REPLACED, PRIVILEGES],
            Some(Folder::MaterializedViews) => &[&[SelectAll, Select], &[Create, Drop], PRIVILEGES],
            Some(Folder::SystemTables | Folder::SystemViews) => &[&[SelectAll, Select]],
            Some(Folder::Nicknames) => &[&[SelectAll, Select], &[Drop]],
            Some(Folder::Procedures | Folder::Functions) => &[REPLACED, &[Execute], PRIVILEGES],
            Some(Folder::SystemProcedures | Folder::SystemFunctions) => &[&[Execute]],
            Some(Folder::Triggers | Folder::Synonyms) => &[REPLACED],
            Some(Folder::Sequences) => &[&[Create, Alter, Drop], PRIVILEGES],
            Some(
                Folder::Datatypes
                | Folder::Modules
                | Folder::Variables
                | Folder::Packages
                | Folder::Tablespaces
                | Folder::BufferPools
                | Folder::Wrappers
                | Folder::RemoteServers
                | Folder::Processes,
            ) => &[&[Drop]],
            _ => &[],
        }
    }

    fn scripted(&self, folder: Option<Folder>) -> &'static [Verb] {
        match folder {
            None | Some(Folder::Indexes | Folder::Constraints) => &[Create, Drop],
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
            Some(Folder::SystemTables | Folder::SystemViews) => &[SelectAll, Select],
            Some(Folder::Nicknames) => &[SelectAll, Select, Drop],
            Some(Folder::Procedures | Folder::Functions) => {
                &[Create, CreateOrReplace, Drop, Execute, Grant, Revoke]
            }
            Some(Folder::SystemProcedures | Folder::SystemFunctions) => &[Execute],
            Some(Folder::Triggers | Folder::Synonyms) => REPLACED,
            Some(Folder::Sequences) => &[Create, Alter, Drop, Grant, Revoke],
            Some(
                Folder::Datatypes
                | Folder::Modules
                | Folder::Variables
                | Folder::Packages
                | Folder::Tablespaces
                | Folder::BufferPools
                | Folder::Wrappers
                | Folder::RemoteServers
                | Folder::Processes,
            ) => &[Drop],
            _ => &[],
        }
    }

    fn reads(&self, object: &Scripted, verb: Verb, _: &ScriptOptions) -> Reads {
        let Scripted {
            folder,
            schema,
            name,
            table,
        } = object;
        let Some(folder) = folder else {
            return Vec::new();
        };
        let pair = vec![schema.clone(), name.clone()];
        match (folder, verb) {
            (Folder::Synonyms, Drop) => self.synonym_reads(schema, name),
            (_, Drop) => Vec::new(),
            (_, SelectAll | Select | Insert | Update | Delete) => vec![(DATA_COLUMNS, pair)],
            (Folder::Tables, Alter) => vec![(DATA_COLUMNS, pair)],
            (Folder::Tables, _) => {
                let mut reads = self.table_reads(schema, name);
                if verb == CreateFull {
                    reads.push((TABLE_INDEXES, pair.clone()));
                    reads.push((TABLE_TRIGGERS, pair));
                }
                reads
            }
            (_, Execute) => vec![(ARGUMENTS, pair)],
            (Folder::Views | Folder::MaterializedViews, _) => self.view_reads(schema, name),
            (Folder::Triggers, _) => self.trigger_reads(Kind::Trigger, schema, table, name),
            (Folder::Procedures | Folder::Functions, _) => self.routine_reads(schema, name),
            (Folder::Sequences, _) => self.sequence_reads(schema, name),
            (Folder::Synonyms, _) => self.synonym_reads(schema, name),
            (Folder::Indexes, _) => self.index_reads(schema, table, name),
            (Folder::Constraints, _) => self.table_reads(schema, table),
            _ => Vec::new(),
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
        let Some(folder) = *folder else {
            return Ok(vec![match verb {
                Drop => ddl::drop_schema(schema, o.quote),
                _ => ddl::create_schema(schema, o.quote),
            }]);
        };
        let own = |object: &str| match o.qualify {
            true => ddl::qualified(schema, object, o.quote),
            false => ddl::name(object, o.quote),
        };
        let gone = || format!("{} {schema}.{name} no longer exists.", folder.singular());
        let dropped = || -> Result<String, String> {
            let server_level = |kind: &str| format!("DROP {kind} {}", ddl::name(name, o.quote));
            Ok(match folder {
                Folder::Constraints => format!(
                    "ALTER TABLE {} DROP CONSTRAINT {}",
                    own(table),
                    ddl::name(name, o.quote)
                ),
                Folder::Procedures | Folder::Functions => {
                    let routine = match o.qualify {
                        true => routine_name(schema, name, o.quote),
                        false => routine_name("", name, o.quote),
                    };
                    format!("DROP {} {routine}", self.routine_kind(folder))
                }
                Folder::Synonyms => {
                    let def = self.synonym_def(schema, name, rows).unwrap_or_default();
                    match def.kind.as_str() {
                        "" => format!("DROP ALIAS {}", own(name)),
                        kind => format!("DROP ALIAS {} FOR {kind}", own(name)),
                    }
                }
                Folder::Tablespaces => server_level("TABLESPACE"),
                Folder::BufferPools => server_level("BUFFERPOOL"),
                Folder::Wrappers => server_level("WRAPPER"),
                Folder::RemoteServers => server_level("SERVER"),
                Folder::Processes => format!(
                    "CALL SYSPROC.ADMIN_CMD('FORCE APPLICATION ({})')",
                    process_id(name)?
                ),
                _ => format!("DROP {} {}", drop_kind(folder), own(name)),
            })
        };
        match verb {
            Drop => return Ok(vec![dropped()?]),
            SelectAll | Select | Insert | Update | Delete => {
                return data_script(&own(name), rows, verb, o).ok_or_else(gone);
            }
            Alter if folder == Folder::Tables => {
                return data_script(&own(name), rows, verb, o).ok_or_else(gone);
            }
            Execute => {
                let routine = match o.qualify {
                    true => ddl::qualified(schema, base_name(name), o.quote),
                    false => ddl::name(base_name(name), o.quote),
                };
                let arguments = rows.first().map_or(&[][..], Vec::as_slice);
                if arguments.is_empty() {
                    return Err(gone());
                }
                return Ok(vec![execute(&routine, arguments, folder)]);
            }
            _ => {}
        }
        let mut statements = Vec::new();
        if o.drop_first && verb == Create {
            statements.push(dropped()?);
        }
        let granted = |object: String, grants: &[crate::table::Grant]| match verb {
            Revoke => alter_grants(&object, grants, &[], o.quote),
            _ => alter_grants(&object, &[], grants, o.quote),
        };
        match folder {
            Folder::Tables => {
                let mut def = self.table_def(schema, name, rows);
                if def.columns.is_empty() {
                    return Err(gone());
                }
                let object = format!("TABLE {}", own(name));
                if matches!(verb, Grant | Revoke) {
                    return Ok(granted(object, &def.grants));
                }
                if !o.qualify {
                    def.schema.clear();
                }
                statements.extend(table::create(&def, o.quote));
                if verb == CreateFull {
                    let made = rows.get(6).map_or(&[][..], Vec::as_slice);
                    for mut index in indexes(schema, name, made) {
                        if !o.qualify {
                            index.schema.clear();
                        }
                        statements.extend(self.create_index(&index, o.quote));
                    }
                    for row in rows.get(7).into_iter().flatten() {
                        statements.push(text(row, 0).trim().to_owned());
                    }
                }
                if verb == CreateFull || o.grants {
                    statements.extend(granted(object, &def.grants));
                }
            }
            Folder::Views | Folder::MaterializedViews => {
                let def = self
                    .view_def(schema, name, rows, o.quote)
                    .ok_or_else(gone)?;
                let object = format!("TABLE {}", own(name));
                if matches!(verb, Grant | Revoke) {
                    return Ok(granted(object, &def.grants));
                }
                let word = match folder {
                    Folder::Views => "VIEW",
                    _ => "TABLE",
                };
                statements.push(remade(&def.source, creates(verb), word, &own(name)));
                if !def.comment.trim().is_empty() {
                    statements.push(format!(
                        "COMMENT ON TABLE {} IS {}",
                        own(name),
                        ddl::literal(def.comment.trim())
                    ));
                }
                if o.grants {
                    statements.extend(granted(object, &def.grants));
                }
            }
            Folder::Triggers => {
                let made = rows
                    .first()
                    .and_then(|rows| rows.first())
                    .map(|row| text(row, 0))
                    .ok_or_else(gone)?;
                statements.push(remade(&made, creates(verb), "TRIGGER", &own(name)));
            }
            Folder::Procedures | Folder::Functions => {
                let def = self.routine_def(folder, schema, name, rows, o.quote)?;
                let object = format!(
                    "{} {}",
                    self.routine_kind(folder),
                    routine_name(schema, name, o.quote)
                );
                if matches!(verb, Grant | Revoke) {
                    return Ok(granted(object, &def.grants));
                }
                let kind = self.routine_kind(folder);
                let routine = own(base_name(name));
                statements.push(remade(&def.source, creates(verb), kind, &routine));
                if o.grants {
                    statements.extend(granted(object, &def.grants));
                }
            }
            Folder::Sequences => {
                let mut def = self.sequence_def(schema, name, rows).ok_or_else(gone)?;
                let object = format!("SEQUENCE {}", own(name));
                match verb {
                    Grant | Revoke => return Ok(granted(object, &def.grants)),
                    Alter => {
                        let options = sequence_options(&def, false).join(" ");
                        return Ok(vec![format!("ALTER SEQUENCE {}\n{options}", own(name))]);
                    }
                    _ => {}
                }
                if !o.qualify {
                    def.schema.clear();
                }
                if !o.grants {
                    def.grants.clear();
                }
                statements.extend(self.create_sequence(&def, o.quote));
            }
            Folder::Synonyms => {
                let def = self.synonym_def(schema, name, rows).ok_or_else(gone)?;
                let target = match def.target.as_slice() {
                    [schema, object] => ddl::qualified(schema, object, o.quote),
                    _ => return Err(gone()),
                };
                let kind = match def.kind.as_str() {
                    "" => String::new(),
                    kind => format!("{kind} "),
                };
                statements.push(format!(
                    "{} ALIAS {} FOR {kind}{target}",
                    creates(verb),
                    own(name)
                ));
            }
            Folder::Indexes => {
                let mut def = self.index_def(schema, table, name, rows).ok_or_else(gone)?;
                if !o.qualify {
                    def.schema.clear();
                }
                statements.extend(self.create_index(&def, o.quote));
            }
            Folder::Constraints => {
                let def = self.table_def(schema, table, rows);
                let constraint = def
                    .constraints
                    .iter()
                    .find(|c| c.name == *name)
                    .ok_or_else(gone)?;
                statements.push(format!(
                    "ALTER TABLE {}\n{}ADD {}",
                    own(table),
                    " ".repeat(o.indent),
                    table::constraint_sql(constraint, o.quote)
                ));
            }
            _ => return Err(format!("{} is not scripted.", folder.singular())),
        }
        Ok(statements)
    }

    fn dependency_reads(&self, _database: &str, schema: Option<&str>) -> Reads {
        vec![(DEPENDENCIES, vec![schema.unwrap_or_default().to_owned()])]
    }
}

/// What uses what: views, MQTs and aliases what they are made of, tables
/// those their foreign keys reference. Takes the schema, empty for all.
const DEPENDENCIES: &str = "\
with p(s) as (values (cast(? as varchar(128))))
select rtrim(d.tabschema), d.tabname, rtrim(d.bschema), d.bname, ''
from syscat.tabdep d, p
where (p.s = '' or d.tabschema = p.s) and d.btype in ('T', 'V', 'S', 'A', 'N', 'U', 'W', 'G')
  and not (d.tabschema = d.bschema and d.tabname = d.bname)
union all
select rtrim(r.tabschema), r.tabname, rtrim(r.reftabschema), r.reftabname, ''
from syscat.references r, p
where (p.s = '' or r.tabschema = p.s)";

/// The indexes of a table its constraints did not make: (schema, name,
/// unique rule, type, column, A/D/I order, expression, comment, then the
/// options as the index form reads them), a row per column. Takes the
/// schema and the table.
const TABLE_INDEXES: &str = "\
select rtrim(i.indschema), i.indname, i.uniquerule, i.indextype, u.colname, u.colorder, u.text,
  i.remarks, i.reverse_scans, i.pctfree, i.level2pctfree, i.minpctused, i.pagesplit, i.compression
from syscat.indexes i
join syscat.indexcoluse u on u.indschema = i.indschema and u.indname = i.indname
where i.tabschema = ? and i.tabname = ? and i.system_required = 0
order by i.indname, u.colseq";

/// The statements that made a table's triggers, in the order they were.
const TABLE_TRIGGERS: &str = "\
select text from syscat.triggers where tabschema = ? and tabname = ? order by create_time";

/// A routine's parameters: (name, P/O/B/C for in, out, in and out or the
/// result, type, 'T' for a table function); one row of nulls but the last
/// when it takes none. The first routine of those of the name. Takes the
/// schema and the routine as the tree names it.
const ARGUMENTS: &str = concat!(
    "with p(s, n) as (values (cast(? as varchar(128)), cast(? as varchar(2000)))),
f as (
  select r.routineschema, r.specificname, r.functiontype
  from syscat.routines r
  join p on r.routineschema = p.s and (r.routinename = p.n or ",
    signature!(),
    " = p.n)
  where r.routinemodulename is null
  order by r.specificname
  fetch first 1 row only
)
select m.parmname, m.rowtype, m.typename, f.functiontype
from f
left join syscat.routineparms m on m.routineschema = f.routineschema
  and m.specificname = f.specificname
order by m.ordinal"
);

fn creates(verb: Verb) -> &'static str {
    match verb {
        CreateOrReplace => "CREATE OR REPLACE",
        _ => "CREATE",
    }
}

/// The statement Db2 kept, made by `create` and naming the object `name`
/// after its kind's `word` whatever it was written.
fn remade(statement: &str, create: &str, word: &str, name: &str) -> String {
    let marked = made_by(statement, "\0");
    match marked.split_once('\0') {
        Some((before, after)) => format!("{before}{create}{}", named_after(after, word, name)),
        None => marked,
    }
}

fn drop_kind(folder: Folder) -> &'static str {
    match folder {
        Folder::Views => "VIEW",
        Folder::Triggers => "TRIGGER",
        Folder::Sequences => "SEQUENCE",
        Folder::Indexes => "INDEX",
        Folder::Nicknames => "NICKNAME",
        Folder::Synonyms => "ALIAS",
        Folder::Datatypes => "TYPE",
        Folder::Variables => "VARIABLE",
        Folder::Modules => "MODULE",
        Folder::Packages => "PACKAGE",
        // An MQT is a table.
        _ => "TABLE",
    }
}

/// A connection's application handle.
fn process_id(name: &str) -> Result<&str, String> {
    match !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()) {
        true => Ok(name),
        false => Err(format!("{name} is not an application handle.")),
    }
}

/// A function's name without its parameters' types.
fn base_name(name: &str) -> &str {
    name.split('(').next().unwrap_or(name)
}

/// A procedure by CALL, its OUT parameters as `?`; a function in VALUES,
/// a table function in a SELECT.
fn execute(routine: &str, rows: &[Row], folder: Folder) -> String {
    let arguments: Vec<String> = rows
        .iter()
        .filter(|row| matches!(text(row, 1).as_str(), "P" | "O" | "B"))
        .map(|row| match (text(row, 1).as_str(), text(row, 0)) {
            ("O", _) => "?".to_owned(),
            (_, name) if name.is_empty() => format!("<{}>", text(row, 2)),
            (_, name) => format!("<{name}>"),
        })
        .collect();
    let call = format!("{routine}({})", arguments.join(", "));
    match folder {
        Folder::Procedures | Folder::SystemProcedures => format!("CALL {call}"),
        _ if rows.first().is_some_and(|row| text(row, 3) == "T") => {
            format!("SELECT *\nFROM TABLE({call})")
        }
        _ => format!("VALUES {call}"),
    }
}

/// The indexes of [`TABLE_INDEXES`]' rows.
fn indexes(schema: &str, table: &str, rows: &[Row]) -> Vec<IndexDef> {
    let mut defs: Vec<IndexDef> = Vec::new();
    for row in rows {
        let name = text(row, 1);
        if defs.last().is_none_or(|d| d.name != name) {
            let own = text(row, 0);
            defs.push(IndexDef {
                schema: if own.is_empty() {
                    schema.to_owned()
                } else {
                    own
                },
                name,
                table: table.to_owned(),
                unique: text(row, 2) != "D",
                method: match text(row, 3).as_str() {
                    "CLUS" => "CLUSTER".into(),
                    _ => "REGULAR".into(),
                },
                comment: text(row, 7),
                options: index_options(row, 8),
                ..IndexDef::default()
            });
        }
        let Some(def) = defs.last_mut() else {
            continue;
        };
        let expression = text(row, 6);
        match text(row, 5).as_str() {
            "I" => def.include.push(text(row, 4)),
            order => def.columns.push(IndexColumn {
                expression: !expression.is_empty(),
                name: match expression.is_empty() {
                    true => text(row, 4),
                    false => expression,
                },
                descending: order == "D",
            }),
        }
    }
    defs
}

struct Column {
    name: String,
    /// Its place in the primary key.
    key: Option<u32>,
    /// Generated always: no value is written to it.
    generated: bool,
}

/// From [`DATA_COLUMNS`]' rows; `None` when the object is gone.
fn data_script(
    table: &str,
    rows: &[Vec<Row>],
    verb: Verb,
    o: &ScriptOptions,
) -> Option<Vec<String>> {
    let columns: Vec<Column> = rows
        .first()?
        .iter()
        .map(|row| Column {
            name: text(row, 0),
            key: text(row, 2).parse().ok(),
            generated: text(row, 3) == "1",
        })
        .collect();
    (!columns.is_empty()).then(|| vec![dml(table, &columns, verb, o)])
}

/// SELECT, INSERT, UPDATE and DELETE templates, the values to fill in
/// written `<column>`; ALTER adds a column.
fn dml(table: &str, columns: &[Column], verb: Verb, o: &ScriptOptions) -> String {
    let indent = " ".repeat(o.indent);
    let name = |c: &Column| ddl::name(&c.name, o.quote);
    let mut key: Vec<&Column> = columns.iter().filter(|c| c.key.is_some()).collect();
    key.sort_by_key(|c| c.key);
    let condition = match key.is_empty() {
        true => "WHERE <condition>".to_owned(),
        false => {
            let terms: Vec<String> = key
                .iter()
                .map(|c| format!("{} = <{}>", name(c), c.name))
                .collect();
            format!("WHERE {}", terms.join(" AND "))
        }
    };
    let writable: Vec<&Column> = columns.iter().filter(|c| !c.generated).collect();
    match verb {
        SelectAll => format!("SELECT *\nFROM {table}"),
        Select => {
            let names: Vec<String> = columns.iter().map(name).collect();
            match o.format_select {
                true => format!(
                    "SELECT\n{indent}{}\nFROM {table}",
                    names.join(&format!(",\n{indent}"))
                ),
                false => format!("SELECT {}\nFROM {table}", names.join(", ")),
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
        _ => format!("ALTER TABLE {table}\n{indent}ADD COLUMN <column> <type>"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Folder, Row, execute, remade};

    #[test]
    fn made_again_under_the_name_wanted() {
        let made =
            "-- the stations in use\ncreate or replace view hydro.active_stations (id) as select 1";
        assert_eq!(
            remade(made, "CREATE", "VIEW", "ACTIVE_STATIONS"),
            "-- the stations in use\nCREATE view ACTIVE_STATIONS (id) as select 1"
        );
        let made = "CREATE FUNCTION hydro.cm_to_m(cm DECIMAL(9,1)) RETURNS DECIMAL";
        assert_eq!(
            remade(made, "CREATE OR REPLACE", "FUNCTION", "HYDRO.CM_TO_M"),
            "CREATE OR REPLACE FUNCTION HYDRO.CM_TO_M(cm DECIMAL(9,1)) RETURNS DECIMAL"
        );
    }

    fn row(cells: &[&str]) -> Row {
        cells.iter().map(|c| Some(c.to_string())).collect()
    }

    #[test]
    fn routines_called() {
        let rows = [
            row(&["P_ID", "P", "INTEGER", ""]),
            row(&["P_TOTAL", "O", "DECIMAL", ""]),
        ];
        assert_eq!(
            execute("HYDRO.STATION_REPORT", &rows, Folder::Procedures),
            "CALL HYDRO.STATION_REPORT(<P_ID>, ?)"
        );
        let rows = [
            row(&["", "P", "DECIMAL", "S"]),
            row(&["", "C", "DECIMAL", "S"]),
        ];
        assert_eq!(
            execute("HYDRO.CM_TO_M", &rows, Folder::Functions),
            "VALUES HYDRO.CM_TO_M(<DECIMAL>)"
        );
        let rows = [row(&["P_FROM", "P", "DATE", "T"])];
        assert_eq!(
            execute("HYDRO.READINGS_SINCE", &rows, Folder::Functions),
            "SELECT *\nFROM TABLE(HYDRO.READINGS_SINCE(<P_FROM>))"
        );
    }
}
