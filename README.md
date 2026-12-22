# Water Data Studio

A cross-platform (Linux, Windows, macOS) database manager written in Rust,
inspired by Aqua Data Studio. Database access goes through standard JDBC
drivers hosted in an embedded JVM, so any database with a JDBC driver works.

## How it works

```
Rust (wds-jdbc) ──JNI──▶ embedded JVM ──▶ URLClassLoader per driver ──▶ java.sql.Driver ──▶ database
```

- **`jvm`** finds a Java runtime and loads `libjvm.so` / `jvm.dll` /
  `libjvm.dylib` at runtime (the [`jni`](https://crates.io/crates/jni) crate's
  `invocation` feature), so the binary is not linked against Java and needs
  only a JRE at runtime, not a JDK at build time.
  Lookup order: `--java-home`, `WDS_JAVA_HOME`, `./jre` next to the
  executable (`Contents/PlugIns/jre` in the macOS app), `JAVA_HOME`, `java` on
  `PATH`. Java 21 or newer: the current Hive
  and Derby drivers need it.
  The JVM runs in UTC, so dates come back as stored, not in the local time
  zone (PostgreSQL's `timestamptz` shows `+00`).
- **`jdbc`** loads each driver jar into its own `URLClassLoader` and
  instantiates the driver directly instead of going through `DriverManager`.
  Drivers are loaded on demand and never clash with each other.
- **`drivers`** maps JDBC URL prefixes to a driver class and jars
  (`wds --list-drivers`). Any other driver works with `--driver-class` and `--jar`.

Java exceptions come back as `Error::Java`, carrying the cause chain and SQLState.

## Layout

| Path | What |
|---|---|
| `crates/wds-jdbc` | Library: JVM bootstrap, driver loading, connections, query execution |
| `crates/wds-cli` | `wds` binary: runs SQL through a driver, manages the registered connections, and runs scripts, browses and compares them through `wds-service` |
| `crates/wds-servers` | Registered servers: the server types, the connection files and the passwords sealed in them; UI-free |
| `crates/wds-service` | The work on registered servers that the app and `wds` share: sessions, logins, the tree's reads, checked runs, scripts, schema and data compares, data masking, the settings; UI-free |
| `crates/wds-catalog` | The server tree, scripts and object forms for each SQL dialect (PostgreSQL, SQL Server, MySQL, MariaDB, Oracle, SQLite); UI-free |
| `crates/wds-app` | `waterdatastudio`, the desktop app ([GPUI Kit](https://github.com/longbridge/gpui-kit)) |

## Running

The installers carry no drivers: the first connection that needs one
downloads it from its vendor's official channel (Maven Central, or GitHub
releases for Cassandra's) and checks it against the SHA-256 pinned in
`crates/wds-jdbc/src/downloads.txt`; a jar that is there and matches is used
as it is, and one that differs, as after an update that pins a newer driver,
is downloaded again. No account is needed. The drivers directory comes from
`--drivers-dir`, then `WDS_DRIVERS_DIR`, then `drivers` in the settings folder
(`~/.waterdatastudio/drivers`). In development `.cargo/config.toml` points
`WDS_DRIVERS_DIR` at the project's `drivers/`, which you can fill at once
with:

```sh
drivers/fetch.sh
```

It downloads the same list. SAP jConnect (Sybase ASE) has no public download:
copy `jconn4.jar` from an SAP ASE or SAP ASE SDK installation into the drivers
directory, or set `SYBASE` to one and the script copies the jar from there.
Every database is reached through a JDBC jar.

## Databases

Supported, and tested against the servers of the test VM (`testenv/`) or
local files: PostgreSQL, Apache Cloudberry (through the PostgreSQL driver),
MySQL, MariaDB, SQL Server, Oracle, Db2 LUW, Informix, SAP ASE (Sybase),
Apache Derby (network and embedded), Apache Hive, Apache Cassandra, MongoDB
(Enterprise and Atlas; MongoDB's driver refuses Community servers) and SQLite.
Any other database runs queries through its own JDBC driver: the Generic JDBC
server type takes a URL, the driver's class and its jars (tested with H2).

MySQL 4.0 and 4.1, which have no information_schema, are the MySQL 4.x type:
Connector/J 5.1.49, the last that talks to them, connects, and the server
tree, Script Object, Edit Table Data and completion read the catalog with SHOW
statements; there are no forms. Tested against a MySQL 4.0.27 server, which the
test VM does not have.

Postponed, to be decided later, because no local test server is available:

| Database | Why |
|---|---|
| InterBase | Embarcadero's developer edition needs a registered download and a manual install; its driver (InterClient) ships only with it |
| Db2 for IBM i (iSeries, AS/400) | Needs IBM i hardware or a hosted system (such as PUB400.com); driver: JTOpen `net.sf.jt400:jt400` |
| Amazon Redshift, Snowflake, Amazon Athena | Cloud services that need accounts; drivers: `com.amazon.redshift:redshift-jdbc42`, `net.snowflake:snowflake-jdbc`, AWS's Athena JDBC 3.x |
| VoltDB | The community edition was withdrawn; driver: `org.voltdb:voltdbclient` with Guava and Netty |

Dropped: ParAccel (discontinued). Greenplum's open-source edition was archived;
Apache Cloudberry, its open-source successor, takes its place.

```sh
# Postgres
WDS_PASSWORD=secret cargo run -p wds-cli -- --url jdbc:postgresql://localhost:5432/postgres -u postgres "select version()"

# SQL Server
WDS_PASSWORD=secret cargo run -p wds-cli -- -u sa \
  --url "jdbc:sqlserver://192.168.122.10:1433;databaseName=master;encrypt=true;trustServerCertificate=true" \
  "select @@version"

# SQLite (no server needed)
cargo run -p wds-cli -- --url jdbc:sqlite:/tmp/test.db "select sqlite_version()"
```

Each SQL argument is executed as one batch; every result set and update count
it produces is printed. `--max-rows` (default 100) caps the rows fetched per result set.

### Connections

`wds conn` (or `wds --conn`, `wds connection`) manages the connections the
desktop app has registered, in `connections/` of the settings folder
(`WDS_CONFIG_DIR`, else `~/.waterdatastudio`). Each has an ID that stays when it
is renamed or moved, shown in Server Properties; commands take the ID or its
first characters (at least 4). A running app follows the changes.

```sh
wds conn list                     # --group VM, --json
wds conn add --name "VM PostgreSQL" --type postgresql --host 192.168.122.60 \
  --database postgres --user postgres --remember-password
wds conn add                      # on a terminal: asks for each detail
wds conn show 3f2a
wds conn edit 3f2a --port 5433    # without options: asks for each detail
wds conn test 3f2a
wds conn del 3f2a                 # --yes to skip the question
wds conn types
wds conn add --name H2 --type "Generic JDBC" --url jdbc:h2:/data/h2/wds \
  --driver-class org.h2.Driver --jar /drivers/h2-2.3.232.jar --user sa
```

Passwords are never options: `--remember-password` asks for one (or takes
`WDS_PASSWORD`), `--password-stdin` reads it from standard input, and it is
kept encrypted, as the app keeps it.

`wds run`, `wds databases`, `wds browse` and `wds compare` work on a
registered connection through the same code as the app: its remembered
password (else `WDS_PASSWORD`, `--password-stdin`, or asked), SSH tunnel, SSL,
data masking, and the scripting settings of `options.json`.

```sh
wds run 3f2a "select * from hydro.stations"          # each argument a batch
wds run 3f2a -d waterdata -f report.sql --format csv # or json; - reads standard input
wds run 3f2a --transaction -f changes.sql             # all kept, or rolled back
wds run 3f2a --check -f changes.sql                   # run, then rolled back
wds databases 3f2a
wds browse 3f2a Databases waterdata hydro Tables      # as the Servers tree lists them
```

A script is split as the Query Analyzer splits it: into batches at lines
holding only the Settings' separator (`--separator`), and for servers whose
drivers take one statement at a time, into statements. Without
`--transaction`, each statement commits as it ends and one the driver fails
stops the script. Result sets go to standard output, errors to standard
error; a failed statement makes `wds` exit with 1.

`wds compare` writes the script that makes a target database or schema like a
source, as Schema Compare and Data Compare do. A side is
`ID[/DATABASE[/SCHEMA,…]]`: the database defaults to the connection's, the
schemas to all but the system's.

```sh
wds compare schema 3f2a/waterdata/hydro 3f2a/waterdata2 -o upgrade.sql
wds compare schema dev-1/app prod-7/app --list        # the differences only
wds compare data 3f2a/waterdata/hydro 3f2a/waterdata2 -o rows.sql
wds run 3f2a -d waterdata2 --transaction -f upgrade.sql
```

- **Schema:** tables are altered in place; other objects are dropped and
  made again, or replaced. The script runs in dependency order: whatever in
  the target depends on an object that goes or changes is dropped first and
  made again after. Warnings (dropped columns, narrower types, columns
  becoming NOT NULL) go to standard error and the script's header;
  `--fill` and `--allow-null` handle the NOT NULL columns, `--no-drop`
  keeps what only the target has.
- **Data:** each table's rows are matched by its primary key; tables
  without one are skipped and named. Rows are added and changed with
  referenced tables first, and removed with referencing tables first, as
  the target's foreign keys need. PostgreSQL and SQL Server turn the
  target's triggers off while the rows change (`--fire-triggers` keeps
  them); MySQL, MariaDB, Oracle and Db2 cannot within a transaction, and
  `wds` says when they will run. PostgreSQL's identity and serial numbering
  is moved past the inserted rows; the script's header names Oracle's and
  Db2's, which stay.

`wds task` runs a task file (`.wds`) the app saved: Tools › Schema Compare,
Data Compare and SQL Script end in Save…, which keeps their steps' settings.

```sh
wds task nightly.wds -o upgrade.sql   # a schema or data compare's script
wds task nightly.wds --list           # the differences only
wds task report.wds --format csv      # a SQL task: run, result sets to standard output
```

A task names each connection by its ID and its name, never with a password;
where the ID is not registered, as on another computer, the name finds it. A
data compare task compares one table or query per side, as the app does, and
a SQL task's script file is found from the task file's folder. `wds task`
writes a compare's script and does not run it.

## Desktop app

```sh
cargo run
```

The window follows Aqua Data Studio's layout: a menu bar (File, Edit,
Server, Query, Code, Tools, Window, Help; Server › DBA Tools shows the tools
of the server selected in the tree), the Servers / Files tabs on
the left, and the Register Server dialog (Server ›
Register Server…, or Insert). WDS keeps its settings in `~/.waterdatastudio`
on every system (override with `WDS_CONFIG_DIR`; the `~/.config` folder of
earlier versions is moved there once). Each registered server is a file in
its `connections/`, and a server group (New Server Group in the tree) is a
folder there;
with "Remember Password" the server's file keeps the password too, encrypted
with the folder's own key (`passwords.key`), so copying the whole folder to
another machine takes everything along; earlier versions' keychain entries
move into the files once. File › Import from Aqua Data Studio... brings over the servers
registered in ADS (`~/.datastudio/connections`) with their groups; it opens
once by itself when that folder is there, and can be run again.
The dialog's Filter tab says which databases and schemas a server's tree
and its Query Analyzers' Database list show: all, only those listed, or all
but those listed (one name a line, `*` for any characters and `?` for any
one, in any case). Databases on servers that have them, schemas on those
whose tree lists them (PostgreSQL, Oracle, Db2); changed, the server's
tree is listed again.
The SSH tab connects through an SSH server (russh, pure Rust): a port of
this computer is forwarded to the General tab's host and port as the SSH
server reaches them (often `localhost`), and every connection to the same
place shares the tunnel, which opens on the first connection and is opened
again once it drops. It logs in with a password, a key file (the usual
`~/.ssh` keys when none is given, with its passphrase) or the SSH agent
(`SSH_AUTH_SOCK`; Windows' OpenSSH agent). The SSH server's key is checked
against `~/.ssh/known_hosts` and WDS's own `known_hosts`: an unknown key is
shown with its fingerprint when the tree or Test Connection first meets it,
and kept once trusted; a key that changed is refused. The password or
passphrase is sealed in the server's file like the login's. The backup and
restore tools and `wds conn test` go through the tunnel too; a URL on the
Driver tab or an Oracle TNS name cannot.
A Generic JDBC server is any database with a JDBC driver: the General tab
takes its URL, the driver's class and its jars (paths, or names in the
drivers folder); Add Jar fills in the class the jar declares in
`META-INF/services/java.sql.Driver`. Its Query Analyzers run statements one
at a time, split at semicolons outside BEGIN … END, as most drivers run one
statement at a time; its tree is not browsed.
The SSL tab sets the connection's TLS as the driver's own properties, which
win over the Driver tab's: Off, Require (encrypted, any certificate), Verify
CA or Verify Full (the certificate's host name too), with the CA's
certificate, the client's certificate and key, and a password, each as the
driver takes it. PostgreSQL (`sslmode`, PEM files, a PKCS-8 or PKCS-12
key), SQL Server (`encrypt`, `trustServerCertificate`, a trust store, or
the server's PEM certificate with Strict, TDS 8), MySQL (`sslMode`, Java key
stores), MariaDB (`sslMode`, a PEM certificate, a key store), Oracle (TCPS
on the listener's TCPS port, trust and key stores, `ssl_server_dn_match`) and
Db2 (`sslConnection`, a certificate or trust store); other types set theirs
on the Driver tab. The backup tools follow it. Tested on the VM: Require
connects to MySQL and SQL Server, whose certificates are their own making,
and Verify Full turns them down.

In the server tree, right-click selects a node and opens its menu (a schema,
a folder of objects, an object). F5 (DataGrip's keys: Ctrl+F5) refreshes the
selected node while the tree has focus. Ctrl and Shift click select several nodes; dragging them into a
query window drops their names, comma separated, where they are dropped.
A database's Tasks (its menu, and Server › DBA Tools) take it
offline and bring it online, shrink it or its files, back it up and restore
it, each dialog with a Script button that opens its statements in a Query
Analyzer instead. SQL Server has them all: Take Offline closes the other
sessions if asked, else fails while there are some; Shrink Database and
Shrink File show the allocated and free space and release unused space,
reorganize to a size, or empty a file; Back Up writes a full, differential or
log backup (copy-only, overwriting or adding, verified, with checksums,
compressed) to a file on the server, picked from the server's folders, with
its progress and Stop; Restore (also Restore Database on the Databases
folder) reads the backup sets a file holds and restores one, under another
name with its files renamed after it, replacing a database, leaving it ready
or restoring. A database's state shows in the tree: (Offline), (Restoring),
(Single User). Detach takes a database off the server, leaving its files
(closing connections and updating statistics first if asked); Attach Database
on the Databases folder reads the name and files of a primary data file picked
from the server's folders, finds a file moved along with it, and attaches it
under any name, making a new log file where the old one is gone.
PostgreSQL's Take Offline refuses connections (closing those there if asked)
and its Shrink is VACUUM FULL; MySQL's and MariaDB's Shrink runs OPTIMIZE
TABLE on each table, a step each, telling what fails; SQLite shrinks with
VACUUM, backs up into a file of this computer and restores from one. Tasks run
on a connection of their own.
Oracle backs up a schema (Tasks on the schema; Restore Schema on the Schemas
folder) with Data Pump jobs running on the server, so nothing is installed
here: Back Up exports to a file in a directory the login may use (definitions
and data or definitions only, consistent as of its start), asking before
writing over one; Restore reads which schemas a file holds and imports one
into the same schema or another (new type identifiers for a copy), replacing,
emptying, adding to or leaving the tables there, creating the schema where
the backup holds its user. Once a job ends its log is read back and what did
not go through is told; Stop stops the job on the server, deleting what an
export wrote.
PostgreSQL, MySQL and MariaDB are backed up and restored on this computer with
their own client tools, which WDS does not ship: pg_dump, pg_restore and psql;
mysqldump and mysql; mariadb-dump and mariadb. Settings › General › Client
Tools finds the newest in the PATH and where installers put them, or takes a
folder, and says how to install those missing; Back Up and Restore point
there when a tool is missing, or pg_dump is older than the server. Back Up
writes pg_dump's custom format or plain SQL (schema, data or both; owners,
privileges, DROP and CREATE DATABASE as asked) or a mysqldump script
(consistent snapshot, routines, events, triggers); Restore (also Restore
Database on the Databases folder) reads the format a file has, runs
pg_restore, psql or mysql, creating the database first when it is not
there. The password goes to the tool in a file only the user can read,
deleted after; Script shows the command, which asks for it. A MariaDB dump
whose column defaults use sequences names their database, so it restores
only under its own name.
Typing in the tree is a quick search, as in Total Commander: each character
goes to the first node below whose name starts with all typed so far (shown
at the panel's foot; one no node starts with is dropped), Backspace takes
one back, and Escape or moving elsewhere ends it.
The server tree, scripts, forms and auto completion work on PostgreSQL,
SQL Server, MySQL, MariaDB, Oracle and SQLite; a MySQL or MariaDB database is a
schema, so its folders sit right under it. Create, Alter, Drop and Properties
forms cover each server's objects where it has them: databases (Alter
Database too), schemas, tables, views and materialized views, indexes,
triggers and rules, sequences, synonyms, procedures and functions, Oracle's
packages and types and MariaDB's packages (a specification and a body), PostgreSQL's domains, types,
operators and aggregates, SQL Server's user defined data types, defaults and
rules (bound again where they were), MySQL's and MariaDB's events, users and
roles (SQL Server's logins and server roles, and each database's users and
roles), tablespaces and Oracle's data files, directories, profiles and
scheduler jobs, and SQL Server's linked servers, backup devices, audits and
audit specifications, and the Agent's operators, alerts and jobs. On MySQL and MariaDB, Security lists roles with
their members and users; Create, Alter and Drop of roles and users edit their
roles, server and database privileges and object permissions. Each dialect supplies its catalog queries, script verbs and
statements, and which form fields apply (`Catalog`, `Scripts` and `Forms` in
`wds-catalog`); the tree, menus and forms are shared. Other server types run
queries but cannot be browsed yet.
Query windows complete the server's keywords, schemas, their
objects after `schema.`, columns after a table or its alias and `.`, and the
columns of the statement's tables on their own
(Query › Auto Complete; Ctrl+Space shows the list); the lists are read as needed and kept
until Query › Refresh Auto Complete. A schema's menu creates, drops and shows schemas, and writes their
CREATE and DROP scripts into a query window. A table's menu writes its
SELECT, INSERT, UPDATE and DELETE templates, CREATE (Full adds storage,
comments, indexes, triggers and grants), DROP, GRANT and REVOKE, following
Settings › Scripting; Table Properties shows the Alter Table form read
only. An index's menu (under its schema, its table or a table's Referenced
By) creates, alters (name, tablespace, comment), drops and shows indexes, and
writes their CREATE, CREATE (Full) and DROP scripts. Tables, views and other
objects listed as a table's dependencies expand and have their own menus.
Tools › Schema Compare, Data Compare and SQL Script are steps: the
databases, what is compared or run, and the options. Save… keeps them in a
task file (`.wds`, JSON) that File › Open, Open Recent and the Files panel open
again at the steps, and that `wds task` runs. SQL Script opens its script, a
file or SQL of its own, in a Query Analyzer on the database chosen.
Every tool's steps open in a tab of the workspace, as tall as the tab; the tab
closes once its work opens in a tab of its own, and asks first when it is
closed while still working. A task file already open shows its tab.
Tools › Schema Script Generator scripts the objects of a database or schema
chosen in a few steps, in an order that runs: what an object needs comes
first, foreign keys follow the tables and triggers come last, and the DROPs,
when asked for, go first in reverse. The script opens in a tab, which opens
the steps again, generates again and saves to a file.
File › New › ER Diagram draws a
database's or schema's tables and views with their foreign keys. Boxes drag
into place; Save keeps the diagram in a `.wdsdiagram` file (JSON) with where
its boxes are, which File › Open and Open Recent open again without the
server. Generate Again, and coming back from a form opened from the diagram,
read the database again: the boxes stay, new tables come in to the right. A
double click opens a table's Alter Table form or a view's Alter View; New
Table opens Create Table in the diagram's schema; Remove from Diagram
(Delete) leaves a box out; Script opens the Schema Script Generator at the
diagram's tables.
Tools › Import Data (also the tree's Tools menu, at the table chosen) puts
the rows of a CSV or other delimited file, or of an Excel or OpenDocument
sheet (xlsx, xls, xlsb, ods; read with calamine), into a new table or one
there is. A text file is read in the encoding chosen (a byte order mark wins;
bytes not of it are told), its delimiter guessed unless chosen, quoted fields
keeping delimiters and line breaks; numbers may have a decimal comma, and
empty values may be NULL. A new table's columns get types from their values
(whole numbers, decimals with their precision, booleans, ISO dates such as
`2026.10.31.` and timestamps, text with room to spare; digits with leading
zeros stay text), in the server's own type names, all editable, and names in
the case the server needs no quotes for; a table there is takes the file's
columns by name, or in order. Every value is checked against its column
first, row and column told of what cannot go in; then the rows go in 200 an
INSERT (a block of INSERTs on Oracle) in one transaction, optionally after
deleting the table's rows. A row the server turns down is found and named,
and a failure or Stop rolls everything back, dropping a table made for it.
Dates are written so no session setting can misread them (`DATE '…'` on
Oracle, `'YYYYMMDD'` and `'…T…'` on SQL Server).
The Files panel (Alt+2) shows the folders mounted in it (right-click File
System › Mount Folder…), each folder read as it is opened; F5 reads the open
ones again, and typing is a quick search as in the server tree. A double
click, Enter, File › Open and Open Recent open a file by its kind: an SQL
file in a Query Analyzer on the server picked for it (the last one, or the
one selected in the Servers panel), or in a text editor; JSON, XML, CSV,
text, log, Markdown, YAML and settings files in a text editor tab (JSON and
XML coloured and folding; up to 10 MB); pictures in the picture viewer;
anything else in the system's application for it. Programs and scripts are
never started. A file already open shows its tab. A Query Analyzer or text
editor opened from a file saves back to it (File › Save, Ctrl+S; Save As),
its tab showing the file's name and * once changed; files are read as UTF-8
and keep their byte order mark and line endings. The panel's menus make new
files and folders, rename (open tabs follow), delete (Delete, asked first),
show a file in the file manager and open it in the system's application;
dragging an SQL or text file into a Query Analyzer inserts its text.
A Query Analyzer's Database list follows a `USE` it runs (SQL Server, MySQL,
MariaDB), and its refresh button lists the server's databases again.
Each Query Analyzer's script, server, database and file are kept in
`~/.waterdatastudio/history` as they change, so quitting loses nothing:
the windows open again at the next start (a file's script read again from
it unless it had changes not saved), and closing a window's tab deletes
what was kept of it. An empty window keeps nothing.
A Query Analyzer's results show as grids, a record at a time (Form: each
column's name and value, with the record's number to go to), or as text. A
grid's column header sorts its rows (ascending, descending, then as read;
numbers as numbers, NULLs last; only the rows read, when there are more).
A query that only reads, run on its own, shows its first 500 rows, and the
rest are read 500 at a time as the grid scrolls, from its result set kept
open on the window's connection (SQL Server's as a server cursor, so other
statements run meanwhile; a query that cannot be one, as FOR JSON, is read
whole). Right after the first page, the query runs again as a `SELECT
COUNT(*)` for how many rows it gives in all (`500 of 1234 record(s)`);
Export and Save Results read the rest first, the Form view's Next, Last and
record number read on as far as they go, and Text output reads every row at
once (switched to after a run, it shows the rows the grid has read). A table's or view's Select Rows (its menu in the Servers panel)
opens its `SELECT * FROM` in a Query Analyzer, read the same way. The Filter box shows the rows with a value containing
its text; a cell's menu keeps only the rows with its value or leaves them
out (`name = 'x'`, `name <> 'x'`, `is NULL`; more values of a column add
up), each filter shown above the grid and taken off by a click. A
table's Edit Table Data (its menu in the Servers panel) opens its rows in a
tab of their own, read 500 at a time as the grid scrolls, in the order of
the primary key. Its WHERE and ORDER BY boxes take SQL, completed as in a
query window, and run on the server (Enter, Run, F5): a column header's
sort fills in ORDER BY and a cell's filters add to WHERE (Oracle's dates as
`TIMESTAMP` literals). How many rows the condition lets through is counted
right after the first page.
With a primary key, its values change in their cells (double click or F2;
Enter keeps the value, Esc drops it; an empty value is NULL but in text
columns; Set to NULL in a cell's menu), Add Row adds one after the selected
row and Remove Rows marks the selected ones for deleting. The changes stay
marked till Submit runs them in one transaction, asking first when rows are
to be deleted; Preview SQL shows its statements and Revert drops them. A
statement that fails, or finds no row or more than one, rolls them all back
and keeps the changes. Columns numbered or computed by the server, masked
ones and large values are read only, and a table without a primary key is
only read. A Query Analyzer's result is edited the same way when its
columns are one table's, its primary key among them (an alias is written to
its column; Revert, Preview SQL and Submit show above the grid once
something changed). The drivers tell where the columns come from, but SQL
Server's, which describes the query instead (`sp_describe_first_result_set`,
for a batch's first result), and Oracle's, whose results stay read only; a
read-only cell's menu says why. A result's changes run on a connection of
its own, or, with Auto Commit off, in the window's open transaction (back to
a savepoint when one fails).
What a script prints (PostgreSQL's notices, SQL Server's PRINT, Oracle's
DBMS_OUTPUT, read after each batch) shows in Messages, which comes to the
front after a run without result sets. Query › Show DBMS_OUTPUT (Alt+F9),
on by default, is an Oracle window's own: off, its runs neither turn
DBMS_OUTPUT on nor read it, and the server stops keeping it.
Query › Execute Current (Ctrl+Enter) runs the selection, or else the
statement at the caret (DataGrip's and Aqua Data Studio's key profiles give
it their Ctrl+Enter). A run asks before an UPDATE or DELETE without WHERE (or
a join, LIMIT or TOP), which changes every row of its table, and asks for
the values of its parameters: `:name`, `${name}`, `?` (not on PostgreSQL,
where it is a JSON operator) and, on Oracle, `&name`; values go into the SQL
as written and are offered again next time. Settings › General › Query
Execution turns either question off; Query › Ask for Parameters (the
toolbar's `(x)`) is the same switch. Query › Connection › Disconnect closes a window's
connection, which the next run opens again, Reconnect opens a new one at
once, and Change Server moves the window, its script kept, to another
server, its results gone; Reconnect All Windows and Disconnect All Windows
do it for every Query Analyzer. Each says first when it rolls back an open
transaction.
Query › Stop (Shift+F5) cancels the statement running, or a page of rows
being read, and runs no more of the script; the server tells it stopped
(`canceling statement due to user request`, ORA-01013). Query › Auto
Commit, on by default, commits each statement as it ends; turned off, a
window's statements wait in a transaction for Commit (Ctrl+Shift+C) or
Rollback (Ctrl+Shift+R), and Execute Explain Analyze undoes its run to a
savepoint inside it. With a transaction open, turning Auto Commit on asks
to commit or roll back, picking another database or closing the window says
it rolls back, and a connection closed rolls back, whatever the driver
would do.
Code › Format Statement (Ctrl+B: the selection, or the statement at the
caret) and Format Script (Ctrl+Shift+B) lay queries and DML out a clause a
line, subqueries lined up in their parentheses, lists and conditions
chopped down a line each when longer than the line width, a table's columns
one a line; only whitespace and the case of keywords change (Settings ›
General › Scripting: keyword case, line width, indentation), checked token
by token. Routines, PL/SQL blocks, MySQL `DELIMITER` sections and other
statements keep their layout, and a keyword only changes case where no name
can be written so (reserved words on SQL Server and MySQL, whose names may
keep their case). A
grid's Chart button shows its result set as bars, a line, an area or a pie
of one column's values by another's, totalled (sum, average, count, minimum,
maximum) where a label repeats, over the rows its filter shows; saved as PNG
or SVG. A chart is read only once turned on, and again when what it shows
changes. A double click on a cell holding JSON, XML or a picture opens it in
a viewer: JSON and XML laid out (or as stored), coloured and folding, a
picture as itself with its size; View Value (Shift+Enter, or the cell's
menu) opens any value. Binary, LOB and XML values are not read whole with
the results: the grid shows what each is (`<PNG image, 4.8 KB>`, `<binary,
2.0 MB>`, `<text, 7000 characters>`; short ones as themselves, binary as `0x`
and hex), and the cell's … button reads it then, by its row's primary key
where the driver tells the table, else by running again a query that only
reads. The viewer reads up to 32 MB of a picture, 4 million characters of
text and 64 KB of other binary values (shown in hex); Save As streams the
whole value to the file. A
server's menu connects, disconnects, reconnects, clones and unregisters it,
and shows what the server and its driver report (Server Support
Information). Forms and query windows open as
tabs in the work area of the window; File › New Window opens another, with
the same servers. Closing the last window quits the app, except on macOS,
where the app keeps running: its Dock icon or File › New Window opens a
window again. The tabs sit at the top, bottom, left
or right (Settings › General › Appearance, with the theme: follow the system,
light or dark) and drag to reorder. Closing one with
unsaved input asks first. Query Analyzer as opens a query window logged in as
another user. F5 or Ctrl+E runs the query.
Settings (Ctrl+,; File › Settings, or Water Data Studio › Settings on
macOS) are saved to `options.json` next to `connections/`.
Keyboard shortcuts come in profiles (Settings › General › Keyboard, or the
top of Help › Keyboard shortcuts): Water Data Studio's own, and those of SQL
Server Management Studio, JetBrains DataGrip, Aqua Data Studio and Visual
Studio Code, each for Windows and Linux and for macOS. A profile gives its
keys to the commands it knows; the others keep Water Data Studio's unless the
profile uses those keys, and keys the system keeps (macOS's ⌘Q and ⌘H,
Linux's Ctrl+Alt+F1…F12) go only to the commands they belong to. Help ›
Keyboard shortcuts lists every command; a double click changes its keys,
pressed in a box that takes them before any command does, with a warning
when other commands or the desktop use them. The changes are kept per
profile, and Reset drops them. The keys are written as GPUI binds them in
`menus.rs` (Water Data Studio's) and `keymap.rs` (the other profiles).
Icons are [Tabler](https://tabler.io/icons) (MIT) and, where Tabler has none,
[Material Design Icons](https://pictogrammers.com/library/mdi/) (Apache-2.0),
bundled in `crates/wds-app/assets/icons` with their licenses. Toolbar icons are
18 px on every platform. The binary is `target/debug/waterdatastudio`; run outside Cargo,
it needs `WDS_DRIVERS_DIR` or a `drivers` folder next to it. On macOS
`cargo run` starts it from `target/debug/Water Data Studio.app`
(`packaging/macos/run.sh`), as the Dock names a bare executable after its file.

The app looks like the desktop it runs on, as Spark Commander does: both
take GPUI Kit, patched, and the desktop's look from
[gpui-helper](https://github.com/remoxio/gpui-helper), pinned to one commit
in `Cargo.toml` (its README lists the patches). Light or dark mode (switching
live, unless Settings picks one), the desktop's fonts and colours, and its
controls: KDE's Breeze, GNOME's libadwaita, Windows 11's, macOS's. On Linux,
`desktop-look-qt`, `-gtk` and `-adw` are built beside the app where Qt 6's,
GTK 3's or libadwaita's development files are there; through them the
desktop's own style draws buttons and check boxes, and the packages ship them.
To work on gpui-helper at the same time, an uncommitted `.cargo/local.toml`
points at a checkout beside this one (gpui-helper's README shows it); take it
away before committing `Cargo.lock`.

Linux build dependencies (Fedora names):
`fontconfig-devel freetype-devel libxkbcommon-devel libxkbcommon-x11-devel
wayland-devel libxcb-devel vulkan-loader-devel libzstd-devel`; optionally
`qt6-qtbase-devel gtk3-devel libadwaita-devel` for the helpers.

## Tests

```sh
cargo test --workspace   # end-to-end through the JVM with the SQLite driver; needs a JRE

# every database server in the test VM (see testenv/README.md)
cargo test -p wds-jdbc --test servers -- --ignored --nocapture
cargo test -p wds-jdbc --test samples -- --ignored   # the waterdata samples (testenv/load-samples.sh)
cargo test -p wds-catalog --test postgres -- --ignored --nocapture   # the PostgreSQL tree, scripts, forms
cargo test -p wds-catalog --test mssql -- --ignored --nocapture      # the same for SQL Server
cargo test -p wds-catalog --test mysql -- --ignored --nocapture      # MySQL and MariaDB
cargo test -p wds-catalog --test oracle -- --ignored --nocapture     # Oracle
cargo test -p wds-catalog --test debugger -- --ignored --nocapture   # the debugger on each server
cargo test -p wds-catalog --test sqlite -- --ignored --nocapture     # SQLite, on a copy of testenv/sqlite/waterdata.db
```

`testenv/` creates a libvirt VM running PostgreSQL, MySQL, MariaDB, SQL Server,
Oracle, Db2, Informix, SAP ASE (Sybase), Derby, Hive, Cassandra and MongoDB.

CI (`.github/workflows/ci.yml`) checks formatting, lints and the tests that
need no server on every push and pull request. Every server's tests run on
the test VM itself, a self-hosted runner labelled `wds-testenv` that
`testenv/runner/setup.sh` sets up: Actions › CI › Run workflow, with "Also
run the database server tests" ticked. The VM must be running.

## Packaging and releases

`packaging/package.sh` builds the installers for the platform it runs on into
`target/dist`, each with the app, `wds`, a trimmed Java runtime
(`packaging/runtime.sh`, about 70 MB instead of a whole JDK) and the drivers
`drivers/fetch.sh` downloads:

| Platform | Installer |
|---|---|
| Windows | `WaterDataStudioUserSetup-x64-<version>.exe` (Inno Setup): per user, no admin rights; optional desktop icon and PATH entry |
| macOS | `WaterDataStudio-darwin-arm64-<version>.zip` with `Water Data Studio.app` |
| Linux | `.deb`, `.rpm` (the app in `/usr/share/waterdatastudio`, `waterdatastudio` and `wds` in `/usr/bin`) and `.tar.gz` |

`runtime.sh` fails when a driver needs a Java module its list lacks: add it
there after adding a driver. jConnect is never packaged; SAP does not allow it.

`.github/workflows/release.yml` runs this on GitHub's Linux, Windows and macOS
runners. Pushing a tag `v<version>` (the version in `Cargo.toml`) publishes the
installers as a release of this repository. Run by hand, the workflow only
builds, and the installers are the run's artifacts.

## License

Water Data Studio is free software: you can redistribute it and/or modify it
under the terms of the [GNU General Public License](LICENSE), version 3 or
(at your option) any later version.

The libraries and drivers that come with it keep their own licenses: Help ›
About lists them. GPUI Kit, patched in gpui-helper, is under the Apache License
2.0; gpui-helper's own crates are under MIT or Apache-2.0.
