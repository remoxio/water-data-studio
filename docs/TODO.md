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

## Code menu

- **Format Statement / Format Script**: an SQL formatter for the statement at
  the caret and for the whole script, with its own options (keyword case,
  indentation, line breaks before clauses and lists).
- **Value placeholders through domains**: a column whose type is a domain or
  enumeration gets `''`; the domain's base type would give a better one.

## Execution plans

- Execute Explain reads the plans of every dialect WDS browses. SAP ASE
  (`SET SHOWPLAN`), Derby (runtime statistics) and Informix (`SET EXPLAIN`)
  come with their dialects.
- Db2's plans are read from the explain tables in SYSTOOLS, which WDS makes
  when neither the user nor SYSTOOLS has them. A user with explain tables of
  their own gets them filled, and WDS finds no plan in SYSTOOLS.
- **Execute Explain Analyze** runs each statement in a transaction it rolls
  back. SQLite tells no plan of a run; MySQL tells one only for queries and
  for UPDATE or DELETE of several tables; Oracle's needs SELECT on
  `V$SESSION` and `V$SQL_PLAN_STATISTICS_ALL`, and runs only queries and DML.
  Db2 tells what a run did only through an activity event monitor with
  section actuals (`EXPLAIN_FROM_ACTIVITY`), which WDS does not set up.
- Only SQL Server suggests indexes itself; for the others WDS guesses from
  tables read whole to keep the rows a condition picks. Oracle's SQL Tuning
  Advisor could suggest them where its Tuning Pack is licensed, Db2's
  Design Advisor (`SYSPROC.DESIGN_ADVISOR`) everywhere. On PostgreSQL with
  the `hypopg` extension installed, the plan could be explained again with
  the suggested index to show what it would save.

## Db2

- **Table storage**: the Storage page sets table spaces, organization,
  compression, data capture, append, percent free, lock size and the like;
  multidimensional clustering (ORGANIZE BY DIMENSIONS), PARTITION BY and
  DISTRIBUTE BY are not read, and CREATE scripts leave them and
  system-period versioning (`ADD VERSIONING`) out.
- **Sequences**: ORDER is not set; a DECIMAL sequence is made with Db2's
  default precision.
- **External routines**: Db2 keeps no statement of a C, Java or CLR routine;
  CREATE could be made from the catalog as it is for sourced functions.
- **Modules**: listed and dropped; their functions, procedures, types and
  variables are not browsed, and modules are not scripted.
- **Groups** have no forms: users and roles have, with their database
  authorities, roles and object privileges. The debugger is not there yet.
