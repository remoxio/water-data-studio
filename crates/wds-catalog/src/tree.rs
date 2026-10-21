//! The server tree, the same for every dialect: what each node lists and
//! how. A dialect's [`Catalog`] supplies the queries.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::{Child, Dialect, Expand, Folder, Kind, Node, Query, Quote, Row, TablePart};

/// The queries behind a dialect's tree. Queries listing objects return
/// (schema, name) and, for indexes and constraints, their table; queries
/// listing a table's items return (name, label). Their columns need names
/// of their own, as they are counted from derived tables.
pub trait Catalog: Sync {
    /// The folders under the server, in order.
    fn server_nodes(&self) -> Vec<Node>;
    /// (name, "1" if it can be browsed). No parameters.
    fn databases(&self) -> &'static str;
    /// How a database groups its objects.
    fn layout(&self) -> Layout {
        Layout::Schemas
    }
    /// The database's schemas: (name). Runs in the database. No parameters.
    fn schemas(&self) -> &'static str;
    /// What a folder is called; SQL Server names some its own way.
    fn folder_label(&self, folder: Folder) -> &'static str {
        folder.label()
    }
    /// The folder of system objects shown first inside a folder.
    fn system_folder(&self, _folder: Folder) -> Option<Folder> {
        None
    }
    /// The users (`logins`) or roles of a database, or of the server.
    fn roles(&self, in_database: bool, logins: bool) -> &'static str;
    fn tablespaces(&self) -> &'static str;
    /// A procedure's or function's parameters, its result first: (name,
    /// label). Takes the schema and the routine; `None` where routines
    /// list nothing.
    fn routine_parameters(&self) -> Option<&'static str> {
        None
    }
    /// A package's functions and procedures: (name, overload, "1" for a
    /// function). Takes the schema and the package.
    fn package_members(&self) -> Option<&'static str> {
        None
    }
    /// A package member's parameters, as [`Self::routine_parameters`].
    /// Takes the schema, the package, the member and its overload.
    fn member_parameters(&self) -> Option<&'static str> {
        None
    }
    /// Whether objects in the tree show their schema, as SQL Server's and
    /// PostgreSQL's do; under a schema of their own they need not.
    fn qualifies_labels(&self) -> bool {
        true
    }
    /// What the role folders are called, in a database or on the server.
    fn roles_label(&self, _in_database: bool, logins: bool) -> &'static str {
        if logins { "Users" } else { "Groups" }
    }
    /// The roles (`roles`) or users a role is granted to; takes the role.
    /// `None` when roles list no members.
    fn role_members(&self, _roles: bool) -> Option<&'static str> {
        None
    }
    /// (id, label) of the server's sessions.
    fn processes(&self) -> &'static str;
    /// What Storage, Management, its Current Activity and Security hold.
    fn storage_nodes(&self) -> Vec<Node> {
        vec![Node::Tablespaces]
    }
    fn management_nodes(&self) -> Vec<Node> {
        vec![Node::CurrentActivity]
    }
    fn activity_nodes(&self) -> Vec<Node> {
        vec![Node::ProcessInfo]
    }
    fn security_nodes(&self) -> Vec<Node> {
        [false, true]
            .map(|logins| Node::Roles { db: None, logins })
            .into()
    }
    /// The folders under a schema, in order.
    fn folders(&self) -> &'static [Folder];
    /// The query listing a folder, and whether it takes the schema.
    fn folder_query(&self, folder: Folder) -> (&'static str, bool);
    fn parts(&self, of: Parts) -> &'static [TablePart];
    /// Takes the schema and table; `None` for Dependencies.
    fn part_query(&self, part: TablePart) -> Option<&'static str>;
    /// What a table uses: (kind, label, schema, name). Takes the schema and table.
    fn depends_on(&self) -> &'static str;
    /// What uses a table, as [`Self::depends_on`].
    fn referenced_by(&self) -> &'static str;
    /// Takes the schema, table and index.
    fn index_columns(&self) -> &'static str;
    /// Takes the schema, table and constraint.
    fn constraint_columns(&self) -> &'static str;
    /// What a SELECT of constants only says after them; Oracle needs a table.
    fn constants_from(&self) -> &'static str {
        ""
    }
}

/// How a database's objects are grouped in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Database › schemas › folders (PostgreSQL).
    Schemas,
    /// Database › folders, each holding every schema's objects (SQL Server).
    Folders,
    /// A database is a schema: database › folders (MySQL).
    DatabaseIsSchema,
    /// The one database the connection reaches: the server lists its
    /// schemas, the system's in a folder of their own (Oracle).
    Service,
}

/// What a relation node lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Parts {
    Table,
    /// A table listed as a dependency: no dependencies of its own.
    DependencyTable,
    View,
    DependencyView,
    MaterializedView,
    DependencyMaterializedView,
}

/// How to list a node's children with a query's rows.
#[derive(Clone, Copy)]
pub struct Lister {
    dialect: Dialect,
    list: fn(Dialect, &Node, &[Row]) -> Vec<Child>,
}

impl Lister {
    pub fn list(&self, parent: &Node, rows: &[Row]) -> Vec<Child> {
        (self.list)(self.dialect, parent, rows)
    }

    pub fn dialect(&self) -> Dialect {
        self.dialect
    }
}

impl std::fmt::Debug for Lister {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lister({:?})", self.dialect)
    }
}

pub fn expand(dialect: Dialect, node: &Node) -> Expand {
    let catalog = dialect.catalog();
    let query = |database: Option<&String>, sql: &'static str, params, list| {
        Expand::Query(Query {
            database: database.cloned(),
            sql,
            params,
            children: Lister { dialect, list },
        })
    };
    if let Some((db, schema, table, parts)) = relation(node) {
        let params = catalog
            .parts(parts)
            .iter()
            .filter_map(|part| catalog.part_query(*part))
            .flat_map(|_| [schema.clone(), table.clone()])
            .collect();
        return query(
            Some(db),
            counts(dialect, Counted::Parts(parts)),
            params,
            list_parts,
        );
    }
    match node {
        // The schemas are the database's, named by the first column.
        Node::Server if catalog.layout() == Layout::Service => {
            query(None, catalog.databases(), vec![], |dialect, _, rows| {
                let db = rows.first().map(|row| text(row, 0)).unwrap_or_default();
                let schemas = Node::Folder {
                    db,
                    schema: String::new(),
                    folder: Folder::Schemas,
                };
                std::iter::once(schemas)
                    .chain(dialect.catalog().server_nodes())
                    .map(Child::new)
                    .collect()
            })
        }
        Node::Server => fixed(catalog.server_nodes()),
        Node::Databases => query(None, catalog.databases(), vec![], |_, _, rows| {
            rows.iter()
                .map(|row| Child {
                    node: Node::Database { db: text(row, 0) },
                    empty: text(row, 1) == "0",
                })
                .collect()
        }),
        Node::Database { db } => match catalog.layout() {
            Layout::Folders => folders(dialect, db, dialect.completion().default_schema),
            Layout::DatabaseIsSchema => folders(dialect, db, db),
            Layout::Schemas | Layout::Service => {
                query(Some(db), catalog.schemas(), vec![], |_, parent, rows| {
                    let Node::Database { db } = parent else {
                        unreachable!("schemas are listed under a database");
                    };
                    let schemas = rows.iter().map(|row| {
                        Child::new(Node::Schema {
                            db: db.clone(),
                            schema: text(row, 0),
                        })
                    });
                    let roles = [false, true].map(|logins| {
                        Child::new(Node::Roles {
                            db: Some(db.clone()),
                            logins,
                        })
                    });
                    schemas.chain(roles).collect()
                })
            }
        },
        Node::Schema { db, schema } => folders(dialect, db, schema),
        Node::Folder { db, schema, folder } => {
            let (sql, takes_schema) = catalog.folder_query(*folder);
            let params = if takes_schema {
                vec![schema.clone()]
            } else {
                vec![]
            };
            // The server's folders run in the registered database.
            let database = (!db.is_empty()).then_some(db);
            query(database, sql, params, |dialect, parent, rows| {
                let Node::Folder { db, schema, folder } = parent else {
                    unreachable!("objects are listed under a folder");
                };
                let system = dialect.catalog().system_folder(*folder).map(|system| {
                    Child::new(Node::Folder {
                        db: db.clone(),
                        schema: schema.clone(),
                        folder: system,
                    })
                });
                // SQL Server's schemas hold nothing; its folders list them all.
                if matches!(folder, Folder::Schemas | Folder::SystemSchemas) {
                    let empty = dialect.layout() == Layout::Folders;
                    return system
                        .into_iter()
                        .chain(rows.iter().map(|row| Child {
                            node: Node::Schema {
                                db: db.clone(),
                                schema: text(row, 0),
                            },
                            empty,
                        }))
                        .collect();
                }
                let expands = expands(dialect.catalog(), *folder);
                system
                    .into_iter()
                    .chain(rows.iter().map(|row| {
                        let node = Node::Object {
                            db: db.clone(),
                            schema: text(row, 0),
                            folder: *folder,
                            name: text(row, 1),
                            table: text(row, 2),
                        };
                        Child {
                            empty: node.is_leaf() && !expands,
                            node,
                        }
                    }))
                    .collect()
            })
        }
        Node::Roles { db, logins } => {
            let sql = catalog.roles(db.is_some(), *logins);
            query(db.as_ref(), sql, vec![], |dialect, parent, rows| {
                let Node::Roles { db, logins } = parent else {
                    unreachable!("roles are listed under a role folder");
                };
                let members =
                    db.is_none() && !logins && dialect.catalog().role_members(true).is_some();
                rows.iter()
                    .map(|row| Child {
                        node: Node::Role {
                            name: text(row, 0),
                            login: *logins,
                        },
                        empty: !members,
                    })
                    .collect()
            })
        }
        Node::Role { name, login: false } if catalog.role_members(true).is_some() => fixed(
            [true, false]
                .map(|roles| Node::Members {
                    role: name.clone(),
                    roles,
                })
                .into(),
        ),
        Node::Members { role, roles } => {
            let sql = catalog.role_members(*roles).unwrap_or(NO_ROWS);
            query(None, sql, vec![role.clone()], |_, parent, rows| {
                let Node::Members { roles, .. } = parent else {
                    unreachable!("members are listed under a role");
                };
                rows.iter()
                    .map(|row| {
                        Child::new(Node::Role {
                            name: text(row, 0),
                            login: !roles,
                        })
                    })
                    .collect()
            })
        }
        Node::Storage => fixed(catalog.storage_nodes()),
        Node::Tablespaces => query(None, catalog.tablespaces(), vec![], |_, _, rows| {
            rows.iter()
                .map(|row| Child::new(Node::Tablespace { name: text(row, 0) }))
                .collect()
        }),
        Node::Management => fixed(catalog.management_nodes()),
        Node::CurrentActivity => fixed(catalog.activity_nodes()),
        Node::ProcessInfo => query(None, catalog.processes(), vec![], |_, _, rows| {
            rows.iter()
                .map(|row| {
                    Child::new(Node::Process {
                        pid: text(row, 0),
                        label: text(row, 1),
                    })
                })
                .collect()
        }),
        Node::Security => fixed(catalog.security_nodes()),
        Node::TablePart {
            db,
            schema,
            table,
            part,
        } => {
            let params = vec![schema.clone(), table.clone()];
            match catalog.part_query(*part) {
                None => query(Some(db), catalog.depends_on(), params, |_, parent, rows| {
                    let Node::TablePart {
                        db, schema, table, ..
                    } = parent
                    else {
                        unreachable!("dependencies are listed under a table part");
                    };
                    let referenced_by = Child::new(Node::ReferencedBy {
                        db: db.clone(),
                        schema: schema.clone(),
                        table: table.clone(),
                    });
                    let items = rows.iter().map(|row| dependency(parent, row));
                    std::iter::once(referenced_by).chain(items).collect()
                }),
                Some(sql) => query(Some(db), sql, params, |_, parent, rows| {
                    let Node::TablePart {
                        db,
                        schema,
                        table,
                        part,
                    } = parent
                    else {
                        unreachable!("items are listed under a table part");
                    };
                    let kind = match part {
                        TablePart::Columns => Kind::Column,
                        TablePart::Constraints => Kind::Constraint,
                        TablePart::Indexes => Kind::Index,
                        TablePart::Rules => Kind::Rule,
                        TablePart::Partitions => Kind::Partition,
                        TablePart::Triggers | TablePart::Dependencies => Kind::Trigger,
                    };
                    rows.iter()
                        .map(|row| {
                            Child::new(Node::Item {
                                db: db.clone(),
                                schema: schema.clone(),
                                table: table.clone(),
                                kind,
                                name: text(row, 0),
                                label: text(row, 1),
                            })
                        })
                        .collect()
                }),
            }
        }
        Node::ReferencedBy { db, schema, table } => query(
            Some(db),
            catalog.referenced_by(),
            vec![schema.clone(), table.clone()],
            |_, parent, rows| rows.iter().map(|row| dependency(parent, row)).collect(),
        ),
        Node::Item {
            db,
            schema,
            table,
            kind: owner_kind @ (Kind::Constraint | Kind::Index),
            name,
            ..
        } => fixed(vec![Node::KeyColumns {
            db: db.clone(),
            schema: schema.clone(),
            table: table.clone(),
            owner_kind: *owner_kind,
            owner: name.clone(),
        }]),
        Node::Object {
            db,
            schema,
            folder: folder @ (Folder::Indexes | Folder::Constraints),
            name,
            table,
        } if !table.is_empty() => fixed(vec![Node::KeyColumns {
            db: db.clone(),
            schema: schema.clone(),
            table: table.clone(),
            owner_kind: if *folder == Folder::Indexes {
                Kind::Index
            } else {
                Kind::Constraint
            },
            owner: name.clone(),
        }]),
        Node::KeyColumns {
            db,
            schema,
            table,
            owner_kind,
            owner,
        } => {
            let sql = match owner_kind {
                Kind::Index => catalog.index_columns(),
                _ => catalog.constraint_columns(),
            };
            let params = vec![schema.clone(), table.clone(), owner.clone()];
            query(Some(db), sql, params, |_, parent, rows| {
                let Node::KeyColumns {
                    db, schema, table, ..
                } = parent
                else {
                    unreachable!("key columns are listed under a constraint or index");
                };
                rows.iter()
                    .map(|row| {
                        Child::new(Node::Item {
                            db: db.clone(),
                            schema: schema.clone(),
                            table: table.clone(),
                            kind: Kind::KeyColumn,
                            name: text(row, 0),
                            label: text(row, 1),
                        })
                    })
                    .collect()
            })
        }
        Node::Object {
            db,
            schema,
            folder: Folder::Procedures | Folder::Functions,
            name,
            ..
        } if catalog.routine_parameters().is_some() => {
            let sql = catalog.routine_parameters().expect("checked above");
            query(
                Some(db),
                sql,
                vec![schema.clone(), name.clone()],
                |_, parent, rows| {
                    let Node::Object {
                        db, schema, name, ..
                    } = parent
                    else {
                        unreachable!("parameters are listed under a routine");
                    };
                    parameters(db, schema, name, rows)
                },
            )
        }
        Node::Object {
            db,
            schema,
            folder: Folder::Packages,
            name,
            ..
        } if catalog.package_members().is_some() => {
            let sql = catalog.package_members().expect("checked above");
            query(
                Some(db),
                sql,
                vec![schema.clone(), name.clone()],
                |_, parent, rows| {
                    let Node::Object {
                        db, schema, name, ..
                    } = parent
                    else {
                        unreachable!("members are listed under a package");
                    };
                    rows.iter()
                        .map(|row| Child {
                            node: Node::Member {
                                db: db.clone(),
                                schema: schema.clone(),
                                package: name.clone(),
                                name: text(row, 0),
                                overload: text(row, 1),
                                function: text(row, 2) == "1",
                            },
                            empty: false,
                        })
                        .collect()
                },
            )
        }
        Node::Member {
            db,
            schema,
            package,
            name,
            overload,
            ..
        } => {
            let sql = catalog.member_parameters().unwrap_or(NO_ROWS);
            let params = vec![
                schema.clone(),
                package.clone(),
                name.clone(),
                overload.clone(),
            ];
            query(Some(db), sql, params, |_, parent, rows| {
                let Node::Member {
                    db,
                    schema,
                    package,
                    name,
                    ..
                } = parent
                else {
                    unreachable!("parameters are listed under a member");
                };
                parameters(db, schema, &format!("{package}.{name}"), rows)
            })
        }
        Node::Object { .. }
        | Node::Item { .. }
        | Node::Role { .. }
        | Node::Tablespace { .. }
        | Node::Process { .. } => Expand::Fixed(vec![]),
    }
}

/// Whether the folder's objects, leaves elsewhere, list parameters or
/// members.
fn expands(catalog: &dyn Catalog, folder: Folder) -> bool {
    match folder {
        Folder::Procedures | Folder::Functions => catalog.routine_parameters().is_some(),
        Folder::Packages => catalog.package_members().is_some(),
        _ => false,
    }
}

/// The rows (name, label) of a routine's parameters; `routine` is what
/// their items hold as their table.
fn parameters(db: &str, schema: &str, routine: &str, rows: &[Row]) -> Vec<Child> {
    rows.iter()
        .map(|row| {
            Child::new(Node::Item {
                db: db.to_owned(),
                schema: schema.to_owned(),
                table: routine.to_owned(),
                kind: Kind::Parameter,
                name: text(row, 0),
                label: text(row, 1),
            })
        })
        .collect()
}

/// The folders of a schema, or of a database that is one.
fn folders(dialect: Dialect, db: &str, schema: &str) -> Expand {
    let catalog = dialect.catalog();
    let params = catalog
        .folders()
        .iter()
        .filter(|folder| catalog.folder_query(**folder).1)
        .map(|_| schema.to_owned())
        .collect();
    Expand::Query(Query {
        database: Some(db.to_owned()),
        sql: counts(dialect, Counted::Folders),
        params,
        children: Lister {
            dialect,
            list: |dialect, parent, rows| {
                let catalog = dialect.catalog();
                let (db, schema) = match parent {
                    Node::Schema { db, schema } => (db, schema.clone()),
                    Node::Database { db } if catalog.layout() == Layout::Folders => {
                        (db, dialect.completion().default_schema.to_owned())
                    }
                    Node::Database { db } => (db, db.clone()),
                    _ => unreachable!("folders are listed under a schema or database"),
                };
                catalog
                    .folders()
                    .iter()
                    .enumerate()
                    .map(|(ix, folder)| Child {
                        node: match folder {
                            Folder::Users | Folder::Roles => Node::Roles {
                                db: Some(db.clone()),
                                logins: *folder == Folder::Users,
                            },
                            _ => Node::Folder {
                                db: db.clone(),
                                schema: schema.clone(),
                                folder: *folder,
                            },
                        },
                        empty: is_zero(rows, ix) && catalog.system_folder(*folder).is_none(),
                    })
                    .collect()
            },
        },
    })
}

/// A table, or a table or view listed as a dependency: (database, schema,
/// table, what it lists).
fn relation(node: &Node) -> Option<(&String, &String, &String, Parts)> {
    match node {
        Node::Object {
            db,
            schema,
            folder,
            name,
            ..
        } => {
            let parts = match folder {
                Folder::Tables => Parts::Table,
                Folder::Views => Parts::View,
                Folder::MaterializedViews => Parts::MaterializedView,
                _ => return None,
            };
            Some((db, schema, name, parts))
        }
        Node::Item {
            db,
            schema,
            table,
            kind,
            ..
        } => {
            let parts = match kind {
                Kind::Table => Parts::DependencyTable,
                Kind::View => Parts::DependencyView,
                Kind::MaterializedView => Parts::DependencyMaterializedView,
                _ => return None,
            };
            Some((db, schema, table, parts))
        }
        _ => None,
    }
}

fn list_parts(dialect: Dialect, parent: &Node, rows: &[Row]) -> Vec<Child> {
    let Some((db, schema, table, parts)) = relation(parent) else {
        unreachable!("parts are listed under a table or view");
    };
    dialect
        .catalog()
        .parts(parts)
        .iter()
        .enumerate()
        .map(|(ix, part)| Child {
            node: Node::TablePart {
                db: db.clone(),
                schema: schema.clone(),
                table: table.clone(),
                part: *part,
            },
            empty: is_zero(rows, ix),
        })
        .collect()
}

/// A row (kind, label, schema, name) of a dependency query. Objects with a
/// folder of their own carry their schema and name; the others stay the
/// table's.
fn dependency(parent: &Node, row: &Row) -> Child {
    let (Node::TablePart {
        db, schema, table, ..
    }
    | Node::ReferencedBy { db, schema, table }) = parent
    else {
        unreachable!("dependencies are listed under a table");
    };
    let kind = Kind::parse(&text(row, 0));
    let (schema, table) = match kind {
        Kind::Index | Kind::Function | Kind::Trigger | Kind::Other => {
            (schema.clone(), table.clone())
        }
        _ => (text(row, 2), text(row, 3)),
    };
    let label = text(row, 1);
    Child::new(Node::Item {
        db: db.clone(),
        schema,
        table,
        kind,
        name: label.clone(),
        label,
    })
}

/// The node's name as SQL writes it, for dropping it into a query: objects
/// with their schema when the tree shows it. `None` for nodes without one,
/// such as folders.
pub fn sql_name(dialect: Dialect, node: &Node, quote: Quote) -> Option<String> {
    let name = |text: &str| dialect.name(text, quote);
    Some(match node {
        Node::Database { db } => name(db),
        Node::Schema { schema, .. } => name(schema),
        Node::Object {
            schema,
            folder,
            name: object,
            ..
        } => {
            let layout = dialect.catalog().layout();
            let qualifies = folder.qualifies_names() || layout == Layout::Folders;
            if qualifies && dialect.has_schemas() && !schema.is_empty() {
                format!("{}.{}", name(schema), name(object))
            } else {
                name(object)
            }
        }
        Node::Item {
            kind, name: item, ..
        } => match kind {
            Kind::Column
            | Kind::KeyColumn
            | Kind::Constraint
            | Kind::Index
            | Kind::Rule
            | Kind::Trigger => name(item),
            // Dependencies: already as the server writes them.
            _ => item.clone(),
        },
        Node::Role { name: role, .. } => dialect.account(role, quote),
        Node::Tablespace { name: tablespace } => name(tablespace),
        _ => return None,
    })
}

/// The node's text in the tree. Where databases are schemas, objects go
/// without one; where folders hold every schema, with theirs.
pub fn label(dialect: Dialect, node: &Node) -> String {
    let catalog = dialect.catalog();
    match node {
        Node::Roles { db, logins } => catalog.roles_label(db.is_some(), *logins).to_owned(),
        Node::Folder { folder, .. } => catalog.folder_label(*folder).to_owned(),
        Node::Object {
            schema,
            folder,
            name,
            ..
        } if folder.is_server_level() && !schema.is_empty() => format!("{schema}.{name}"),
        Node::Object { name, table, .. }
            if !dialect.has_schemas() || !catalog.qualifies_labels() =>
        {
            if table.is_empty() {
                name.clone()
            } else {
                format!("{name} [{table}]")
            }
        }
        Node::Object {
            schema,
            name,
            table,
            ..
        } if catalog.layout() == Layout::Folders && table.is_empty() => {
            if schema.is_empty() {
                name.clone()
            } else {
                format!("{schema}.{name}")
            }
        }
        _ => node.label(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Counted {
    Folders,
    Parts(Parts),
}

/// One row per folder or part, in order: (index, how many it lists). Built
/// once per dialect from the listing queries, so the two agree.
fn counts(dialect: Dialect, counted: Counted) -> &'static str {
    static BUILT: LazyLock<Mutex<HashMap<(Dialect, Counted), &'static str>>> =
        LazyLock::new(Default::default);
    let mut built = BUILT.lock().expect("never poisoned");
    built.entry((dialect, counted)).or_insert_with(|| {
        let catalog = dialect.catalog();
        let queries: Vec<Option<&str>> = match counted {
            Counted::Folders => catalog
                .folders()
                .iter()
                .map(|folder| Some(catalog.folder_query(*folder).0))
                .collect(),
            Counted::Parts(parts) => catalog
                .parts(parts)
                .iter()
                .map(|part| catalog.part_query(*part))
                .collect(),
        };
        let selects: Vec<String> = queries
            .iter()
            .enumerate()
            .map(|(ix, sql)| match sql {
                Some(sql) => format!(
                    "select {ix} as ix, count(*) as n from ({}) c{ix}",
                    unordered(sql)
                ),
                // Dependencies always has its Referenced By folder.
                None => format!("select {ix} as ix, 1 as n{}", catalog.constants_from()),
            })
            .collect();
        let sql = format!("{}\norder by ix", selects.join("\nunion all\n"));
        Box::leak(sql.into_boxed_str())
    })
}

const NO_ROWS: &str = "select '' where 1 = 0";

/// Some servers allow no ORDER BY in a derived table.
fn unordered(sql: &str) -> &str {
    sql.rfind("\norder by ").map_or(sql, |at| &sql[..at])
}

fn fixed(nodes: Vec<Node>) -> Expand {
    Expand::Fixed(nodes.into_iter().map(Child::new).collect())
}

fn is_zero(rows: &[Row], ix: usize) -> bool {
    rows.get(ix).is_some_and(|row| text(row, 1) == "0")
}

/// Column `ix` of a row as text; NULL becomes "".
pub(crate) fn text(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells.iter().map(|c| Some((*c).to_owned())).collect()
    }

    #[test]
    fn every_placeholder_is_bound() {
        for dialect in [Dialect::Postgres, Dialect::SqlServer] {
            let schema = Node::Schema {
                db: "waterdata".into(),
                schema: "hydro".into(),
            };
            let table = Node::Object {
                db: "waterdata".into(),
                schema: "hydro".into(),
                folder: Folder::Tables,
                name: "stations".into(),
                table: String::new(),
            };
            for node in [schema, table] {
                let Expand::Query(query) = expand(dialect, &node) else {
                    panic!("{node:?} is queried");
                };
                assert_eq!(query.sql.matches('?').count(), query.params.len());
            }
        }
    }

    #[test]
    fn folders_know_whether_they_are_empty() {
        let database = Node::Database {
            db: "waterdata".into(),
        };
        let Expand::Query(query) = expand(Dialect::SqlServer, &database) else {
            panic!("folders are counted");
        };
        let folders = Dialect::SqlServer.catalog().folders();
        assert_eq!(
            folders[..3],
            [Folder::Tables, Folder::Views, Folder::Synonyms]
        );
        let counts: Vec<Row> = (0..folders.len())
            .map(|ix| row(&[&ix.to_string(), if ix == 2 { "12" } else { "0" }]))
            .collect();
        let children = query.children.list(&database, &counts);
        assert_eq!(children.len(), folders.len());
        // Tables holds its System Tables folder.
        assert!(!children[0].empty && !children[2].empty && children[3].empty);
        assert!(!query.sql.contains("order by s.name"), "{}", query.sql);
    }

    #[test]
    fn databases_that_refuse_connections_are_empty() {
        let Expand::Query(query) = expand(Dialect::Postgres, &Node::Databases) else {
            panic!("databases are queried");
        };
        let children = query.children.list(
            &Node::Databases,
            &[row(&["postgres", "1"]), row(&["template0", "0"])],
        );
        assert!(!children[0].empty);
        assert!(children[1].empty);
    }

    #[test]
    fn names_in_sql() {
        let table = Node::Object {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder: Folder::Tables,
            name: "Order".into(),
            table: String::new(),
        };
        assert_eq!(
            sql_name(Dialect::Postgres, &table, Quote::Needed).as_deref(),
            Some("hydro.\"Order\"")
        );
        assert_eq!(
            sql_name(Dialect::SqlServer, &table, Quote::Needed).as_deref(),
            Some("hydro.[Order]")
        );
        assert_eq!(
            sql_name(Dialect::SqlServer, &Node::Databases, Quote::Needed),
            None
        );
    }
}
