# To do

Features left for later, by area.

## Query Builder

- **UNION**: a query made of several built queries, each on a tab of its own,
  joined by UNION, UNION ALL, INTERSECT or EXCEPT, or by an expression of
  their numbers such as `1 UNION (2 INTERSECT 3)`.
- **Several connections**: tables of more than one schema of the server in
  one query, and builders on different servers open side by side.

## Projects

- The Projects panel (F3) is a placeholder. Before building it, settle how a
  project's own servers work: in the Servers panel under a project group,
  inside the Projects panel, or files only.

## SQL menu

- **Format Statement / Format Script**: an SQL formatter for the statement at
  the caret and for the whole script, with its own options (keyword case,
  indentation, line breaks before clauses and lists).
- **Value placeholders through domains**: a column whose type is a domain or
  enumeration gets `''`; the domain's base type would give a better one.

## Execution plans

- Execute Explain reads SQL Server's and PostgreSQL's estimated plans. Next:
  MySQL and MariaDB (`EXPLAIN FORMAT=JSON`), Oracle (`EXPLAIN PLAN` and
  `DBMS_XPLAN`) and Db2 (the explain tables, and `SYSPROC.DESIGN_ADVISOR` for
  its index advice); then SAP ASE, Derby, SQLite and Informix.
- **Actual plans**: run the statement and show real rows and times beside the
  estimates (SQL Server's `STATISTICS XML`, PostgreSQL's `EXPLAIN ANALYZE`
  inside a transaction that is rolled back).
- PostgreSQL's index suggestions are WDS's guesses from filtered sequential
  scans. With the `hypopg` extension installed, the plan could be explained
  again with the suggested index to show what it would save.
