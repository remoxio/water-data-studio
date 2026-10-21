-- Test users for Query Analyzer as: the same names, passwords (the name and
-- "_2026") and rights on every server (see testenv/README.md). Runs after
-- waterdata.sql; again on its own, it sets them anew.

do $$
declare
    name text;
begin
    foreach name in array array['wds_reader', 'wds_writer', 'wds_developer', 'wds_executor',
                                'wds_stations', 'wds_noaccess', 'wds_dba'] loop
        if exists (select from pg_roles where rolname = name) then
            execute format('alter role %I login password %L', name, name || '_2026');
        else
            execute format('create role %I login password %L', name, name || '_2026');
        end if;
    end loop;
end $$;
alter role wds_dba createdb createrole;
grant pg_monitor to wds_dba;

\connect waterdata

grant usage on schema hydro
    to wds_reader, wds_writer, wds_developer, wds_executor, wds_stations;

-- Reads every table and view.
grant select on all tables in schema hydro to wds_reader;

-- Reads and changes rows; no DDL.
grant select, insert, update, delete on all tables in schema hydro to wds_writer;
grant usage, select on all sequences in schema hydro to wds_writer;

-- Rows, and objects of its own in hydro: PostgreSQL lets only an owner alter
-- or drop, so the sample's own objects stay as they are.
grant select, insert, update, delete, references, trigger on all tables in schema hydro
    to wds_developer;
grant usage, select on all sequences in schema hydro to wds_developer;
grant execute on all routines in schema hydro to wds_developer;
grant create on schema hydro to wds_developer;

-- Runs the procedures and functions, and reads no table itself.
grant execute on all routines in schema hydro to wds_executor;

-- Two tables, and three columns of the readings.
grant select on hydro.stations, hydro.rivers to wds_stations;
grant select (station_id, measured_at, level) on hydro.measurements to wds_stations;

-- wds_noaccess logs in and is granted nothing.

-- Everything on the database, which it may grant on.
grant all on database waterdata to wds_dba with grant option;
grant all on schema hydro to wds_dba with grant option;
grant all on all tables in schema hydro to wds_dba with grant option;
grant all on all sequences in schema hydro to wds_dba with grant option;
grant all on all routines in schema hydro to wds_dba with grant option;
