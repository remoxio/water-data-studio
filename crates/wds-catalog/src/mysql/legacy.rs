//! MySQL 4.x has no information_schema: its catalog is read with SHOW
//! statements. Each statement here is one of those, with a comment naming
//! the rows [`read`] makes of what it shows: those of the MySQL dialect's
//! query it stands for. A `?` takes a name, after LIKE a string.

use crate::Row;
use crate::tree::text;

/// No rows: what the server does not have.
pub const NONE: &str = "-- none";
/// (name, "1").
pub const DATABASES: &str = "SHOW DATABASES -- databases";
/// (name).
pub const SCHEMAS: &str = "SHOW DATABASES -- schemas";
/// (database, name). Takes the database.
pub const TABLES: &str = "SHOW TABLES FROM ? -- tables";
/// (name, "table"). Takes the database.
pub const OBJECTS: &str = "SHOW TABLES FROM ? -- objects";
/// (database, name) of the database connected to.
pub const DATA_TABLES: &str = "SHOW TABLES -- data tables";
/// One row as `table::MYSQL_TABLE`'s. Takes the database and table.
pub const TABLE: &str = "SHOW TABLE STATUS FROM ? LIKE ? -- table";
/// (name, "name (type)"). Takes the database and table.
pub const TABLE_COLUMNS: &str = "SHOW COLUMNS FROM ?.? -- tree columns";
/// (name, type). Takes the database and table.
pub const COLUMN_TYPES: &str = "SHOW COLUMNS FROM ?.? -- column types";
/// As `table::MYSQL_COLUMNS`. Takes the database and table.
pub const COLUMNS: &str = "SHOW COLUMNS FROM ?.? -- columns";
/// As `DATA_COLUMNS`. Takes the database and table.
pub const DATA_COLUMNS: &str = "SHOW COLUMNS FROM ?.? -- data columns";
/// (name, name). Takes the database and table.
pub const TABLE_INDEXES: &str = "SHOW INDEX FROM ?.? -- tree indexes";
/// (position, "column (ASC)"). Takes the database, table and index.
pub const INDEX_COLUMNS: &str = "SHOW INDEX FROM ?.? -- index columns";
/// As `table::MYSQL_INDEXES`. Takes the database, table and index, empty
/// for all.
pub const INDEXES: &str = "SHOW INDEX FROM ?.? -- indexes";
/// (name, name). Takes the database and table.
pub const TABLE_CONSTRAINTS: &str = "SHOW CREATE TABLE ?.? -- tree constraints";
/// (column, column). Takes the database, table and constraint.
pub const CONSTRAINT_COLUMNS: &str = "SHOW CREATE TABLE ?.? -- constraint columns";
/// As `table::MYSQL_CONSTRAINTS`. Takes the database and table.
pub const CONSTRAINTS: &str = "SHOW CREATE TABLE ?.? -- constraints";
/// (table, its CREATE TABLE), as the server writes it. Takes the database
/// and table.
pub const CREATE: &str = "SHOW CREATE TABLE ?.? -- create";
/// (id, "id - user (host) - command").
pub const PROCESSES: &str = "SHOW PROCESSLIST -- processes";

/// A statement's column names and rows.
pub type Shown = (Vec<String>, Vec<Row>);

/// The rows of one of the statements above, `run` running SQL; `None` for
/// any other statement.
pub fn read(
    sql: &str,
    params: &[&str],
    run: &mut dyn FnMut(&str) -> Result<Shown, String>,
) -> Option<Result<Vec<Row>, String>> {
    let param = |ix: usize| params.get(ix).copied().unwrap_or_default();
    let statement = inline(sql.split(" -- ").next().unwrap_or_default(), params);
    let some = |rows: Vec<Vec<String>>| -> Vec<Row> {
        rows.into_iter()
            .map(|row| row.into_iter().map(Some).collect())
            .collect()
    };
    let rows = |shown: Result<Shown, String>, shape: &dyn Fn(&Cells) -> Vec<String>| {
        shown.map(|(columns, rows)| {
            let shaped = rows
                .iter()
                .map(|row| shape(&Cells(&columns, row)))
                .collect();
            some(shaped)
        })
    };
    Some(match sql {
        NONE => Ok(Vec::new()),
        DATABASES => rows(run(&statement), &|c| vec![c.at(0), "1".into()]),
        SCHEMAS => rows(run(&statement), &|c| vec![c.at(0)]),
        TABLES => rows(run(&statement), &|c| vec![param(0).into(), c.at(0)]),
        OBJECTS => rows(run(&statement), &|c| vec![c.at(0), "table".into()]),
        DATA_TABLES => run("SELECT DATABASE()").and_then(|(_, db)| {
            let db = db.first().map(|row| text(row, 0)).unwrap_or_default();
            rows(run(&statement), &|c| vec![db.clone(), c.at(0)])
        }),
        TABLE => run(&statement).map(|(columns, rows)| {
            let shaped = rows
                .iter()
                .map(|row| Cells(&columns, row))
                .filter(|c| c.get("Name") == param(1))
                .map(|c| {
                    // 4.1 calls it Engine, 4.0 Type.
                    let engine = c.value("Engine").or_else(|| c.value("Type"));
                    let engine = engine.unwrap_or_default();
                    // InnoDB's tells its free space and foreign keys there.
                    let comment = match engine.eq_ignore_ascii_case("InnoDB") {
                        true => String::new(),
                        false => c.get("Comment"),
                    };
                    let options = c.get("Create_options");
                    vec![engine, String::new(), comment, options]
                        .into_iter()
                        .chain(["".into(), "BASE TABLE".into(), "".into()])
                        .collect()
                })
                .collect();
            some(shaped)
        }),
        TABLE_COLUMNS => rows(run(&statement), &|c| {
            let (name, ty) = (c.get("Field"), c.get("Type"));
            let ty = match base_type(&ty) {
                base @ ("enum" | "set") => base.to_owned(),
                _ => ty,
            };
            vec![name.clone(), format!("{name} ({ty})")]
        }),
        COLUMN_TYPES => rows(run(&statement), &|c| vec![c.get("Field"), c.get("Type")]),
        COLUMNS => rows(run(&statement), &|c| {
            let ty = c.get("Type");
            let default = c.value("Default");
            vec![
                c.get("Field"),
                base_type(&ty).to_owned(),
                ty.clone(),
                if c.get("Null") == "YES" { "YES" } else { "NO" }.into(),
                default.clone().unwrap_or_default(),
                c.get("Extra"),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                if default.is_some() { "1" } else { "0" }.into(),
            ]
        }),
        DATA_COLUMNS => {
            let key = run(&inline("SHOW INDEX FROM ?.?", params)).map(|(columns, rows)| {
                rows.iter()
                    .map(|row| Cells(&columns, row))
                    .filter(|c| c.get("Key_name") == "PRIMARY")
                    .map(|c| (c.get("Column_name"), c.get("Seq_in_index")))
                    .collect::<Vec<_>>()
            });
            key.and_then(|key| {
                rows(run(&statement), &|c| {
                    let (name, ty) = (c.get("Field"), c.get("Type"));
                    let place = key.iter().find(|(column, _)| *column == name);
                    let hex = matches!(
                        base_type(&ty),
                        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob"
                    );
                    vec![
                        name.clone(),
                        ty,
                        place.map(|(_, at)| at.clone()).unwrap_or_default(),
                        "0".into(),
                        if hex { "1" } else { "0" }.into(),
                    ]
                })
            })
            // A column out of the key reads as no place in it.
            .map(|mut rows| {
                for row in &mut rows {
                    if row[2].as_deref() == Some("") {
                        row[2] = None;
                    }
                }
                rows
            })
        }
        TABLE_INDEXES => run(&statement).map(|(columns, rows)| {
            let mut names: Vec<String> = Vec::new();
            for row in &rows {
                let name = Cells(&columns, row).get("Key_name");
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            names.sort();
            some(
                names
                    .into_iter()
                    .map(|name| vec![name.clone(), name])
                    .collect(),
            )
        }),
        INDEX_COLUMNS => run(&statement).map(|(columns, rows)| {
            let shaped = rows
                .iter()
                .map(|row| Cells(&columns, row))
                .filter(|c| c.get("Key_name") == param(2))
                .map(|c| {
                    let order = match c.get("Collation").as_str() {
                        "A" => " (ASC)",
                        "D" => " (DESC)",
                        _ => "",
                    };
                    vec![
                        c.get("Seq_in_index"),
                        format!("{}{order}", c.get("Column_name")),
                    ]
                })
                .collect();
            some(shaped)
        }),
        INDEXES => run(&statement).map(|(columns, rows)| {
            let mut parts: Vec<Cells> = rows
                .iter()
                .map(|row| Cells(&columns, row))
                .filter(|c| param(2).is_empty() || c.get("Key_name") == param(2))
                .collect();
            parts.sort_by_key(|c| {
                let name = c.get("Key_name");
                let seq: u32 = c.get("Seq_in_index").parse().unwrap_or_default();
                (name != "PRIMARY", name, seq)
            });
            let shaped = parts
                .iter()
                .map(|c| {
                    let name = c.get("Key_name");
                    let unique = c.get("Non_unique") == "0";
                    let kind = match c.get("Comment").as_str() {
                        "FULLTEXT" => "FULLTEXT".to_owned(),
                        _ => c.value("Index_type").unwrap_or_else(|| "BTREE".into()),
                    };
                    let constraint = match (name.as_str(), unique) {
                        ("PRIMARY", _) => "PRIMARY KEY",
                        (_, true) => "UNIQUE",
                        _ => "",
                    };
                    vec![
                        name.clone(),
                        if unique { "1" } else { "0" }.into(),
                        kind,
                        c.get("Column_name"),
                        String::new(),
                        c.get("Collation"),
                        c.get("Sub_part"),
                        String::new(),
                        String::new(),
                        constraint.into(),
                        String::new(),
                    ]
                })
                .collect();
            some(shaped)
        }),
        TABLE_CONSTRAINTS | CONSTRAINT_COLUMNS | CONSTRAINTS => run(&statement).map(|(_, rows)| {
            let create = rows.first().map(|row| text(row, 1)).unwrap_or_default();
            let mut keys = keys(param(0), &create);
            keys.sort_by_key(|key| (key.kind != "PRIMARY KEY", key.name.clone()));
            let shaped = match sql {
                TABLE_CONSTRAINTS => keys
                    .into_iter()
                    .map(|key| vec![key.name.clone(), key.name])
                    .collect(),
                CONSTRAINT_COLUMNS => keys
                    .into_iter()
                    .filter(|key| key.name == param(2))
                    .flat_map(|key| key.columns)
                    .map(|column| vec![column.clone(), column])
                    .collect(),
                _ => keys
                    .into_iter()
                    .map(|key| {
                        vec![
                            key.name,
                            key.kind.into(),
                            key.columns.join("\u{1}"),
                            key.ref_schema,
                            key.ref_table,
                            key.ref_columns.join("\u{1}"),
                            String::new(),
                            key.on_delete,
                            key.on_update,
                            "YES".into(),
                        ]
                    })
                    .collect(),
            };
            some(shaped)
        }),
        CREATE => run(&statement).map(|(_, rows)| rows),
        PROCESSES => rows(run(&statement), &|c| {
            let id = c.get("Id");
            let host = match c.get("Host") {
                host if host.is_empty() => host,
                host => format!(" ({host})"),
            };
            let user = c.value("User").unwrap_or_else(|| "?".into());
            let label = format!("{id} - {user}{host} - {}", c.get("Command"));
            vec![id, label]
        }),
        _ => return None,
    })
}

/// A row's cells by their column's name.
struct Cells<'a>(&'a [String], &'a Row);

impl Cells<'_> {
    fn value(&self, column: &str) -> Option<String> {
        let ix = self.0.iter().position(|c| c.eq_ignore_ascii_case(column))?;
        self.1.get(ix).cloned().flatten()
    }

    fn get(&self, column: &str) -> String {
        self.value(column).unwrap_or_default()
    }

    fn at(&self, ix: usize) -> String {
        text(self.1, ix)
    }
}

/// `int(11) unsigned` is an int.
fn base_type(column_type: &str) -> &str {
    let end = column_type
        .find(|c: char| c == '(' || c.is_whitespace())
        .unwrap_or(column_type.len());
    &column_type[..end]
}

/// `statement` with its `?`s filled: names quoted, a string after LIKE.
fn inline(statement: &str, params: &[&str]) -> String {
    let mut parts = statement.split('?');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for (part, param) in parts.zip(params.iter().chain(std::iter::repeat(&""))) {
        if out.trim_end().ends_with("LIKE") {
            let escaped: String = param
                .chars()
                .flat_map(|c| match c {
                    '\\' | '\'' | '%' | '_' => vec!['\\', c],
                    c => vec![c],
                })
                .collect();
            out.push_str(&format!("'{escaped}'"));
        } else {
            out.push_str(&format!("`{}`", param.replace('`', "``")));
        }
        out.push_str(part);
    }
    out
}

/// A key of a CREATE TABLE as SHOW CREATE TABLE writes it.
#[derive(Debug, Default, PartialEq)]
struct Key {
    name: String,
    kind: &'static str,
    columns: Vec<String>,
    ref_schema: String,
    ref_table: String,
    ref_columns: Vec<String>,
    on_delete: String,
    on_update: String,
}

/// The primary, unique and foreign keys of `create`, a table of `schema`.
/// shortcut: reads the names quoted, as `sql_quote_show_create` (on by
/// default) has them; unquoted names would need a real lexer.
fn keys(schema: &str, create: &str) -> Vec<Key> {
    let mut keys = Vec::new();
    for line in create.lines().map(|line| line.trim().trim_end_matches(',')) {
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("PRIMARY KEY") {
            keys.push(Key {
                name: "PRIMARY".into(),
                kind: "PRIMARY KEY",
                columns: names(line),
                ..Default::default()
            });
        } else if upper.starts_with("UNIQUE ") {
            let mut names = names(line).into_iter();
            keys.push(Key {
                name: names.next().unwrap_or_default(),
                kind: "UNIQUE",
                columns: names.collect(),
                ..Default::default()
            });
        } else if let Some(at) = upper.find("REFERENCES")
            && upper.contains("FOREIGN KEY")
        {
            let (head, refs) = (&line[..at], &line[at + "REFERENCES".len()..]);
            let mut columns = names(head);
            let name = match upper.starts_with("CONSTRAINT") && !columns.is_empty() {
                true => columns.remove(0),
                false => String::new(),
            };
            let open = refs.find('(').unwrap_or(refs.len());
            let close = refs.find(')').map_or(refs.len(), |at| at + 1).max(open);
            let mut table = names(&refs[..open]);
            let ref_table = table.pop().unwrap_or_default();
            let rule = |verb: &str| {
                let after = &refs[close..];
                let at = after.to_ascii_uppercase().find(verb)?;
                let rest = after[at + verb.len()..].trim_start();
                let end = rest.to_ascii_uppercase().find(" ON ").unwrap_or(rest.len());
                Some(rest[..end].trim().to_uppercase())
            };
            keys.push(Key {
                name,
                kind: "FOREIGN KEY",
                columns,
                ref_schema: table.pop().unwrap_or_else(|| schema.to_owned()),
                ref_table,
                ref_columns: names(&refs[open..close]),
                on_delete: rule("ON DELETE").unwrap_or_else(|| "NO ACTION".into()),
                on_update: rule("ON UPDATE").unwrap_or_else(|| "NO ACTION".into()),
            });
        }
    }
    keys
}

/// The quoted names in `text`, in order.
fn names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '`' {
            continue;
        }
        let mut name = String::new();
        while let Some(c) = chars.next() {
            match c {
                '`' if chars.peek() == Some(&'`') => {
                    chars.next();
                    name.push('`');
                }
                '`' => break,
                c => name.push(c),
            }
        }
        names.push(name);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_names_and_strings() {
        assert_eq!(
            inline("SHOW COLUMNS FROM ?.?", &["db", "we`ird"]),
            "SHOW COLUMNS FROM `db`.`we``ird`"
        );
        assert_eq!(
            inline("SHOW TABLE STATUS FROM ? LIKE ?", &["db", "a_b'c"]),
            "SHOW TABLE STATUS FROM `db` LIKE 'a\\_b\\'c'"
        );
    }

    #[test]
    fn reads_keys_of_create_table() {
        let create = "CREATE TABLE `orders` (
  `id` int(11) NOT NULL auto_increment,
  `customer` int(11) NOT NULL default '0',
  `code` varchar(10) NOT NULL default '',
  PRIMARY KEY  (`id`),
  UNIQUE KEY `code` (`code`(5),`customer`),
  KEY `customer` (`customer`),
  CONSTRAINT `0_12` FOREIGN KEY (`customer`) REFERENCES `crm`.`customers` (`id`) ON DELETE SET NULL ON UPDATE CASCADE,
  FOREIGN KEY (`code`) REFERENCES `codes` (`code`)
) TYPE=InnoDB";
        let keys = keys("shop", create);
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[0].columns, ["id"]);
        assert_eq!(
            (keys[1].name.as_str(), &keys[1].columns[..]),
            ("code", &["code".to_owned(), "customer".to_owned()][..])
        );
        assert_eq!(
            keys[2],
            Key {
                name: "0_12".into(),
                kind: "FOREIGN KEY",
                columns: vec!["customer".into()],
                ref_schema: "crm".into(),
                ref_table: "customers".into(),
                ref_columns: vec!["id".into()],
                on_delete: "SET NULL".into(),
                on_update: "CASCADE".into(),
            }
        );
        assert_eq!(
            (keys[3].ref_schema.as_str(), keys[3].on_delete.as_str()),
            ("shop", "NO ACTION")
        );
    }

    #[test]
    fn shapes_shown_rows() {
        let shown = |columns: &[&str], rows: &[&[Option<&str>]]| -> Shown {
            (
                columns.iter().map(|c| (*c).to_owned()).collect(),
                rows.iter()
                    .map(|row| row.iter().map(|v| v.map(str::to_owned)).collect())
                    .collect(),
            )
        };
        let columns = ["Field", "Type", "Null", "Key", "Default", "Extra"];
        let mut ran = Vec::new();
        let rows = read(DATA_COLUMNS, &["db", "t"], &mut |sql| {
            ran.push(sql.to_owned());
            Ok(match sql.starts_with("SHOW INDEX") {
                true => shown(
                    &[
                        "Table",
                        "Non_unique",
                        "Key_name",
                        "Seq_in_index",
                        "Column_name",
                    ],
                    &[&[Some("t"), Some("0"), Some("PRIMARY"), Some("1"), Some("b")]],
                ),
                false => shown(
                    &columns,
                    &[
                        &[
                            Some("a"),
                            Some("blob"),
                            Some("YES"),
                            Some(""),
                            None,
                            Some(""),
                        ],
                        &[
                            Some("b"),
                            Some("int(11)"),
                            Some(""),
                            Some("PRI"),
                            Some("0"),
                            Some(""),
                        ],
                    ],
                ),
            })
        });
        assert_eq!(
            ran,
            ["SHOW INDEX FROM `db`.`t`", "SHOW COLUMNS FROM `db`.`t`"]
        );
        let rows = rows.unwrap().unwrap();
        assert_eq!(rows[0][2], None);
        assert_eq!(rows[0][4].as_deref(), Some("1"));
        assert_eq!(rows[1][2].as_deref(), Some("1"));
        let rows = read(COLUMNS, &["db", "t"], &mut |_| {
            Ok(shown(
                &columns,
                &[&[
                    Some("b"),
                    Some("int(11) unsigned"),
                    Some(""),
                    Some("PRI"),
                    None,
                    Some("auto_increment"),
                ]],
            ))
        });
        let row = &rows.unwrap().unwrap()[0];
        assert_eq!(row[1].as_deref(), Some("int"));
        assert_eq!(row[3].as_deref(), Some("NO"));
        assert_eq!(row[10].as_deref(), Some("0"));
        assert!(read("select 1", &[], &mut |_| unreachable!()).is_none());
        assert_eq!(
            read(NONE, &[], &mut |_| unreachable!()),
            Some(Ok(Vec::new()))
        );
    }
}
