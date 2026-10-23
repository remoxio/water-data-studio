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
