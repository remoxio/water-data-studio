# Database Synchronization (design)

Compares two databases of the same server type and writes the script that turns
the target into the source. The script must run from top to bottom without
errors, so the order of its statements matters as much as the statements.

Status: design for review. The menu items exist and say "Not available yet".

## Where it starts

- **Tools › Compare Tools › Database Synchronization** in the main menu: nothing
  is filled in.
- **Tools › Database Synchronization** on a database in the server tree: that
  database is the source.
- Two databases selected in the server tree (Ctrl+click), right-click: the first
  selected is the source, the second the target.

The whole database is compared, every schema, not one schema. Source and target
have the same server type; they may be on different servers and different
versions.

## The window

One tab with four steps, buttons in the bottom bar (Back, Next, Compare,
Generate Script).

1. **Databases.** Source and target: server and database dropdowns. Only
   registered servers of the source's type are offered for the target.
2. **Objects.** Object types to compare (schemas, tables, views, materialized
   views, sequences, indexes, constraints, triggers, functions, procedures,
   types and domains, synonyms) and what to ignore:
   - owners, grants, comments
   - storage (tablespace, filegroup, storage parameters)
   - whitespace and letter case in view and routine bodies (on by default)
   - generated constraint names (SQL Server's `DF__…`, `PK__…`): such
     constraints match by definition, not by name
   - whether objects only in the target are dropped (on by default)
3. **Differences.** A grid grouped by schema, then object type: name, status
   (only in source, only in target, different), action (create, drop, alter,
   rebuild) and a checkbox. A schema's checkbox ticks everything in it, so a
   schema can be left out after comparing. Below the grid, the selected
   object's source and target DDL side by side (read-only editors) and the
   statements it will produce. Identical objects are hidden.
4. **Script.** The checked changes, ordered, open in a new query window
   connected to the target database. Nothing is run by the tool itself. Warnings
   (data loss, failures likely) are listed as comments at the top of the script.

Checking a change pulls in what it needs: creating a table whose foreign key
points at a table that is only in the source also creates that table. The grid
marks such rows "required by …". Unchecking a required row unchecks the rows
that need it.

## Snapshot

Each database is read into a snapshot: every object under a key
`(kind, schema, name, parent)` with its definition as data (`TableDef`,
`IndexDef`, `ViewDef`, routine text, …) and the keys it depends on.

The snapshot uses bulk catalog queries, one per kind for the whole database, not
the per-object reads of the forms; a database with thousands of tables must not
take thousands of round trips. The definitions are the same structs the forms
and Script Object already build, so the statements come from the existing
create, alter and drop builders (`alter_table(old, new)` already turns two table
definitions into the statements between them).

Objects are matched by name. A renamed object shows as one dropped and one
created. SQL Server names compare by the database's collation (usually
case-insensitive), PostgreSQL names exactly.

Before comparing, definitions are normalized so equal objects compare equal:
whitespace and comments in bodies (when ignored), SQL Server's extra
parentheses around defaults and checks, default values that are spelled
differently by different server versions. Objects created by extensions (PG)
and system objects are not compared.

## Steps

Every difference becomes one or more steps. A step is one statement with a key
and the keys it must come after:

| Step | Comes after |
|---|---|
| create schema | — |
| create type, domain, sequence | its schema, the types it uses |
| create table: columns, NOT NULL, primary key, unique, plain checks and defaults | its schema, the types and sequences its columns use |
| add, alter, drop column | the table; a dropped column's dependants dropped first |
| add foreign key | both tables and the referenced key |
| add check or default calling a function | the function |
| create index | the table and its columns |
| create or replace view | everything its query reads |
| create materialized view, its indexes | everything its query reads |
| create function, procedure | the types of its parameters and result |
| create trigger | its table and trigger function |
| grant, comment, owner | the object |
| drop anything | everything in the target that depends on it, dropped first |

Foreign keys are never part of CREATE TABLE. They are added once every table
exists, which breaks foreign key cycles (A references B, B references A) and
self-references without special cases.

## Order

All steps go into one graph. Create and alter steps take their edges from the
source's dependencies; drop steps from the target's (a view is dropped before the
table it reads). Rebuilding an object adds an edge from its drop to its create.
The script is a topological sort of the graph; among steps that are free at the
same time, the phases below decide, so the script reads in a predictable order:

1. drops of foreign keys, triggers, views and routines that are dropped or rebuilt
2. drops of indexes, constraints, columns, tables, sequences, types, schemas
3. creates of schemas, types, sequences, tables; column changes
4. functions, views, materialized views, procedures
5. constraints that wait for something (foreign keys, checks calling functions),
   indexes, triggers
6. grants, comments, owners

A cycle left after that (a view and a function reading each other) is reported
with the objects in it, and the script is not generated until one of them is
unchecked.

Routines need less ordering than views: SQL Server compiles a procedure that
names a missing table (deferred name resolution), and the PostgreSQL script
starts with `SET check_function_bodies = false`. Views, SQL Server
`SCHEMABINDING` objects and PostgreSQL `BEGIN ATOMIC` functions need the exact
order.

## Rebuilds

Some changes cannot be made in place; the object is dropped and created again:

- PostgreSQL: a column type change used by a view or rule; a view whose columns
  change in ways `CREATE OR REPLACE VIEW` refuses (removed, renamed, retyped);
  any change of a materialized view.
- SQL Server: `ALTER COLUMN` on a column used by an index, a constraint, a
  default, a computed column, statistics or a schema-bound object; identity and
  filegroup changes; most changes of memory-optimized tables.

Everything that depends on a rebuilt object in the target is dropped before it
and created after it, even when that dependant itself is unchanged (taken from
the source when it exists there). This closure is followed transitively.

Where dependencies come from:

- PostgreSQL: `pg_depend` (views through `pg_rewrite`, column defaults, owned
  sequences, extension members), `pg_constraint`, `pg_index`, `pg_trigger`.
  Function bodies other than `BEGIN ATOMIC` are not tracked by PostgreSQL;
  such dependencies are not seen.
- SQL Server: `sys.sql_expression_dependencies` (views, routines, triggers,
  computed columns, checks, defaults), `sys.foreign_keys`, `sys.index_columns`,
  `sys.sql_modules.is_schema_bound`, column types (`sys.columns.user_type_id`),
  table-valued parameter types. Synonyms are matched by name only.

These are database-wide forms of the tree's Dependencies queries
(`depends_on`, `referenced_by`) that each dialect already has.

## Data

The script changes structure only. Steps that lose data or may fail on existing
rows are marked in the grid and listed in the script header:

- drop table, drop column
- narrowing a type (length, precision, a type with fewer values)
- NOT NULL on a column, or a new NOT NULL column without a default
- a new unique key or check the existing rows may break
- a table rebuild (SQL Server identity, filegroup, memory-optimized): the table
  is dropped and created empty

Data-losing steps start unchecked. Copying a rebuilt table's rows through a
temporary table is a later option.

## Special tables

- SQL Server temporal tables: `SYSTEM_VERSIONING = OFF` before the change and
  back `ON` after; the history table changes with it.
- SQL Server graph and ledger tables: compared; ledger tables cannot drop
  columns, which is reported.
- Partitioned tables: PostgreSQL partitions compare as tables attached to their
  parent; SQL Server partition functions and schemes compare as objects.
- PostgreSQL inheritance: parents before children.
- Sequences: the definition is synchronized, not the current value.
- Roles, logins, users and database settings are not synchronized; a grant to a
  principal the target lacks is a warning.

## Code

- `wds-catalog/src/sync.rs`: snapshot model, matching, steps, the graph and its
  order, rebuild closure, warnings. Generic, no SQL.
- A `Synchronize` trait per dialect, next to `Catalog`, `Scripts` and `Forms`:
  the snapshot queries, building the snapshot from their rows, the statements of
  each step, which changes need a rebuild. `Dialect::synchronize()` returns
  `None` for dialects without it; the menu item then says "Not available yet".
- `wds-app/src/synchronization.rs`: the window; reads both snapshots in the
  background, one connection each.

## Tests

- Unit tests of the order on hand-built snapshots: foreign key cycle,
  self-reference, view on view, rebuild closure, drop order, required changes.
- VM tests per dialect: pairs of databases made from scripts with known
  differences. Generate the script, run it on the target, take a new snapshot:
  no differences left. Also every sample database against an empty one, both
  ways (create everything, drop everything).
- Hard cases among the fixtures: foreign key cycle, view on view on a changed
  column, a check calling a function, a trigger function, a sequence default,
  SQL Server schema-bound view with an index, a temporal table, a computed column
  on a changed column, generated constraint names.

## Phases

1. PostgreSQL and SQL Server: schemas, tables (columns, constraints, defaults),
   indexes, views, materialized views, sequences, grants, comments, owners. The
   window with the differences grid, side-by-side DDL and the script in a query
   window.
2. Functions, procedures, triggers, types and domains, synonyms, rules; rebuild
   closure through routines.
3. Run the script from the window (in a transaction where the server allows DDL
   in one), saved comparisons, a difference report, data-keeping table rebuilds.
4. The other dialects as they arrive (MySQL and MariaDB, Oracle, Db2 LUW,
   Sybase ASE, …).
