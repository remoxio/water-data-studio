# Schema Compare and Synchronize

Schema Compare shows how the objects of two databases differ, and its
Synchronize… writes the script that makes the target like the source. It
compares one or more schemas at once, on servers of the same type; the servers
may be different hosts and versions.

## Where it starts

- **Tools › Schema Compare**.
- The same item on a Database or Schema node of the server tree: that database,
  or that schema alone, is the source.
- A task file (`.wds`) saved from its steps, from File › Open, Open Recent or
  the Files panel; `wds task` runs one on the command line.

Its three steps, in a tab of the workspace, remember the last comparison:

1. **Databases:** each side's server and database; a button swaps the sides.
2. **Objects:** the source's schemas (All, None) and the kinds of objects. When
   one source schema is checked it maps to a target schema chosen from a list,
   so `hydro` can be compared with `hydro_test`; with several checked, each maps
   to the target schema of the same name.
3. **Options:** what to ignore (whitespace, letter case, grants, comments,
   owners, storage, column order), and whether every difference starts checked
   for the script.

Save… keeps the steps in a task file.

## The comparison

A document tab with a grid: a checkbox, the status (different, only in the
source, only in the target; identical ones on request), the type and the names
on both sides. Below it, the selected object's two definitions as a line diff.
The toolbar has Change (the steps again), Compare Again, Synchronize…, Check All
and Uncheck All. It starts with none checked, or every difference when the
Options step says so.

## Reading a database

Objects are listed and scripted as Script Object does it, so every dialect with
Script Object works without code of its own. Each object is read once: its
CREATE, its DROP and, for a table, its `TableDef`. Reads go in batches over one
connection per side, both sides at the same time.

Left out: objects that belong to an extension (PostgreSQL), what a dropped
ledger table leaves behind (SQL Server), sequences and indexes that are parts of
a table (identity sequences, indexes behind primary and unique keys), and system
schemas. Comments in front of a definition are not compared.

Objects match by folder, schema (mapped to the target's), name and parent
table. Names fold case on SQL Server, MySQL and MariaDB. Tables compare as
normalized `TableDef`s; everything else as its normalized CREATE text.

## The script

Synchronize… opens a dialog with the plan and four tabs:

- **Made Again**: objects in the target that are unchanged themselves but
  depend on something dropped or changed (a view on a retyped column, a rule, a
  materialized view and its indexes; on SQL Server also an index on a column
  whose type changes). Checked ones are dropped first and made again after.
- **NOT NULL Columns**: columns that become NOT NULL or are new without a
  default. Each is filled with a value first, allowed NULL, or left as it is.
- **Options**: the statement end, a header, comments before each object.
- **Script**: the result, with warnings. High: a table or column is dropped
  with its data, or a NOT NULL left as it is fails on rows without a value.
  Medium: a column's type changes and values that do not fit fail or are cut.

New tables are made from their definitions with `create_table`, and tables
change in place through `alter_table`; on SQL Server a primary or unique key on
a column whose type changes is dropped just before and added again in the same
change. Other objects are dropped and created again, or replaced where their
CREATE does that (`CREATE OR REPLACE`, `CREATE OR ALTER`). SQL Server keeps the
text of the batch a view, routine or trigger is made in, so a comment in front
of one ends its own batch. The order:

1. foreign keys of tables that are dropped or changed
2. drops of other objects, readers before what they read
3. dropped tables
4. new schemas, types and sequences
5. NOT NULL fills, then table changes
6. other creates, in Script Object's dependency order
7. foreign keys, then triggers

The script opens in a new Query Analyzer on the target, or is saved or copied.
Nothing runs by itself.

## Known limits

- PostgreSQL definitions name types and tables relative to the reading
  session's `search_path` (`'active'::station_status`, `ON stations`). The
  script works when the target's `search_path` holds those schemas.
- Rows are not kept through table rebuilds the dialect cannot do in place; such
  changes are warned about.
- SQL Server statistics made by hand are not compared; one on a column whose
  type changes stops the change.
- Roles, logins, users and database settings are not synchronized.

## Later

- Run the script from the dialog, in a transaction where the server allows DDL
  in one.
- Saved comparisons and a difference report.
- SQL Server temporal and ledger tables, `SCHEMABINDING` rebuilds.
- Data-keeping table rebuilds through a temporary table.
