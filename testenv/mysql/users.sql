-- Test users for Query Analyzer as: the same names, passwords (the name and
-- "_2026") and rights on every server (see testenv/README.md). MariaDB runs
-- this one too. Runs after waterdata.sql; again on its own, it sets them anew.

drop user if exists wds_reader, wds_writer, wds_developer, wds_executor, wds_stations,
    wds_noaccess, wds_dba;
create user wds_reader identified by 'wds_reader_2026';
create user wds_writer identified by 'wds_writer_2026';
create user wds_developer identified by 'wds_developer_2026';
create user wds_executor identified by 'wds_executor_2026';
create user wds_stations identified by 'wds_stations_2026';
create user wds_noaccess identified by 'wds_noaccess_2026';
create user wds_dba identified by 'wds_dba_2026';

-- Reads every table and view.
grant select, show view on waterdata.* to wds_reader;

-- Reads and changes rows; no DDL.
grant select, insert, update, delete, show view on waterdata.* to wds_writer;

-- Rows, and creates, alters and drops objects.
grant select, insert, update, delete, create, alter, drop, index, references, create view,
    show view, create routine, alter routine, execute, trigger, event,
    create temporary tables, lock tables on waterdata.* to wds_developer;

-- Runs the procedures and functions, and reads no table itself.
grant execute on waterdata.* to wds_executor;

-- Two tables, and three columns of the readings.
grant select on waterdata.stations to wds_stations;
grant select on waterdata.rivers to wds_stations;
grant select (station_id, measured_at, level) on waterdata.measurements to wds_stations;

-- wds_noaccess logs in and is granted nothing.

-- Everything on the database, which it may grant on; sees the sessions and
-- makes users.
grant all privileges on waterdata.* to wds_dba with grant option;
grant create user, process, show databases on *.* to wds_dba;
