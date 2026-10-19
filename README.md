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
  executable, `JAVA_HOME`, `java` on `PATH`. Java 21 or newer: the current Hive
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
| `crates/wds-cli` | `wds` binary, a command-line harness for the library |
| `crates/wds-catalog` | The server tree's nodes and the catalog queries that list them (PostgreSQL first); UI-free |
| `crates/wds-desktop` | Reads the desktop's fonts, accent colour and palette (KDE, GNOME, Windows, macOS); UI-free |
| `crates/wds-app` | `waterdatastudio`, the desktop app ([GPUI Kit](https://github.com/longbridge/gpui-kit)) |

## Running

The drivers directory comes from `--drivers-dir`, then `WDS_DRIVERS_DIR`, then
`./drivers` next to the executable. In development `.cargo/config.toml`
points `WDS_DRIVERS_DIR` at the project's `drivers/`, which you fill once with:

```sh
drivers/fetch.sh
```

It downloads each driver's current release from its vendor's official channel
(Maven Central, GitHub releases, AWS) and checks the pinned SHA-256 sums. SAP
jConnect (Sybase ASE), Embarcadero InterClient (InterBase) and the ParAccel
driver have no public download: set `SYBASE`, `INTERBASE` or `PARACCEL` to the
vendor's installation and the script copies the jar from there. Every database
is reached through a JDBC jar.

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

## Desktop app

```sh
cargo run -p wds-app
```

The window follows Aqua Data Studio's layout: its menu bar, the Servers /
Files / Projects tabs on the left, and the Register Server dialog (Server ›
Register Server…, or Insert). Registered servers are saved to
`~/.config/waterdatastudio/servers.json` (override with `WDS_CONFIG_DIR`);
"Remember Password" keeps the password in the system keychain, never in that
file.

In the server tree, right-click selects a node and opens its menu (a schema,
a folder of objects, an object). F5 refreshes the selected node while the tree
has focus. Ctrl and Shift click select several nodes; dragging them into a
query window drops their names, comma separated, where they are dropped.
On PostgreSQL, query windows complete the server's keywords, schemas, their
objects after `schema.`, and columns after a table or its alias and `.`
(Query › Auto Complete, Ctrl+Space); the lists are read as needed and kept
until Query › Refresh Auto Schema. A schema's menu creates, drops and shows schemas, and writes their
CREATE and DROP scripts into a query window. A table's menu writes its
SELECT, INSERT, UPDATE and DELETE templates, CREATE (Full adds storage,
comments, indexes, triggers and grants), DROP, GRANT and REVOKE, following
File › Options › Scripting; Table Properties shows the Alter Table form read
only. An index's menu (under its schema, its table or a table's Referenced
By) creates, alters (name, tablespace, comment), drops and shows indexes, and
writes their CREATE, CREATE (Full) and DROP scripts. Tables, views and other
objects listed as a table's dependencies expand and have their own menus. A
server's menu connects, disconnects, reconnects, clones and unregisters it,
and shows what the server and its driver report (Server Support
Information). Forms and query windows open as
tabs in the work area; closing one with unsaved input asks first.
File › Options (Ctrl+,) is saved to `options.json` next to `servers.json`.
Icons are [Tabler](https://tabler.io/icons) (MIT) and, where Tabler has none,
[Material Design Icons](https://pictogrammers.com/library/mdi/) (Apache-2.0),
bundled in `crates/wds-app/assets/icons` with their licenses. Toolbar icons are
18 px on every platform. The binary is `target/debug/waterdatastudio`; run outside Cargo,
it needs `WDS_DRIVERS_DIR` or a `drivers` folder next to it.

The app follows the operating system's look: light or dark mode (switching
live), the desktop's UI and fixed-width fonts at their sizes, its accent
colour, and its palette: KDE's own colour scheme, or Adwaita-, Windows 11- or
macOS-like colours elsewhere. `cargo run -p wds-desktop --example detect`
prints what the desktop publishes.

Linux build dependencies (Fedora names):
`fontconfig-devel freetype-devel libxkbcommon-devel libxkbcommon-x11-devel
wayland-devel libxcb-devel vulkan-loader-devel libzstd-devel`.

## Tests

```sh
cargo test   # end-to-end through the JVM with the SQLite driver; needs a JRE

# every database server in the test VM (see testenv/README.md)
cargo test -p wds-jdbc --test servers -- --ignored --nocapture
cargo test -p wds-jdbc --test samples -- --ignored   # the waterdata samples (testenv/load-samples.sh)
cargo test -p wds-catalog --test postgres -- --ignored --nocapture   # the PostgreSQL tree
```

`testenv/` creates a libvirt VM running PostgreSQL, MySQL, MariaDB, SQL Server,
Oracle, Db2, Informix, SAP ASE (Sybase), Derby, Hive, Cassandra and MongoDB.
