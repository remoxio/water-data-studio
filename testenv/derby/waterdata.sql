-- Water Data Studio sample for Apache Derby: river gauging on Hungarian rivers
-- in schema HYDRO of database `waterdata`, owned by user WDS. Run by
-- load-sample.sh, which deletes the previous database first.
--
-- Object types: schema; tables (identity and generated columns, BOOLEAN,
-- user-defined type column); views; indexes (unique and non-unique);
-- constraints (PK, FK with ON DELETE CASCADE, unique, check); triggers
-- (AFTER row and statement with transition table, BEFORE with WHEN);
-- sequence; synonym; user-defined type (java.util.UUID); functions backed by
-- JDK static methods and by Derby's ForeignTableVTI (scalar and table
-- function); procedures backed by static methods (JDK and Derby); roles with
-- grants (SQL authorization is switched on for this database only).

connect 'jdbc:derby://localhost:1527/waterdata;create=true;user=wds' as setup;
call syscs_util.syscs_set_database_property('derby.database.sqlAuthorization', 'true');
disconnect setup;
-- SQL authorization takes effect when the database boots again. The shutdown
-- reports ERROR 08006, which load-sample.sh expects.
connect 'jdbc:derby://localhost:1527/waterdata;user=wds;shutdown=true';
connect 'jdbc:derby://localhost:1527/waterdata;user=wds' as main;

create schema hydro;
set schema hydro;

-- Types and functions ---------------------------------------------------------

create type hydro.uuid external name 'java.util.UUID' language java;

create function hydro.power(x double, y double) returns double
    language java parameter style java no sql deterministic
    external name 'java.lang.Math.pow';

create function hydro.least(x double, y double) returns double
    language java parameter style java no sql deterministic
    external name 'java.lang.Math.min';

create function hydro.greatest(x double, y double) returns double
    language java parameter style java no sql deterministic
    external name 'java.lang.Math.max';

create function hydro.round_half_up(x double) returns bigint
    language java parameter style java no sql deterministic
    external name 'java.lang.Math.round';

create function hydro.to_uuid(text varchar(36)) returns hydro.uuid
    language java parameter style java no sql deterministic
    external name 'java.util.UUID.fromString';

-- Fails with the text as the message: used to reject a statement from a trigger.
create function hydro.parse_int(text varchar(200)) returns integer
    language java parameter style java no sql deterministic
    external name 'java.lang.Integer.parseInt';

create function hydro.read_rivers(schema_name varchar(128), table_name varchar(128), url varchar(200))
    returns table (river_id integer, name varchar(40), length_km decimal(6, 1), countries varchar(60))
    language java parameter style derby_jdbc_result_set reads sql data
    external name 'org.apache.derby.vti.ForeignTableVTI.readForeignTable';

create function hydro.foreign_connections() returns integer
    language java parameter style java no sql
    external name 'org.apache.derby.vti.ForeignTableVTI.countConnections';

-- READ_RIVERS keeps its connection in the server; it is stale once this
-- database has been shut down, as load-sample.sh does.
create procedure hydro.drop_foreign_connection(url varchar(200))
    language java parameter style java no sql
    external name 'org.apache.derby.vti.ForeignTableVTI.dropConnection';
call hydro.drop_foreign_connection('jdbc:derby:waterdata;user=wds');

create procedure hydro.pause(milliseconds bigint)
    language java parameter style java no sql
    external name 'java.lang.Thread.sleep';

create procedure hydro.compress_table(schema_name varchar(128), table_name varchar(128), sequential smallint)
    language java parameter style java modifies sql data
    external name 'org.apache.derby.catalog.SystemProcedures.SYSCS_COMPRESS_TABLE';

-- Tables, sequences and constraints -------------------------------------------

create table hydro.rivers (
    river_id integer not null generated always as identity,
    name varchar(40) not null,
    length_km decimal(6, 1) not null,
    length_mi decimal(6, 1) generated always as (cast(length_km * 0.621371 as decimal(6, 1))),
    countries varchar(60) not null,
    constraint rivers_pk primary key (river_id),
    constraint rivers_name_uq unique (name),
    constraint rivers_length_ck check (length_km > 0)
);

create table hydro.stations (
    station_id integer not null generated always as identity,
    code char(5) not null,
    name varchar(40) not null,
    river_id integer not null,
    lat double not null,
    lon double not null,
    status varchar(11) not null default 'active',
    warning_level_cm decimal(7, 1) not null,
    alarm_level_cm decimal(7, 1) not null,
    installed_on date not null,
    constraint stations_pk primary key (station_id),
    constraint stations_code_uq unique (code),
    constraint stations_river_fk foreign key (river_id) references hydro.rivers,
    constraint station_code_format check (upper(code) = code and substr(code, 3, 3) between '000' and '999'),
    constraint station_status_ck check (status in ('active', 'maintenance', 'retired')),
    constraint alarm_above_warning check (alarm_level_cm > warning_level_cm)
);

create table hydro.measurements (
    measurement_id bigint not null generated always as identity,
    station_id integer not null,
    measured_at timestamp not null,
    level decimal(7, 1) not null,
    flow_m3s decimal(9, 2),
    water_temp_c decimal(4, 1),
    constraint measurements_pk primary key (measurement_id),
    constraint measurements_station_fk foreign key (station_id) references hydro.stations on delete cascade,
    constraint one_reading_per_hour unique (station_id, measured_at),
    constraint level_range check (level between -500 and 2000),
    constraint flow_not_negative check (flow_m3s >= 0)
);

create sequence hydro.alert_number_seq as integer start with 1000;

create table hydro.alerts (
    alert_no integer not null,
    station_id integer not null,
    raised_at timestamp not null,
    level varchar(6) not null,
    water_level decimal(7, 1) not null,
    acknowledged boolean not null default false,
    constraint alerts_pk primary key (alert_no),
    constraint alerts_station_fk foreign key (station_id) references hydro.stations on delete cascade,
    constraint alert_level_ck check (level in ('green', 'yellow', 'orange', 'red'))
);

create table hydro.maintenance_windows (
    window_id integer not null generated always as identity,
    station_id integer not null,
    starts_at timestamp not null,
    ends_at timestamp not null,
    note varchar(200),
    constraint maintenance_windows_pk primary key (window_id),
    constraint maintenance_station_fk foreign key (station_id) references hydro.stations,
    constraint maintenance_start_uq unique (station_id, starts_at),
    constraint maintenance_period_ck check (ends_at > starts_at)
);

create table hydro.station_audit (
    audit_id bigint not null generated always as identity,
    station_id integer not null,
    changed_at timestamp not null default current_timestamp,
    changed_by varchar(128) not null default current_user,
    old_row varchar(1000),
    new_row varchar(1000),
    constraint station_audit_pk primary key (audit_id)
);

create table hydro.equipment (
    equipment_id integer not null generated by default as identity,
    equipment_uuid hydro.uuid not null,
    station_id integer not null,
    serial_no varchar(20) not null,
    kind varchar(20) not null,
    constraint equipment_pk primary key (equipment_id),
    constraint equipment_station_fk foreign key (station_id) references hydro.stations,
    constraint equipment_serial_uq unique (serial_no)
);

create synonym hydro.gauges for hydro.stations;

-- Indexes ---------------------------------------------------------------------

create index hydro.measurements_time on hydro.measurements (measured_at);
create index hydro.alerts_open on hydro.alerts (station_id, acknowledged);
create index hydro.stations_name on hydro.stations (name);
create unique index hydro.rivers_name_length on hydro.rivers (name, length_km);

-- Triggers --------------------------------------------------------------------

create trigger hydro.measurement_alert
after insert on hydro.measurements
referencing new table as new_rows
for each statement
insert into hydro.alerts (alert_no, station_id, raised_at, level, water_level)
select next value for hydro.alert_number_seq, n.station_id, n.measured_at,
       case
           when n.level >= s.alarm_level_cm + 50 then 'red'
           when n.level >= s.alarm_level_cm then 'orange'
           else 'yellow'
       end,
       n.level
from new_rows n
join hydro.stations s on s.station_id = n.station_id
where n.level >= s.warning_level_cm;

create trigger hydro.station_audit
after update on hydro.stations
referencing old as o new as n
for each row
insert into hydro.station_audit (station_id, old_row, new_row)
values (
    o.station_id,
    '{"code":"' || o.code || '","name":"' || o.name || '","status":"' || o.status
        || '","warning":' || trim(cast(o.warning_level_cm as char(10)))
        || ',"alarm":' || trim(cast(o.alarm_level_cm as char(10))) || '}',
    '{"code":"' || n.code || '","name":"' || n.name || '","status":"' || n.status
        || '","warning":' || trim(cast(n.warning_level_cm as char(10)))
        || ',"alarm":' || trim(cast(n.alarm_level_cm as char(10))) || '}'
);

-- Retired stations keep their history: deleting one fails.
create trigger hydro.keep_retired_stations
no cascade before delete on hydro.stations
referencing old as o
for each row
when (o.status = 'retired')
values hydro.parse_int('Retired stations keep their history');

-- Views -----------------------------------------------------------------------

create view hydro.latest_levels as
select s.code, s.name as station, r.name as river, m.measured_at, m.level, m.flow_m3s,
       case
           when m.level >= s.alarm_level_cm + 50 then 'red'
           when m.level >= s.alarm_level_cm then 'orange'
           when m.level >= s.warning_level_cm then 'yellow'
           else 'green'
       end as status
from hydro.stations s
join hydro.rivers r on r.river_id = s.river_id
join hydro.measurements m on m.station_id = s.station_id
where m.measured_at = (select max(m2.measured_at) from hydro.measurements m2 where m2.station_id = s.station_id);

create view hydro.open_alerts as
select a.alert_no, s.code, s.name as station, a.raised_at, a.level, a.water_level
from hydro.alerts a
join hydro.stations s on s.station_id = a.station_id
where a.acknowledged = false;

create view hydro.daily_summary as
select station_id,
       date(measured_at) as day,
       min(level) as min_level,
       max(level) as max_level,
       cast(avg(level) as decimal(7, 1)) as avg_level,
       cast(avg(flow_m3s) as decimal(9, 2)) as avg_flow_m3s,
       count(*) as readings
from hydro.measurements
group by station_id, date(measured_at);

create view hydro.station_distances as
select a.code as from_code, b.code as to_code, r.name as river,
       cast(2 * 6371 * asin(sqrt(
           hydro.power(sin(radians(b.lat - a.lat) / 2), 2)
           + cos(radians(a.lat)) * cos(radians(b.lat)) * hydro.power(sin(radians(b.lon - a.lon) / 2), 2)))
           as decimal(7, 1)) as distance_km
from hydro.stations a
join hydro.stations b on b.river_id = a.river_id and b.code > a.code
join hydro.rivers r on r.river_id = a.river_id;

create view hydro.remote_rivers as
select * from table (hydro.read_rivers('HYDRO', 'RIVERS', 'jdbc:derby:waterdata;user=wds')) as r;

-- Data ------------------------------------------------------------------------

insert into hydro.rivers (name, length_km, countries) values
    ('Duna', 2850, 'DE,AT,SK,HU,HR,RS,RO,BG,MD,UA'),
    ('Tisza', 966, 'UA,RO,HU,SK,RS'),
    ('Dráva', 749, 'IT,AT,SI,HR,HU'),
    ('Rába', 311, 'AT,HU'),
    ('Maros', 761, 'RO,HU'),
    ('Szamos', 418, 'RO,HU'),
    ('Körös', 91, 'HU'),
    ('Zagyva', 179, 'HU');

insert into hydro.stations (code, name, river_id, lat, lon, status, warning_level_cm, alarm_level_cm, installed_on) values
    ('DU001', 'Budapest', 1, 47.4979, 19.0402, 'active', 650, 750, '1960-04-01'),
    ('DU002', 'Mohács', 1, 45.9928, 18.6830, 'active', 700, 800, '1965-06-01'),
    ('DU003', 'Esztergom', 1, 47.7928, 18.7400, 'active', 600, 700, '1972-03-15'),
    ('DU004', 'Paks', 1, 46.6230, 18.8570, 'active', 650, 750, '1981-09-01'),
    ('TI001', 'Szeged', 2, 46.2530, 20.1414, 'active', 700, 800, '1958-05-20'),
    ('TI002', 'Szolnok', 2, 47.1621, 20.1825, 'active', 650, 750, '1961-07-01'),
    ('TI003', 'Tokaj', 2, 48.1196, 21.4106, 'active', 600, 700, '1970-10-10'),
    ('TI004', 'Vásárosnamény', 2, 48.1259, 22.3128, 'retired', 550, 650, '1955-01-01'),
    ('DR001', 'Barcs', 3, 45.9600, 17.4580, 'active', 350, 450, '1975-04-01'),
    ('DR002', 'Drávaszabolcs', 3, 45.8040, 18.2080, 'active', 400, 500, '1978-08-01'),
    ('RA001', 'Győr', 4, 47.6875, 17.6504, 'active', 300, 400, '1968-02-01'),
    ('RA002', 'Szentgotthárd', 4, 46.9525, 16.2735, 'active', 250, 350, '1990-05-05'),
    ('MA001', 'Makó', 5, 46.2190, 20.4800, 'active', 400, 500, '1966-03-01'),
    ('SZ001', 'Csenger', 6, 47.8350, 22.6800, 'active', 450, 550, '1973-11-11'),
    ('KO001', 'Gyula', 7, 46.6460, 21.2810, 'active', 500, 600, '1969-07-07'),
    ('ZA001', 'Jásztelek', 8, 47.4840, 20.0010, 'active', 350, 450, '1985-09-09');

-- Hourly readings for 90 days (2161 hours, h = 0 .. 2160 ending at the current
-- hour): a slow swing, a deterministic ripple, and a flood wave peaking about
-- 20 days ago (6 hours apart per station) that crosses the warning and alarm
-- levels, so the alert trigger has work to do. Paks stops reporting 10 days
-- ago, when its maintenance starts; the retired station has no readings.
insert into hydro.measurements (station_id, measured_at, level, flow_m3s, water_temp_c)
select station_id,
       {fn timestampadd(SQL_TSI_HOUR, base_hour + h - 2160, midnight)},
       level,
       cast(cast(hydro.round_half_up(hydro.power(hydro.greatest(level, 0) / 100E0, 1.6E0) * length_km * 10) as decimal(11, 0)) / 100 as decimal(9, 2)),
       cast(cast(hydro.round_half_up((11 + 7 * sin((h / 24E0 + 200) * 2 * pi() / 365) + sin(h * 0.9E0 + station_id)) * 10) as decimal(9, 0)) / 10 as decimal(4, 1))
from (
    select s.station_id, r.length_km, hrs.h,
           hour(current_timestamp) as base_hour,
           timestamp(current_date, time('00:00:00')) as midnight,
           cast(cast(hydro.round_half_up((
                 s.warning_level_cm * 0.55
               + s.warning_level_cm * 0.2 * sin(hrs.h * 2 * pi() / 1080 + s.station_id)
               + s.alarm_level_cm * 0.6 * exp(-hydro.least(hydro.power((hrs.h - 1680 - 6 * s.station_id) / 36E0, 2), 50))
               + 7.5 * sin(hrs.h * 0.7E0 + s.station_id * 1.3E0) * cos(hrs.h * 0.31E0)
           ) * 10) as decimal(9, 0)) / 10 as decimal(7, 1)) as level
    from hydro.stations s
    join hydro.rivers r on r.river_id = s.river_id,
    (select d1.d + 10 * d2.d + 100 * d3.d + 1000 * d4.d as h
     from (values 0, 1, 2, 3, 4, 5, 6, 7, 8, 9) as d1 (d),
          (values 0, 1, 2, 3, 4, 5, 6, 7, 8, 9) as d2 (d),
          (values 0, 1, 2, 3, 4, 5, 6, 7, 8, 9) as d3 (d),
          (values 0, 1, 2) as d4 (d)) as hrs
    where hrs.h <= 2160
      and s.status <> 'retired'
      and not (s.code = 'DU004' and hrs.h > 1920)
) as g
order by station_id, h;

insert into hydro.maintenance_windows (station_id, starts_at, ends_at, note)
select station_id,
       {fn timestampadd(SQL_TSI_DAY, -10, timestamp(current_date, time('00:00:00')))},
       {fn timestampadd(SQL_TSI_DAY, 5, timestamp(current_date, time('00:00:00')))},
       'Sensor replacement'
from hydro.stations where code = 'DU004'
union all
select station_id,
       {fn timestampadd(SQL_TSI_DAY, -60, timestamp(current_date, time('00:00:00')))},
       {fn timestampadd(SQL_TSI_DAY, -58, timestamp(current_date, time('00:00:00')))},
       'Gauge calibration'
from hydro.stations where code = 'TI001';

insert into hydro.equipment (equipment_uuid, station_id, serial_no, kind)
select hydro.to_uuid('5ca1ab1e-0000-4000-8000-' || substr('000000000000' || trim(char(station_id)), length(trim(char(station_id))) + 1, 12)),
       station_id, 'LOG-' || code, 'data logger'
from hydro.stations
union all
select hydro.to_uuid('5ca1ab1e-0000-4000-8000-' || substr('000000000000' || trim(char(100 + station_id)), length(trim(char(100 + station_id))) + 1, 12)),
       station_id, 'RAD-' || code, 'radar level sensor'
from hydro.stations where status <> 'retired';

-- Leaves a row in the audit table through the trigger.
update hydro.stations set status = 'maintenance' where code = 'DU004';

-- Szeged's alerts were handled.
update hydro.alerts set acknowledged = true
where acknowledged = false and station_id = (select station_id from hydro.stations where code = 'TI001');

call syscs_util.syscs_update_statistics('HYDRO', 'MEASUREMENTS', null);
select count(*) as remote_rivers from hydro.remote_rivers;

-- Roles and grants ------------------------------------------------------------

create role hydro_readers;
create role hydro_writers;
grant hydro_readers to hydro_writers;
grant hydro_readers to analyst;

grant select on hydro.rivers to hydro_readers;
grant select on hydro.stations to hydro_readers;
grant select on hydro.measurements to hydro_readers;
grant select on hydro.alerts to hydro_readers;
grant select on hydro.maintenance_windows to hydro_readers;
grant select on hydro.station_audit to hydro_readers;
grant select on hydro.equipment to hydro_readers;
grant insert, update, delete on hydro.measurements to hydro_writers;
grant insert, update, delete on hydro.alerts to hydro_writers;
grant usage on sequence hydro.alert_number_seq to hydro_writers;
grant execute on procedure hydro.compress_table to hydro_writers;

-- Anyone may browse the sample without SET ROLE.
grant select on hydro.rivers to public;
grant select on hydro.stations to public;
grant select on hydro.measurements to public;
grant select on hydro.alerts to public;
grant select on hydro.maintenance_windows to public;
grant select on hydro.station_audit to public;
grant select on hydro.equipment to public;
grant select on hydro.latest_levels to public;
grant select on hydro.open_alerts to public;
grant select on hydro.daily_summary to public;
grant select on hydro.station_distances to public;
grant select on hydro.remote_rivers to public;
grant usage on type hydro.uuid to public;
grant execute on function hydro.power to public;
grant execute on function hydro.least to public;
grant execute on function hydro.greatest to public;
grant execute on function hydro.round_half_up to public;
grant execute on function hydro.to_uuid to public;
grant execute on function hydro.parse_int to public;
grant execute on function hydro.read_rivers to public;
grant execute on procedure hydro.pause to public;
grant execute on function hydro.foreign_connections to public;

disconnect all;
exit;
