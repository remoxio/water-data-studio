-- waterdata2: a copy of waterdata that drifted, for comparing databases and
-- the scripts that bring one in line with the other. Run after waterdata.sql:
--
--   psql -U postgres -v ON_ERROR_STOP=1 -f waterdata2.sql
--
-- Only in waterdata:   table maintenance_windows; column measurements.water_temp_c;
--                      check on rivers.length_km; index stations_name;
--                      procedure acknowledge_alerts; trigger station_audit
-- Only in waterdata2:  table sensors; columns stations.elevation_m, alerts.note;
--                      index alerts_raised_at
-- Different:           rivers.name and stations.name text -> varchar(60);
--                      rivers.length_km numeric(6,1) -> (7,2);
--                      measurements.flow_m3s numeric(9,2) -> (10,3);
--                      stations.installed_on nullable; stations.status default;
--                      alerts' station foreign key no longer cascades;
--                      view open_alerts adds the river; function cm_to_m rounds;
--                      the comment on measurements
-- Data:                river Sajó and station SA001 added; ZA001 removed;
--                      DU001 renamed, TI001's levels raised; the last day of
--                      readings missing; DU002's levels on one day 5 cm higher;
--                      Tisza alerts acknowledged; DR001's alerts gone;
--                      station_audit empty

-- A template has no other sessions.
\o /dev/null
select pg_terminate_backend(pid) from pg_stat_activity
where datname = 'waterdata' and pid <> pg_backend_pid();
\o
drop database if exists waterdata2 with (force);
create database waterdata2 template waterdata;
alter database waterdata2 set search_path = hydro, public;
grant connect on database waterdata2 to hydro_readers;

\connect waterdata2
set search_path = hydro, public;

-- Data ------------------------------------------------------------------------

insert into rivers (name, length_km, countries) values ('Sajó', 125, '{SK,HU}');
insert into stations
    (code, name, river_id, location, status, warning_level_cm, alarm_level_cm, installed_on)
select 'SA001', 'Miskolc', river_id, row(48.1035, 20.7784)::geo_point, 'active', 300, 400, '1992-04-01'
from rivers where name = 'Sajó';
update stations set name = 'Budapest-Vigadó tér' where code = 'DU001';
update stations set warning_level_cm = 720, alarm_level_cm = 820 where code = 'TI001';
delete from stations where code = 'ZA001';

delete from measurements
where measured_at >= (select max(measured_at) from measurements) - interval '1 day';
update measurements set level = level + 5
where station_id = (select station_id from stations where code = 'DU002')
  and measured_at::date = (select min(measured_at)::date + 30 from measurements);

update alerts set acknowledged = true
where station_id in (select station_id from stations where code like 'TI%');
delete from alerts where station_id = (select station_id from stations where code = 'DR001');
delete from station_audit;

-- Schema ----------------------------------------------------------------------

drop table maintenance_windows;

create table sensors (
    sensor_id integer generated always as identity primary key,
    station_id integer not null references stations on delete cascade,
    kind varchar(20) not null check (kind in ('level', 'flow', 'temperature', 'rain')),
    serial_no varchar(40) not null unique,
    installed_on date
);
comment on table sensors is 'Instruments at the stations';
insert into sensors (station_id, kind, serial_no, installed_on)
select station_id, k.kind, code || '-' || upper(left(k.kind, 1)), installed_on
from stations cross join (values ('level'), ('flow')) as k (kind)
where status = 'active';

alter table measurements drop column water_temp_c;
alter table stations add column elevation_m numeric(6, 1);
alter table alerts add column note varchar(200);

-- The views on the columns that change type go and come back.
drop view latest_levels;
drop view open_alerts;
drop materialized view daily_summary;
alter table rivers alter column name type varchar(60);
alter table stations alter column name type varchar(60);
alter table rivers alter column length_km type numeric(7, 2);
alter table measurements alter column flow_m3s type numeric(10, 3);

create view latest_levels as
select distinct on (s.station_id)
    s.code,
    s.name as station,
    r.name as river,
    m.measured_at,
    m.level,
    m.flow_m3s,
    level_status(s.station_id, m.level) as status
from stations s
join rivers r using (river_id)
join measurements m using (station_id)
order by s.station_id, m.measured_at desc;

create view open_alerts as
select a.alert_no, s.code, s.name as station, r.name as river, a.raised_at, a.level, a.water_level
from alerts a
join stations s using (station_id)
join rivers r using (river_id)
where not a.acknowledged;

create materialized view daily_summary as
select
    station_id,
    measured_at::date as day,
    min(level) as min_level,
    max(level) as max_level,
    round(avg(level), 1) as avg_level,
    round(avg(flow_m3s), 2) as avg_flow_m3s,
    count(*) as readings
from measurements
group by station_id, measured_at::date;
create unique index daily_summary_key on daily_summary (station_id, day);
grant select on latest_levels, open_alerts, daily_summary, sensors to hydro_readers;

alter table stations alter column installed_on drop not null;
alter table stations alter column status set default 'maintenance';
alter table rivers drop constraint rivers_length_km_check;
alter table alerts drop constraint alerts_station_id_fkey,
    add constraint alerts_station_id_fkey foreign key (station_id) references stations;

drop index stations_name;
create index alerts_raised_at on alerts (raised_at);

create or replace function cm_to_m(cm numeric)
returns numeric
language sql immutable strict
as $$ select round(cm / 100, 2) $$;

drop procedure acknowledge_alerts(text);
drop trigger station_audit on stations;

comment on table measurements is 'Hourly readings, the last day not loaded yet';

analyze;
