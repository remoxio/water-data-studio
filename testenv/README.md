# Database test environment

A libvirt VM (`wds-dbtest`, Ubuntu 24.04, 8 vCPU, 32 GB RAM, 200 GB thin disk)
that runs every database server Water Data Studio can be tested against
locally, as Docker containers.

| | |
|---|---|
| Address | `192.168.122.60` (fixed DHCP lease on libvirt's `default` network) |
| SSH | `ssh wds@192.168.122.60` (your `~/.ssh/id_ed25519.pub`) |
| Password for every server | `Wds_Test_2026` (from `.env`), unless noted below |

The passwords here and in the tests are fixtures of this VM, which only its
host reaches through libvirt's NAT network: never use them anywhere else.

## Usage

```sh
testenv/vm/create-vm.sh        # once: create the VM (no-op if it exists)
testenv/deploy.sh              # copy this folder to the VM, start everything
testenv/deploy.sh oracle db2   # or start a subset

# smoke-test every server through the real JDBC drivers
cargo test -p wds-jdbc --test servers -- --ignored --nocapture

# start/stop the VM
virsh -c qemu:///system start wds-dbtest
virsh -c qemu:///system shutdown wds-dbtest
```

First start is slow: Oracle and Informix take a few minutes to create their
databases, Db2 up to ~10 minutes. `ssh wds@192.168.122.60 'cd testenv && docker compose ps'`
shows progress; `docker compose logs -f db2` shows details.

## CI runner

`testenv/runner/setup.sh` makes the VM a self-hosted GitHub Actions runner
labelled `wds-testenv`, for CI's `servers` job (Actions › CI › Run workflow,
"Also run the database server tests"). It runs from the host with `gh` logged
in, and installs on the VM:

- Rust and the build libraries;
- OpenJDK 21;
- the backup tests' client tools: `pg_dump` 18, MariaDB's client, and MySQL's
  in `/opt`;
- jConnect, copied out of the ASE container;
- the runner itself, as a service of the user `runner`, who has neither sudo
  nor Docker.

Re-running it updates the tools and keeps the registration. Building the
workspace next to the servers needs at least 20 GB of RAM; at 8 GB the
build crowds them out.

## Servers

| Database | Image | Port | JDBC URL (host = 192.168.122.60) | User | Driver jar | Status |
|---|---|---|---|---|---|---|
| PostgreSQL 18 | `postgres:18` with pldebugger | 5432 | `jdbc:postgresql://host:5432/postgres` | `postgres` | postgresql.jar | ✅ |
| MySQL 8.4 | `mysql:8.4` | 3306 | `jdbc:mysql://host:3306/wds` | `root` | mysql-connector-j.jar | ✅ |
| MariaDB 11.8 | `mariadb:11.8` | 3307 | `jdbc:mariadb://host:3307/wds` | `root` | mariadb-java-client.jar | ✅ |
| SQL Server 2022 | `mcr.microsoft.com/mssql/server:2022-latest` | 1433 | `jdbc:sqlserver://host:1433;encrypt=true;trustServerCertificate=true` | `sa` | mssql-jdbc.jar, jtds.jar | ✅ |
| Oracle AI Database 26ai Free (23.26) | `gvenzl/oracle-free:23-slim` | 1521 | `jdbc:oracle:thin:@//host:1521/FREEPDB1` | `wds` (`system` too) | ojdbc17.jar | ✅ |
| IBM Db2 12.1 | `icr.io/db2_community/db2` | 50000 | `jdbc:db2://host:50000/WDS` | `db2inst1` | db2-jcc.jar | ✅ |
| IBM Informix 14.10 | `ibmcom/informix-developer-database:14.10.FC7W1DE` | 9088 | `jdbc:informix-sqli://host:9088/sysmaster:INFORMIXSERVER=informix` | `informix` / `in4mix` | informix-jdbc.jar | ✅ |
| SAP ASE (Sybase) 16 | `datagrip/sybase:16.0` | 5000 | `jdbc:sybase:Tds:host:5000/master` | `sa` / `myPassword` | jconn4.jar (from the ASE install), jtds.jar | ✅ |
| Apache Derby 10.17 | built from `derby/` | 1527 | `jdbc:derby://host:1527/wds;create=true` | any | derbyclient.jar | ✅ |
| Apache Hive 4.0 | `apache/hive:4.0.1` | 10000 | `jdbc:hive2://host:10000/default` | `hive`, no password | hive-jdbc-standalone.jar | ✅ |
| Apache Cassandra 5.0 | `cassandra:5.0` | 9042 | `jdbc:cassandra://host:9042/system?localdatacenter=datacenter1` | none | cassandra-jdbc.jar | ✅ |
| MongoDB Enterprise 8.0 | `mongodb/mongodb-enterprise-server:8.0-ubi9-slim` | 27018 | `jdbc:mongodb://host:27018/wds?authSource=admin` | `wds` | mongodb-jdbc.jar | ✅ SQL over the `wds` database |
| MongoDB Community 8.0 | `mongo:8.0` | 27017 | `jdbc:mongodb://host:27017/wds?authSource=admin` | `wds` | mongodb-jdbc.jar | refused by the driver, see below |
| SQLite | embedded | | `jdbc:sqlite:/path/file.db` | | sqlite-jdbc.jar | ✅ (`tests/sqlite.rs`) |

## Sample databases

Every server has a `waterdata` sample: river gauging on Hungarian rivers
(8 rivers, 16 stations, 32,175 generated hourly measurements with a flood
wave, the alerts they raise, and in `station_photos` pictures of 12 stations'
staff gauges as PNG in a binary column, drawn by `photos/make.py`) and at least one object of every type the
engine supports in its container. Each script's header lists its object
types. Loading drops and re-creates the sample:

```sh
testenv/load-samples.sh             # every server, about 4 minutes
testenv/load-samples.sh oracle db2  # some
cargo test -p wds-jdbc --test samples -- --ignored   # check them through JDBC
```

| Server | Sample | Users | Script |
|---|---|---|---|
| PostgreSQL | database `waterdata`, schema `hydro` | postgres, analyst | postgres/waterdata.sql |
| MySQL | database `waterdata` | root, analyst | mysql/waterdata.sql |
| MariaDB | database `waterdata` | root, analyst | mariadb/waterdata.sql |
| SQL Server | database `waterdata`, schema `hydro` | sa, waterdata_analyst | mssql/waterdata.sql |
| SAP ASE | database `waterdata`, owner `hydro` | sa, hydro, analyst | sybase/waterdata.sql |
| Oracle | schema `HYDRO` in FREEPDB1 | hydro, wds (reads it) | oracle/waterdata.sql |
| Db2 | schema `HYDRO` in database WDS | db2inst1 | db2/waterdata.sql |
| Informix | database `waterdata` | informix | informix/waterdata.sql |
| Derby | database `waterdata`, schema `HYDRO` | wds | derby/waterdata.sql |
| Hive | database `waterdata` | hive | hive/waterdata.hql |
| Cassandra | keyspace `waterdata` | | cassandra/schema.cql, generate.py |
| MongoDB | database `waterdata` on both servers | wds, analyst | mongo/waterdata.js |
| SQLite | file `testenv/sqlite/waterdata.db`, built on the host | | sqlite/waterdata.sql |

Passwords are `Wds_Test_2026`, except the image accounts above (ASE `sa`,
Informix `informix`).

- Some samples also create server-level objects: SQL Server a login, server
  role, server DDL trigger, linked server, audit and Agent job; Db2 roles,
  table spaces, a buffer pool and workloads (`HYDRO_JDBC` applies to every
  JDBC connection to WDS); Oracle a tablespace, profile, roles and audit
  policy; MySQL a tablespace, users and roles.
- Hive and ASE keep their data inside the container: recreating the
  container drops the sample.
- Informix uses Latin-1, which has no "ő": the Győr station is "Árpás" there.
- `compose.yaml` enables Cassandra's materialized views, user functions and
  SASI indexes, Hive's ACID transactions, and the MongoDB SQL schema of
  `waterdata` (`docker compose run --rm mongo-schema` after changes).

### waterdata2, for comparing

PostgreSQL, SQL Server, MySQL and MariaDB also get `waterdata2`: a copy of
`waterdata` (PostgreSQL's template, SQL Server's backup and restore, the
MySQL and MariaDB dumps) that `<server>/waterdata2.sql` then changes, for
testing database compare and the scripts that synchronize. Loading the
sample re-creates it. The script's header lists every difference; on every
server they are:

- **Only in waterdata:** table `maintenance_windows`, column
  `measurements.water_temp_c`, the check on `rivers.length_km`, index
  `stations_name`, procedure `acknowledge_alerts`, the station audit
  trigger(s).
- **Only in waterdata2:** table `sensors`, columns `stations.elevation_m` and
  `alerts.note`, index `alerts_raised_at`.
- **Different:** the length of `rivers.name` and `stations.name`, the
  precision and scale of `rivers.length_km` and `measurements.flow_m3s`,
  `stations.installed_on` nullable, the default of `stations.status`, the
  alerts' foreign key no longer cascading, view `open_alerts` with the river,
  function `cm_to_m` rounding, the comment on `measurements`.
- **Data:** river Sajó and station SA001 added, ZA001 removed, DU001 renamed,
  TI001's levels raised, the last day of readings missing, one day of DU002
  5 cm higher, the Tisza alerts acknowledged, DR001's alerts gone,
  `station_audit` empty.

### Test users

For Query Analyzer as and the forms with limited rights, PostgreSQL, SQL
Server, MySQL and MariaDB have the same seven users, each with its name and
`_2026` as password (`wds_reader_2026`), with these rights in `waterdata`
(schema `hydro`).
`<server>/users.sql` makes them (MariaDB runs MySQL's), and loading the
sample runs it again.

| User | Can |
|---|---|
| `wds_reader` | read every table and view |
| `wds_writer` | read and change rows; no DDL |
| `wds_developer` | read and change rows, run routines, create, alter and drop objects (PostgreSQL: only its own; the sample's belong to `postgres`) |
| `wds_executor` | run the procedures and functions; read no table itself |
| `wds_stations` | read `stations` and `rivers`, and `station_id`, `measured_at`, `level` of `measurements` |
| `wds_noaccess` | log in; nothing in `waterdata` (SQL Server: no user there, starts in `master`) |
| `wds_dba` | everything in `waterdata`, with grant option; PostgreSQL CREATEDB, CREATEROLE and `pg_monitor`, SQL Server `db_owner`, `dbcreator` and VIEW SERVER STATE, MySQL and MariaDB CREATE USER, PROCESS and SHOW DATABASES |

## Not testable in the VM

- **MongoDB Community**: MongoDB's official JDBC driver works only with
  Atlas and Enterprise servers and refuses Community ones ("Community edition
  detected"). On Enterprise it needs a SQL schema in `__sql_schemas`, made
  by MongoDB's SQL Schema Builder: the `mongo-schema` service does that for
  the `wds` database (`docker compose run --rm mongo-schema` after changing
  collections). `mongo/init.js` seeds both servers with sample data.
- **Postponed databases** (InterBase, Db2 for IBM i, Amazon Redshift,
  Snowflake, Amazon Athena, VoltDB): no local server; see the main README.
- **Apache Cloudberry**: supported through the PostgreSQL driver, not in the
  VM yet.
- **Vertica, Teradata, Netezza, SAP HANA/IQ/SQL Anywhere, Impala, Phoenix**:
  not supported yet. Vertica, SAP HANA Express, Impala and Phoenix have
  container images if we decide to support them.
