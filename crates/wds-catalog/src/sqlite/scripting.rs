//! Script Object for SQLite. CREATE is the statement SQLite keeps, as it was
//! written; CREATE (Full) adds a table's indexes and triggers. The other
//! scripts are WDS's own.

use super::{DATA_COLUMNS, Sqlite, ddl};
use crate::scripts::{Reads, ScriptOptions, Scripted, Scripts, Verb};
use crate::tree::text;
use crate::{Folder, Row};

use Verb::*;

const DATA: &[Verb] = &[SelectAll, Select, Insert, Update, Delete];

/// One row: the object's statement; NULL for what SQLite makes itself.
/// Takes the database and the name. Only `main`'s schema table can be read
/// without naming it.
const DEFINITION: &str = "\
select sql from sqlite_schema where ?1 = 'main' and name = ?2";

/// A table's statement, then its indexes' and triggers'. Takes the
/// database and the table.
const FULL_DEFINITION: &str = "\
select sql from sqlite_schema
where ?1 = 'main' and tbl_name = ?2 and sql is not null
order by case type when 'table' then 0 when 'index' then 1 else 2 end, name";

impl Scripts for Sqlite {
    fn menu(&self, folder: Option<Folder>) -> &'static [&'static [Verb]] {
        match folder {
            Some(Folder::Tables) => &[DATA, &[Create, CreateFull, Alter, Drop]],
            Some(Folder::SystemTables) => &[&[SelectAll, Select], &[Create]],
            Some(Folder::Views) => &[&[SelectAll, Select], &[Create, Drop]],
            Some(Folder::Indexes | Folder::Triggers) => &[&[Create, Drop]],
            _ => &[],
        }
    }

    fn scripted(&self, folder: Option<Folder>) -> &'static [Verb] {
        match folder {
            Some(Folder::Tables) => &[
                SelectAll, Select, Insert, Update, Delete, Create, CreateFull, Alter, Drop,
            ],
            Some(Folder::SystemTables) => &[SelectAll, Select, Create],
            Some(Folder::Views) => &[SelectAll, Select, Create, Drop],
            Some(Folder::Indexes | Folder::Triggers) => &[Create, Drop],
            _ => &[],
        }
    }

    fn reads(&self, object: &Scripted, verb: Verb, _o: &ScriptOptions) -> Reads {
        let named = vec![object.schema.clone(), object.name.clone()];
        match verb {
            Create => vec![(DEFINITION, named)],
            CreateFull => vec![(FULL_DEFINITION, named)],
            Drop => Vec::new(),
            _ => vec![(DATA_COLUMNS, named)],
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
            ..
        } = object;
        let Some(folder) = folder else {
            return Err("A database is scripted by its objects.".into());
        };
        let own = if o.qualify {
            ddl::qualified(schema, name, o.quote)
        } else {
            ddl::name(name, o.quote)
        };
        let kind = match folder {
            Folder::Views => "VIEW",
            Folder::Indexes => "INDEX",
            Folder::Triggers => "TRIGGER",
            _ => "TABLE",
        };
        let exists = if o.conditional_drop { "IF EXISTS " } else { "" };
        let dropped = format!("DROP {kind} {exists}{own}");
        let read = rows.first().map_or(&[][..], Vec::as_slice);
        let gone = || format!("{} {schema}.{name} no longer exists.", folder.singular());
        match verb {
            Drop => Ok(vec![dropped]),
            Create | CreateFull => {
                if read.is_empty() && name.starts_with("sqlite_") {
                    return Err(format!(
                        "SQLite makes {name} itself: it has no CREATE of its own."
                    ));
                }
                if read.is_empty() {
                    return Err(gone());
                }
                let mut statements: Vec<String> = read
                    .iter()
                    .map(|row| text(row, 0))
                    .filter(|sql| !sql.trim().is_empty())
                    .map(|sql| sql.trim().trim_end_matches(';').to_owned())
                    .collect();
                if statements.is_empty() {
                    return Err(format!(
                        "SQLite makes {name} itself, for a key of its table: it has no CREATE of its own."
                    ));
                }
                if o.drop_first {
                    statements.insert(0, dropped);
                }
                Ok(statements)
            }
            _ => {
                let columns = columns(read);
                if columns.is_empty() {
                    return Err(gone());
                }
                Ok(vec![dml(&own, &columns, verb, o)])
            }
        }
    }

    fn dependency_reads(&self, _database: &str, _schema: Option<&str>) -> Reads {
        vec![(super::DEPENDENCIES, Vec::new())]
    }
}

struct Column {
    name: String,
    /// Its place in the primary key, from 1.
    key: Option<u32>,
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
        _ => format!("ALTER TABLE {table}\n{indent}ADD COLUMN <column_name> <datatype>"),
    }
}
