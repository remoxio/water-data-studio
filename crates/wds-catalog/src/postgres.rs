//! PostgreSQL (and Apache Cloudberry): the object tree and its catalog queries.
//!
//! Server: Databases, Storage (tablespaces), Management (server processes)
//! and Security (roles). PostgreSQL connects to one database at a time, so
//! everything below a database is queried in that database.
//!
//! Under each schema, the System Tables, System Views and System Functions
//! folders list the database's system objects (`pg_catalog`,
//! `information_schema`) with their schema; the other folders list the
//! schema's own objects, and are empty for the system schemas. Aggregates
//! and Operators include the system ones. A schema counts its folders when
//! it is expanded, so empty folders show no expander.

use std::sync::LazyLock;

use crate::{Child, Expand, Folder, Kind, Node, Query, Row, TablePart};

pub mod completion;
pub mod ddl;
pub mod index;
pub mod script;
pub mod table;
pub mod view;

pub fn expand(node: &Node) -> Expand {
    if let Some(expand) = relation_parts(node) {
        return expand;
    }
    match node {
        Node::Server => fixed([
            Node::Databases,
            Node::Storage,
            Node::Management,
            Node::Security,
        ]),
        Node::Databases => query(None, DATABASES, vec![], |_, rows| {
            rows.iter()
                .map(|row| Child {
                    node: Node::Database { db: text(row, 0) },
                    // Databases that accept no connections (template0) cannot be browsed.
                    empty: text(row, 1) == "0",
                })
                .collect()
        }),
        Node::Database { db } => query(Some(db), SCHEMAS, vec![], |parent, rows| {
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
        }),
        Node::Schema { db, schema } => {
            let params = Folder::ALL
                .into_iter()
                .filter(|folder| folder_query(*folder).1)
                .map(|_| schema.clone())
                .collect();
            query(Some(db), &FOLDER_COUNTS, params, |parent, rows| {
                let Node::Schema { db, schema } = parent else {
                    unreachable!("folders are listed under a schema");
                };
                Folder::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(ix, folder)| Child {
                        node: Node::Folder {
                            db: db.clone(),
                            schema: schema.clone(),
                            folder,
                        },
                        empty: rows.get(ix).is_some_and(|row| text(row, 1) == "0"),
                    })
                    .collect()
            })
        }
        Node::Folder { db, schema, folder } => {
            let (sql, takes_schema) = folder_query(*folder);
            let params = if takes_schema {
                vec![schema.clone()]
            } else {
                vec![]
            };
            query(Some(db), sql, params, |parent, rows| {
                let Node::Folder { db, folder, .. } = parent else {
                    unreachable!("objects are listed under a folder");
                };
                rows.iter()
                    .map(|row| {
                        Child::new(Node::Object {
                            db: db.clone(),
                            schema: text(row, 0),
                            folder: *folder,
                            name: text(row, 1),
                            table: text(row, 2),
                        })
                    })
                    .collect()
            })
        }
        Node::Roles { db, logins } => {
            let sql = if *logins { USERS } else { GROUPS };
            query(db.as_ref(), sql, vec![], |parent, rows| {
                let Node::Roles { logins, .. } = parent else {
                    unreachable!("roles are listed under a role folder");
                };
                rows.iter()
                    .map(|row| {
                        Child::new(Node::Role {
                            name: text(row, 0),
                            login: *logins,
                        })
                    })
                    .collect()
            })
        }
        Node::Storage => fixed([Node::Tablespaces]),
        Node::Tablespaces => query(None, TABLESPACES, vec![], |_, rows| {
            rows.iter()
                .map(|row| Child::new(Node::Tablespace { name: text(row, 0) }))
                .collect()
        }),
        Node::Management => fixed([Node::CurrentActivity]),
        Node::CurrentActivity => fixed([Node::ProcessInfo]),
        Node::ProcessInfo => query(None, PROCESSES, vec![], |_, rows| {
            rows.iter()
                .map(|row| {
                    Child::new(Node::Process {
                        pid: text(row, 0),
                        label: text(row, 1),
                    })
                })
                .collect()
        }),
        Node::Security => fixed([
            Node::Roles {
                db: None,
                logins: false,
            },
            Node::Roles {
                db: None,
                logins: true,
            },
        ]),
        Node::TablePart {
            db,
            schema,
            table,
            part,
        } => {
            let params = vec![schema.clone(), table.clone()];
            let Some(sql) = part_query(*part) else {
                return query(Some(db), DEPENDS_ON, params, |parent, rows| {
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
                });
            };
            query(Some(db), sql, params, |parent, rows| {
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
            })
        }
        Node::ReferencedBy { db, schema, table } => query(
            Some(db),
            REFERENCED_BY,
            vec![schema.clone(), table.clone()],
            |parent, rows| rows.iter().map(|row| dependency(parent, row)).collect(),
        ),
        Node::Item {
            db,
            schema,
            table,
            kind: owner_kind @ (Kind::Constraint | Kind::Index),
            name,
            ..
        } => fixed([Node::KeyColumns {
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
        } if !table.is_empty() => fixed([Node::KeyColumns {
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
            let (sql, params) = match owner_kind {
                Kind::Index => (INDEX_COLUMNS, vec![schema.clone(), owner.clone()]),
                _ => (
                    CONSTRAINT_COLUMNS,
                    vec![schema.clone(), table.clone(), owner.clone()],
                ),
            };
            query(Some(db), sql, params, |parent, rows| {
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
        Node::Object { .. }
        | Node::Item { .. }
        | Node::Role { .. }
        | Node::Tablespace { .. }
        | Node::Process { .. } => Expand::Fixed(vec![]),
    }
}

/// The parts listed under a table or view: Columns, Indexes, …. Tables and
/// views listed as dependencies have fewer.
fn relation_parts(node: &Node) -> Option<Expand> {
    let (db, schema, name) = match node {
        Node::Object {
            db,
            schema,
            folder: Folder::Tables,
            name,
            ..
        } => (db, schema, name),
        Node::Item {
            db,
            schema,
            table,
            kind: Kind::Table | Kind::View | Kind::MaterializedView,
            ..
        } => (db, schema, table),
        _ => return None,
    };
    let (parts, counts) = parts_of(node);
    let params = parts
        .iter()
        .filter_map(|part| part_query(*part))
        .flat_map(|_| [schema.clone(), name.clone()])
        .collect();
    Some(query(Some(db), counts, params, |parent, rows| {
        let (Node::Object {
            db,
            schema,
            name: table,
            ..
        }
        | Node::Item {
            db, schema, table, ..
        }) = parent
        else {
            unreachable!("parts are listed under a table or view");
        };
        parts_of(parent)
            .0
            .iter()
            .enumerate()
            .map(|(ix, part)| Child {
                node: Node::TablePart {
                    db: db.clone(),
                    schema: schema.clone(),
                    table: table.clone(),
                    part: *part,
                },
                empty: rows.get(ix).is_some_and(|row| text(row, 1) == "0"),
            })
            .collect()
    }))
}

/// The parts of a table or view node, and the query counting their items.
fn parts_of(node: &Node) -> (&'static [TablePart], &'static str) {
    match node {
        Node::Item {
            kind: Kind::Table, ..
        } => (&TablePart::DEPENDENCY, &DEPENDENCY_PART_COUNTS),
        Node::Item {
            kind: Kind::View, ..
        } => (&TablePart::VIEW, &VIEW_PART_COUNTS),
        Node::Item {
            kind: Kind::MaterializedView,
            ..
        } => (
            &TablePart::MATERIALIZED_VIEW,
            &MATERIALIZED_VIEW_PART_COUNTS,
        ),
        _ => (&TablePart::ALL, &TABLE_PART_COUNTS),
    }
}

/// A row (kind, label, schema, name) of DEPENDS_ON or REFERENCED_BY, listed
/// under `parent` of a table. Indexes keep their columns below them; tables
/// and views their parts. An index stays its table's.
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
        Kind::Index | Kind::Function | Kind::Other => (schema.clone(), table.clone()),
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

/// The node's name as SQL writes it, for dropping it into a query: tables
/// with their schema when the tree shows it. `None` for nodes without one,
/// such as folders.
pub fn sql_name(node: &Node, quote: ddl::Quote) -> Option<String> {
    let name = |text: &str| ddl::name(text, quote);
    Some(match node {
        Node::Database { db } => name(db),
        Node::Schema { schema, .. } => name(schema),
        Node::Object {
            schema,
            folder,
            name: object,
            ..
        } => {
            if folder.qualifies_names() {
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
        Node::Role { name: role, .. } | Node::Tablespace { name: role } => name(role),
        _ => return None,
    })
}

fn fixed<const N: usize>(nodes: [Node; N]) -> Expand {
    Expand::Fixed(nodes.map(Child::new).into())
}

fn query(
    database: Option<&String>,
    sql: &'static str,
    params: Vec<String>,
    children: fn(&Node, &[Row]) -> Vec<Child>,
) -> Expand {
    Expand::Query(Query {
        database: database.cloned(),
        sql,
        params,
        children,
    })
}

/// Column `ix` of a row as text; NULL becomes "".
fn text(row: &Row, ix: usize) -> String {
    row.get(ix).cloned().flatten().unwrap_or_default()
}

/// The query for a folder, and whether it takes the schema name as its
/// parameter. Folder queries return the object's schema and name, and for
/// indexes and constraints their table.
fn folder_query(folder: Folder) -> (&'static str, bool) {
    match folder {
        Folder::Tables => (TABLES, true),
        Folder::SystemTables => (SYSTEM_TABLES, false),
        Folder::MaterializedViews => (MATERIALIZED_VIEWS, true),
        Folder::Views => (VIEWS, true),
        Folder::SystemViews => (SYSTEM_VIEWS, false),
        Folder::Sequences => (SEQUENCES, true),
        Folder::Constraints => (CONSTRAINTS, true),
        Folder::Indexes => (INDEXES, true),
        Folder::Triggers => (TRIGGERS, true),
        Folder::Procedures => (PROCEDURES, true),
        Folder::Functions => (FUNCTIONS, true),
        Folder::SystemFunctions => (SYSTEM_FUNCTIONS, false),
        Folder::Languages => (LANGUAGES, false),
        Folder::Aggregates => (AGGREGATES, true),
        Folder::Operators => (OPERATORS, true),
        Folder::Rules => (RULES, true),
        Folder::Domains => (DOMAINS, true),
        Folder::Datatypes => (DATATYPES, true),
    }
}

/// The query listing a table part, taking the schema and table; `None` for
/// Dependencies, which always has its Referenced By folder.
fn part_query(part: TablePart) -> Option<&'static str> {
    match part {
        TablePart::Columns => Some(TABLE_COLUMNS),
        TablePart::Constraints => Some(TABLE_CONSTRAINTS),
        TablePart::Dependencies => None,
        TablePart::Indexes => Some(TABLE_INDEXES),
        TablePart::Rules => Some(TABLE_RULES),
        TablePart::Triggers => Some(TABLE_TRIGGERS),
    }
}

/// How many items each part holds: one row per part, in order. Dependencies
/// always has its Referenced By folder.
fn part_counts(parts: &[TablePart]) -> String {
    let counts: Vec<String> = parts
        .iter()
        .enumerate()
        .map(|(ix, part)| match part_query(*part) {
            Some(sql) => format!("select {ix} as ix, count(*) as n from ({sql}) as p{ix}"),
            None => format!("select {ix} as ix, 1 as n"),
        })
        .collect();
    format!("{}\norder by ix", counts.join("\nunion all\n"))
}

static TABLE_PART_COUNTS: LazyLock<String> = LazyLock::new(|| part_counts(&TablePart::ALL));
static DEPENDENCY_PART_COUNTS: LazyLock<String> =
    LazyLock::new(|| part_counts(&TablePart::DEPENDENCY));
static VIEW_PART_COUNTS: LazyLock<String> = LazyLock::new(|| part_counts(&TablePart::VIEW));
static MATERIALIZED_VIEW_PART_COUNTS: LazyLock<String> =
    LazyLock::new(|| part_counts(&TablePart::MATERIALIZED_VIEW));

/// How many objects each folder of a schema holds: one row per folder, in
/// [`Folder::ALL`] order. Built from the folder queries so the two agree.
static FOLDER_COUNTS: LazyLock<String> = LazyLock::new(|| {
    let counts: Vec<String> = Folder::ALL
        .into_iter()
        .enumerate()
        .map(|(ix, folder)| {
            format!(
                "select {ix} as ix, count(*) as n from ({}) as f{ix}",
                folder_query(folder).0
            )
        })
        .collect();
    format!("{}\norder by ix", counts.join("\nunion all\n"))
});

/// One row: the server's description of itself. No parameters.
pub const VERSION: &str = "select pg_catalog.version()";

/// One row: the database's tablespace. Takes the database name.
pub const DATABASE: &str = "\
select ts.spcname from pg_catalog.pg_database d
join pg_catalog.pg_tablespace ts on ts.oid = d.dattablespace
where d.datname = ?";

/// Every database's name, for picking a template. No parameters.
pub const DATABASE_NAMES: &str = "select datname from pg_catalog.pg_database order by 1";

const DATABASES: &str = "\
select datname, case when datallowconn then '1' else '0' end
from pg_catalog.pg_database
order by 1";

/// Hides TOAST and per-session temporary schemas.
const SCHEMAS: &str = "\
select nspname from pg_catalog.pg_namespace
where nspname !~ '^pg_(toast|temp_)'
order by 1";

const GROUPS: &str = "\
select rolname from pg_catalog.pg_roles where not rolcanlogin order by 1";

const USERS: &str = "\
select rolname from pg_catalog.pg_roles where rolcanlogin order by 1";

const TABLESPACES: &str = "\
select spcname from pg_catalog.pg_tablespace order by 1";

/// Server processes as "pid - user"; background processes have no user,
/// so they show their kind.
const PROCESSES: &str = "\
select a.pid::text, a.pid || ' - ' || coalesce(a.usename, nullif(a.backend_type, ''), '?')
from pg_catalog.pg_stat_activity a
order by a.pid";

/// The schema's own relations of the given kinds; none for system schemas.
macro_rules! own_relations {
    ($kinds:literal) => {
        concat!(
            "select n.nspname, c.relname from pg_catalog.pg_class c\n",
            "join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
            "where n.nspname = ? and c.relkind in (",
            $kinds,
            ")\n",
            "and n.nspname not in ('pg_catalog', 'information_schema')\n",
            "order by 2"
        )
    };
}

/// The database's system relations of the given kinds.
macro_rules! system_relations {
    ($kinds:literal) => {
        concat!(
            "select n.nspname, c.relname from pg_catalog.pg_class c\n",
            "join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
            "where c.relkind in (",
            $kinds,
            ")\n",
            "and n.nspname in ('pg_catalog', 'information_schema')\n",
            "order by 1, 2"
        )
    };
}

const TABLES: &str = own_relations!("'r', 'p'");
const SYSTEM_TABLES: &str = system_relations!("'r', 'p'");
const MATERIALIZED_VIEWS: &str = own_relations!("'m'");
const VIEWS: &str = own_relations!("'v'");
const SYSTEM_VIEWS: &str = system_relations!("'v'");
const SEQUENCES: &str = own_relations!("'S'");
const INDEXES: &str = "\
select n.nspname, c.relname, t.relname from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
join pg_catalog.pg_index x on x.indexrelid = c.oid
join pg_catalog.pg_class t on t.oid = x.indrelid
where n.nspname = ? and c.relkind in ('i', 'I')
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2, 3";

/// Table constraints, with the NOT NULL ones PostgreSQL 18 names. Domain
/// checks belong to their domain.
const CONSTRAINTS: &str = "\
select n.nspname, con.conname, t.relname from pg_catalog.pg_constraint con
join pg_catalog.pg_namespace n on n.oid = con.connamespace
join pg_catalog.pg_class t on t.oid = con.conrelid
where n.nspname = ? and con.contype in ('c', 'f', 'n', 'p', 'u', 'x')
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2, 3";

const TRIGGERS: &str = "\
select n.nspname, t.tgname from pg_catalog.pg_trigger t
join pg_catalog.pg_class c on c.oid = t.tgrelid
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = ? and not t.tgisinternal
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2";

/// The schema's own routines of the given kinds, named with their argument
/// types because overloads share a name. Leaves out `internal` ones, such
/// as the constructors PostgreSQL generates for each range type.
macro_rules! own_routines {
    ($kinds:literal) => {
        concat!(
            "select n.nspname, p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')'\n",
            "from pg_catalog.pg_proc p\n",
            "join pg_catalog.pg_namespace n on n.oid = p.pronamespace\n",
            "join pg_catalog.pg_language l on l.oid = p.prolang\n",
            "where n.nspname = ? and p.prokind in (",
            $kinds,
            ") and l.lanname <> 'internal'\n",
            "and n.nspname not in ('pg_catalog', 'information_schema')\n",
            "order by 2"
        )
    };
}

const PROCEDURES: &str = own_routines!("'p'");
const FUNCTIONS: &str = own_routines!("'f', 'w'");

/// System functions written in SQL or PL/pgSQL, leaving out the thousands
/// of built-in C and internal ones.
const SYSTEM_FUNCTIONS: &str = "\
select n.nspname, p.proname || '(' || pg_catalog.pg_get_function_identity_arguments(p.oid) || ')'
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
join pg_catalog.pg_language l on l.oid = p.prolang
where p.prokind in ('f', 'w') and l.lanname not in ('internal', 'c')
and n.nspname in ('pg_catalog', 'information_schema')
order by 2";

const LANGUAGES: &str = "\
select '', lanname from pg_catalog.pg_language order by 2";

/// Aggregate names of the schema and the system, once per name.
const AGGREGATES: &str = "\
select min(n.nspname), p.proname from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
where p.prokind = 'a'
and (n.nspname = ? or n.nspname in ('pg_catalog', 'information_schema'))
group by p.proname
order by 2";

/// Operator names of the schema and the system, once per name.
const OPERATORS: &str = "\
select min(n.nspname), o.oprname from pg_catalog.pg_operator o
join pg_catalog.pg_namespace n on n.oid = o.oprnamespace
where n.nspname = ? or n.nspname in ('pg_catalog', 'information_schema')
group by o.oprname
order by 2";

/// Rewrite rules, without the implicit `_RETURN` rule behind every view.
const RULES: &str = "\
select n.nspname, r.rulename from pg_catalog.pg_rewrite r
join pg_catalog.pg_class c on c.oid = r.ev_class
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where n.nspname = ? and r.rulename <> '_RETURN'
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2";

const DOMAINS: &str = "\
select n.nspname, t.typname from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
where n.nspname = ? and t.typtype = 'd'
order by 2";

/// The schema's own base, composite, enum, range and multirange types;
/// leaves out array types and the row types every table gets.
const DATATYPES: &str = "\
select n.nspname, t.typname from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
left join pg_catalog.pg_class c on c.oid = t.typrelid
where n.nspname = ? and t.typtype in ('b', 'c', 'e', 'r', 'm')
and t.typcategory <> 'A' and (t.typrelid = 0 or c.relkind = 'c')
and n.nspname not in ('pg_catalog', 'information_schema')
order by 2";

/// The table named by the two parameters, schema and table.
macro_rules! table_oid {
    () => {
        "pg_catalog.to_regclass(pg_catalog.quote_ident(?) || '.' || pg_catalog.quote_ident(?))"
    };
}

/// Types read like `\d`: without the schema.
const TABLE_COLUMNS: &str = concat!(
    "select a.attname, a.attname || ' (' || pg_catalog.regexp_replace(",
    "pg_catalog.format_type(a.atttypid, a.atttypmod), '^[^.()\"]+[.]', '') || ')'\n",
    "from pg_catalog.pg_attribute a\n",
    "where a.attrelid = ",
    table_oid!(),
    " and a.attnum > 0 and not a.attisdropped\n",
    "order by a.attnum"
);

/// With the NOT NULL constraints PostgreSQL 18 names.
const TABLE_CONSTRAINTS: &str = concat!(
    "select con.conname, con.conname from pg_catalog.pg_constraint con\n",
    "where con.conrelid = ",
    table_oid!(),
    "\norder by 1"
);

const TABLE_INDEXES: &str = concat!(
    "select i.relname, i.relname from pg_catalog.pg_index x\n",
    "join pg_catalog.pg_class i on i.oid = x.indexrelid\n",
    "where x.indrelid = ",
    table_oid!(),
    "\norder by 1"
);

const TABLE_RULES: &str = concat!(
    "select r.rulename, r.rulename from pg_catalog.pg_rewrite r\n",
    "where r.ev_class = ",
    table_oid!(),
    " and r.rulename <> '_RETURN'\n",
    "order by 1"
);

const TABLE_TRIGGERS: &str = concat!(
    "select t.tgname, t.tgname from pg_catalog.pg_trigger t\n",
    "where t.tgrelid = ",
    table_oid!(),
    " and not t.tgisinternal\n",
    "order by 1"
);

/// Takes the schema, table and constraint name.
const CONSTRAINT_COLUMNS: &str = concat!(
    "select a.attname, a.attname from pg_catalog.pg_constraint con\n",
    "cross join lateral pg_catalog.unnest(con.conkey) with ordinality as k(attnum, ord)\n",
    "join pg_catalog.pg_attribute a on a.attrelid = con.conrelid and a.attnum = k.attnum\n",
    "where con.conrelid = ",
    table_oid!(),
    " and con.conname = ?\n",
    "order by k.ord"
);

/// Takes the schema and index name. Expressions show their definition.
const INDEX_COLUMNS: &str = concat!(
    "select k.ord::text, coalesce(a.attname, pg_catalog.pg_get_indexdef(x.indexrelid, k.ord::int, true))\n",
    "  || case when (x.indoption[(k.ord - 1)::int] & 1) = 1 then ' (DESC)' else ' (ASC)' end\n",
    "from pg_catalog.pg_index x\n",
    "cross join lateral pg_catalog.unnest(x.indkey::pg_catalog.int2[]) with ordinality as k(attnum, ord)\n",
    "left join pg_catalog.pg_attribute a\n",
    "  on a.attrelid = x.indrelid and a.attnum = k.attnum and k.attnum > 0\n",
    "where x.indexrelid = ",
    table_oid!(),
    " and k.ord <= x.indnkeyatts\n",
    "order by k.ord"
);

/// What the table, its defaults and its constraints depend on: (kind,
/// label, schema, name).
const DEPENDS_ON: &str = concat!(
    "with t as (select ",
    table_oid!(),
    " as oid),\n",
    "own as (\n",
    "  select 'pg_catalog.pg_class'::pg_catalog.regclass as classid, t.oid as objid from t\n",
    "  union all select 'pg_catalog.pg_attrdef'::pg_catalog.regclass, d.oid\n",
    "    from pg_catalog.pg_attrdef d, t where d.adrelid = t.oid\n",
    "  union all select 'pg_catalog.pg_constraint'::pg_catalog.regclass, c.oid\n",
    "    from pg_catalog.pg_constraint c, t where c.conrelid = t.oid\n",
    "),\n",
    "refs as (\n",
    "  select distinct d.refclassid, d.refobjid from pg_catalog.pg_depend d\n",
    "  join own o on o.classid = d.classid and o.objid = d.objid\n",
    "  where d.deptype in ('n', 'a')\n",
    ")\n",
    "select kind, label, schema, name from (\n",
    "  select case c.relkind when 'v' then 'view' when 'm' then 'materialized view'\n",
    "    when 'S' then 'sequence' else 'table' end as kind,\n",
    "    n.nspname || '.' || c.relname as label, n.nspname as schema, c.relname as name\n",
    "  from refs r\n",
    "  join pg_catalog.pg_class c\n",
    "    on r.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass and c.oid = r.refobjid\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.oid <> (select oid from t) and c.relkind not in ('i', 'I')\n",
    "  union\n",
    "  select case ty.typtype when 'd' then 'domain' else 'type' end, n.nspname || '.' || ty.typname,\n",
    "    n.nspname, ty.typname\n",
    "  from refs r\n",
    "  join pg_catalog.pg_type ty\n",
    "    on r.refclassid = 'pg_catalog.pg_type'::pg_catalog.regclass and ty.oid = r.refobjid\n",
    "  join pg_catalog.pg_namespace n on n.oid = ty.typnamespace\n",
    "  union\n",
    "  select 'function', n.nspname || '.' || p.proname, n.nspname, p.proname\n",
    "  from refs r\n",
    "  join pg_catalog.pg_proc p\n",
    "    on r.refclassid = 'pg_catalog.pg_proc'::pg_catalog.regclass and p.oid = r.refobjid\n",
    "  join pg_catalog.pg_namespace n on n.oid = p.pronamespace\n",
    ") x\n",
    "order by 2"
);

/// What depends on the table: indexes, owned sequences (identity ones are
/// internal dependencies), views, other tables' foreign keys; not its TOAST
/// table. (kind, label, schema, name); indexes are not qualified.
pub const REFERENCED_BY: &str = concat!(
    "with t as (select ",
    table_oid!(),
    " as oid),\n",
    "deps as (\n",
    "  select d.classid, d.objid from pg_catalog.pg_depend d, t\n",
    "  where d.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass\n",
    "    and d.refobjid = t.oid and d.deptype in ('n', 'a', 'i')\n",
    ")\n",
    "select kind, label, schema, name from (\n",
    "  select case c.relkind when 'i' then 'index' when 'I' then 'index' when 'S' then 'sequence'\n",
    "    when 'v' then 'view' when 'm' then 'materialized view' else 'table' end as kind,\n",
    "    case when c.relkind in ('i', 'I') then c.relname else n.nspname || '.' || c.relname end as label,\n",
    "    n.nspname as schema, c.relname as name\n",
    "  from deps d\n",
    "  join pg_catalog.pg_class c\n",
    "    on d.classid = 'pg_catalog.pg_class'::pg_catalog.regclass and c.oid = d.objid\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.relkind <> 't'\n",
    "  union\n",
    "  select case c.relkind when 'm' then 'materialized view' else 'view' end,\n",
    "    n.nspname || '.' || c.relname, n.nspname, c.relname\n",
    "  from deps d\n",
    "  join pg_catalog.pg_rewrite r\n",
    "    on d.classid = 'pg_catalog.pg_rewrite'::pg_catalog.regclass and r.oid = d.objid\n",
    "  join pg_catalog.pg_class c on c.oid = r.ev_class\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.oid <> (select oid from t)\n",
    "  union\n",
    "  select 'table', n.nspname || '.' || c.relname, n.nspname, c.relname\n",
    "  from deps d\n",
    "  join pg_catalog.pg_constraint con\n",
    "    on d.classid = 'pg_catalog.pg_constraint'::pg_catalog.regclass and con.oid = d.objid\n",
    "  join pg_catalog.pg_class c on c.oid = con.conrelid\n",
    "  join pg_catalog.pg_namespace n on n.oid = c.relnamespace\n",
    "  where c.oid <> (select oid from t)\n",
    ") x\n",
    "order by 2"
);

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells.iter().map(|c| Some((*c).to_owned())).collect()
    }

    #[test]
    fn server_has_the_four_top_nodes() {
        let Expand::Fixed(children) = expand(&Node::Server) else {
            panic!("server children are fixed");
        };
        let labels: Vec<_> = children.iter().map(|c| c.node.label()).collect();
        assert_eq!(labels, ["Databases", "Storage", "Management", "Security"]);
    }

    #[test]
    fn databases_that_refuse_connections_are_empty() {
        let Expand::Query(query) = expand(&Node::Databases) else {
            panic!("databases are queried");
        };
        let children = (query.children)(
            &Node::Databases,
            &[row(&["postgres", "1"]), row(&["template0", "0"])],
        );
        assert!(!children[0].empty);
        assert!(children[1].empty);
    }

    #[test]
    fn schema_folders_know_whether_they_are_empty() {
        let schema = Node::Schema {
            db: "postgres".into(),
            schema: "public".into(),
        };
        let Expand::Query(query) = expand(&schema) else {
            panic!("folders are counted");
        };
        let counts: Vec<Row> = (0..18)
            .map(|ix| row(&[&ix.to_string(), if ix == 1 { "64" } else { "0" }]))
            .collect();
        let children = (query.children)(&schema, &counts);
        assert_eq!(children.len(), 18);
        assert_eq!(children[1].node.label(), "System Tables");
        assert!(!children[1].empty);
        assert!(children[0].empty);
    }

    #[test]
    fn folder_counts_bind_the_schema_for_each_placeholder() {
        let Expand::Query(query) = expand(&Node::Schema {
            db: "postgres".into(),
            schema: "public".into(),
        }) else {
            panic!("folders are counted");
        };
        assert_eq!(query.sql.matches('?').count(), query.params.len());
    }

    #[test]
    fn system_objects_carry_their_schema() {
        let object = Node::Object {
            db: "postgres".into(),
            schema: "pg_catalog".into(),
            folder: Folder::SystemTables,
            name: "pg_class".into(),
            table: String::new(),
        };
        assert_eq!(object.label(), "pg_catalog.pg_class");
        let index = Node::Object {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder: Folder::Indexes,
            name: "alerts_open".into(),
            table: "alerts".into(),
        };
        assert_eq!(index.label(), "alerts_open [hydro.alerts]");
    }

    #[test]
    fn sql_names() {
        use ddl::Quote;
        let table = Node::Object {
            db: "waterdata".into(),
            schema: "hydro".into(),
            folder: Folder::Tables,
            name: "Gauges".into(),
            table: String::new(),
        };
        assert_eq!(
            sql_name(&table, Quote::Needed).as_deref(),
            Some("hydro.\"Gauges\"")
        );
        let column = Node::Item {
            db: "waterdata".into(),
            schema: "hydro".into(),
            table: "alerts".into(),
            kind: Kind::Column,
            name: "alert_no".into(),
            label: "alert_no (integer)".into(),
        };
        assert_eq!(
            sql_name(&column, Quote::Always).as_deref(),
            Some("\"alert_no\"")
        );
        let dependency = Node::Item {
            db: "waterdata".into(),
            schema: "hydro".into(),
            table: "alerts".into(),
            kind: Kind::Table,
            name: "hydro.stations".into(),
            label: "hydro.stations".into(),
        };
        assert_eq!(
            sql_name(&dependency, Quote::Needed).as_deref(),
            Some("hydro.stations")
        );
        assert_eq!(sql_name(&Node::Databases, Quote::Needed), None);
    }
}
