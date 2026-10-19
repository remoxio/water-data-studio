-- Water Data Studio sample database for MariaDB 11.8: river gauging stations
-- with generated hourly measurements. Re-creates the `waterdata` database, its
-- roles and users on every run:
--
--   mariadb -uroot -p --default-character-set=utf8mb4 < waterdata.sql
--
-- Object types: database, sequence, tables (InnoDB; one system-versioned, one
-- with an application-time period, one partitioned), columns (virtual and
-- stored generated, invisible, ENUM, SET, JSON, POINT, VECTOR, INET4, UUID),
-- primary key, foreign key, unique (incl. WITHOUT OVERLAPS) and check
-- constraints, indexes (unique, descending, fulltext, spatial, vector, ignored,
-- on a generated column), column statistics with histograms, views (one with
-- check option, one with invoker security), stored functions, an aggregate
-- stored function, stored procedures, a package with its body, triggers
-- (before and after), events, roles, users, table/column/routine grants.
--
-- The data is the same on every run (formulas only), relative to the current hour.

drop database if exists waterdata;
drop user if exists analyst, gauge_feed;
drop role if exists hydro_writers;
drop role if exists hydro_readers;

create database waterdata character set utf8mb4 collate utf8mb4_uca1400_hungarian_ai_ci;
use waterdata;

-- Sequences -------------------------------------------------------------------

create sequence alert_number_seq start with 1000 increment by 1 cache 20;

-- Tables and constraints ------------------------------------------------------

create table rivers (
    river_id int not null auto_increment primary key,
    name varchar(60) not null,
    length_km decimal(6, 1) not null,
    countries json not null,
    constraint rivers_name unique (name),
    constraint rivers_length_positive check (length_km > 0),
    constraint rivers_countries_array check (json_type(countries) = 'ARRAY')
) comment = 'Rivers with their length and riparian countries';

create table stations (
    station_id int not null auto_increment primary key,
    code char(5) character set ascii collate ascii_bin not null comment 'Two letters for the river, three digits',
    name varchar(60) not null,
    name_lower varchar(60) as (lower(name)) virtual invisible,
    river_id int not null,
    location point ref_system_id = 4326 not null,
    status enum('active', 'maintenance', 'retired') not null default 'active',
    sensors set('level', 'flow', 'temperature', 'rain') not null default 'level,flow,temperature',
    warning_level_cm decimal(7, 1) not null comment 'Centimetres above the gauge zero',
    alarm_level_cm decimal(7, 1) not null comment 'Centimetres above the gauge zero',
    installed_on date not null,
    logger_ip inet4,
    created_at timestamp not null default current_timestamp invisible,
    constraint stations_code unique (code),
    constraint stations_code_format check (code regexp '^[A-Z]{2}[0-9]{3}$'),
    constraint stations_level_range check (warning_level_cm between -500 and 2000 and alarm_level_cm between -500 and 2000),
    constraint alarm_above_warning check (alarm_level_cm > warning_level_cm),
    constraint stations_river foreign key (river_id) references rivers (river_id),
    index stations_name (name_lower),
    spatial index stations_location (location)
) comment = 'Gauging stations, with their history kept by system versioning'
with system versioning;

create table measurements (
    measurement_id bigint not null auto_increment primary key,
    station_id int not null,
    measured_at datetime not null,
    level decimal(7, 1) not null comment 'Centimetres above the gauge zero',
    flow_m3s decimal(9, 2),
    water_temp_c decimal(4, 1),
    level_m decimal(8, 3) as (level / 100) virtual,
    measured_on date as (cast(measured_at as date)) stored,
    constraint one_reading_per_hour unique (station_id, measured_at),
    constraint measurements_level_range check (level between -500 and 2000),
    constraint measurements_flow_positive check (flow_m3s >= 0),
    constraint measurements_station foreign key (station_id) references stations (station_id) on delete cascade,
    index measurements_time (measured_at desc)
) comment = 'Hourly readings of every station';

create table alerts (
    alert_no int not null default (next value for alert_number_seq) primary key,
    station_id int not null,
    raised_at datetime not null,
    level enum('green', 'yellow', 'orange', 'red') not null,
    water_level decimal(7, 1) not null,
    acknowledged boolean not null default false,
    constraint alerts_station foreign key (station_id) references stations (station_id) on delete cascade,
    index alerts_open (acknowledged, station_id),
    index alerts_level (level) ignored
) comment = 'Raised by the measurement_alert trigger';

create table maintenance_windows (
    window_id int not null auto_increment primary key,
    station_id int not null,
    starts_at datetime not null,
    ends_at datetime not null,
    note varchar(200),
    period for during (starts_at, ends_at),
    constraint no_overlapping_maintenance unique (station_id, during without overlaps),
    constraint maintenance_station foreign key (station_id) references stations (station_id),
    fulltext index maintenance_note (note)
);

create table station_audit (
    audit_id bigint not null auto_increment primary key,
    audit_key uuid not null default uuid(),
    station_id int not null,
    changed_at timestamp(3) not null default current_timestamp(3),
    changed_by varchar(384) not null default (user()),
    old_row json,
    new_row json
);

-- Stands in for a materialized view, refreshed by refresh_daily_summary.
create table daily_summary (
    station_id int not null,
    day date not null,
    min_level decimal(7, 1) not null,
    max_level decimal(7, 1) not null,
    avg_level decimal(7, 1) not null,
    avg_flow_m3s decimal(9, 2),
    readings int not null,
    primary key (station_id, day)
) comment = 'Daily minimum, maximum and average per station'
partition by range (station_id) (
    partition p_duna values less than (5),
    partition p_tisza values less than (9),
    partition p_other values less than maxvalue
);

create table station_profiles (
    station_id int not null primary key,
    profile vector(24) not null comment 'Average level by hour of the day',
    constraint station_profiles_station foreign key (station_id) references stations (station_id) on delete cascade,
    vector index station_profiles_profile (profile) distance = euclidean
);

-- Functions -------------------------------------------------------------------

create function level_status(p_station_id int, p_level decimal(7, 1))
returns enum('green', 'yellow', 'orange', 'red')
reads sql data
comment 'Alert level of a reading at a station'
return (
    select case
        when p_level >= alarm_level_cm + 50 then 'red'
        when p_level >= alarm_level_cm then 'orange'
        when p_level >= warning_level_cm then 'yellow'
        else 'green'
    end
    from stations
    where station_id = p_station_id
);

create function cm_to_m(cm decimal(9, 1))
returns decimal(10, 3)
deterministic no sql
return cm / 100;

create function geo_distance_km(a point, b point)
returns double
deterministic no sql
comment 'Great-circle distance in kilometres'
return st_distance_sphere(a, b) / 1000;

delimiter //
create aggregate function spread(p_value decimal(7, 1))
returns decimal(7, 1)
deterministic
comment 'Maximum minus minimum'
begin
    declare v_min, v_max decimal(7, 1);
    declare continue handler for not found return v_max - v_min;
    loop
        fetch group next row;
        if p_value is not null then
            set v_min = if(v_min is null or p_value < v_min, p_value, v_min),
                v_max = if(v_max is null or p_value > v_max, p_value, v_max);
        end if;
    end loop;
end//
delimiter ;

-- Procedures ------------------------------------------------------------------

create procedure station_stats(in p_code char(5), in p_from datetime, in p_to datetime)
reads sql data
select
    count(*) as readings,
    min(m.level) as min_level,
    max(m.level) as max_level,
    round(avg(m.level), 1) as avg_level,
    spread(m.level) as level_spread
from measurements m
join stations s using (station_id)
where s.code = p_code and m.measured_at >= p_from and m.measured_at < p_to;

delimiter //
create procedure acknowledge_alerts(in p_code char(5), out p_count int)
modifies sql data
begin
    update alerts a
    join stations s using (station_id)
    set a.acknowledged = true
    where s.code = p_code and not a.acknowledged;
    set p_count = row_count();
end//

create procedure refresh_daily_summary()
modifies sql data
begin
    start transaction;
    delete from daily_summary;
    insert into daily_summary
    select station_id, measured_on, min(level), max(level), round(avg(level), 1), round(avg(flow_m3s), 2), count(*)
    from measurements
    group by station_id, measured_on;
    commit;
end//

-- Packages --------------------------------------------------------------------

create package alert_desk
    function open_count(p_code char(5)) returns int;
    procedure acknowledge(p_code char(5));
end//

create package body alert_desk
    function open_count(p_code char(5)) returns int
    reads sql data
    return (
        select count(*)
        from alerts a
        join stations s using (station_id)
        where s.code = p_code and not a.acknowledged
    );

    procedure acknowledge(p_code char(5))
    modifies sql data
    begin
        declare v_count int;
        call acknowledge_alerts(p_code, v_count);
    end;
end//

-- Triggers --------------------------------------------------------------------

create trigger measurement_alert
after insert on measurements
for each row
begin
    declare v_status varchar(6) default level_status(new.station_id, new.level);
    if v_status <> 'green' then
        insert into alerts (station_id, raised_at, level, water_level)
        values (new.station_id, new.measured_at, v_status, new.level);
    end if;
end//

-- Retired stations keep their history.
create trigger keep_retired_stations
before delete on stations
for each row
begin
    if old.status = 'retired' then
        signal sqlstate '45000' set message_text = 'Retired stations cannot be deleted';
    end if;
end//

create trigger station_audit_update
after update on stations
for each row
insert into station_audit (station_id, old_row, new_row)
values (
    new.station_id,
    json_object('code', old.code, 'name', old.name, 'river_id', old.river_id, 'location', st_astext(old.location),
                'status', old.status, 'warning_level_cm', old.warning_level_cm, 'alarm_level_cm', old.alarm_level_cm),
    json_object('code', new.code, 'name', new.name, 'river_id', new.river_id, 'location', st_astext(new.location),
                'status', new.status, 'warning_level_cm', new.warning_level_cm, 'alarm_level_cm', new.alarm_level_cm)
)//

create trigger station_audit_delete
after delete on stations
for each row
insert into station_audit (station_id, old_row)
values (
    old.station_id,
    json_object('code', old.code, 'name', old.name, 'river_id', old.river_id, 'location', st_astext(old.location),
                'status', old.status, 'warning_level_cm', old.warning_level_cm, 'alarm_level_cm', old.alarm_level_cm)
)//
delimiter ;

-- Views -----------------------------------------------------------------------

create view latest_levels as
select
    s.code,
    s.name as station,
    r.name as river,
    m.measured_at,
    m.level,
    m.flow_m3s,
    level_status(s.station_id, m.level) as status
from stations s
join rivers r using (river_id)
join measurements m
    on m.station_id = s.station_id
    and m.measured_at = (select max(x.measured_at) from measurements x where x.station_id = s.station_id);

create sql security invoker view open_alerts as
select a.alert_no, s.code, s.name as station, a.raised_at, a.level, a.water_level
from alerts a
join stations s using (station_id)
where not a.acknowledged;

create view active_stations as
select station_id, code, name, river_id, status, warning_level_cm, alarm_level_cm
from stations
where status = 'active'
with check option;

-- Data ------------------------------------------------------------------------

set @anchor = cast(date_format(now(), '%Y-%m-%d %H:00:00') as datetime);
set session max_recursive_iterations = 10000;

insert into rivers (name, length_km, countries) values
    ('Duna', 2850, json_array('DE', 'AT', 'SK', 'HU', 'HR', 'RS', 'RO', 'BG', 'MD', 'UA')),
    ('Tisza', 966, json_array('UA', 'RO', 'HU', 'SK', 'RS')),
    ('Dráva', 749, json_array('IT', 'AT', 'SI', 'HR', 'HU')),
    ('Rába', 311, json_array('AT', 'HU')),
    ('Maros', 761, json_array('RO', 'HU')),
    ('Szamos', 418, json_array('RO', 'HU')),
    ('Körös', 91, json_array('HU')),
    ('Zagyva', 179, json_array('HU'));

insert into stations (code, name, river_id, location, status, sensors, warning_level_cm, alarm_level_cm, installed_on, logger_ip)
select v.code, v.name, r.river_id, st_pointfromtext(concat('POINT(', v.lon, ' ', v.lat, ')'), 4326),
       v.status, v.sensors, v.warn, v.alarm, v.installed,
       if(v.status = 'retired', null, concat('10.40.', r.river_id, '.', substring(v.code, 3) + 0))
from (
              select 'DU001' as code, 'Budapest' as name, 'Duna' as river, 47.4979 as lat, 19.0402 as lon, 'active' as status, 'level,flow,temperature,rain' as sensors, 650 as warn, 750 as alarm, date '1960-04-01' as installed
    union all select 'DU002', 'Mohács', 'Duna', 45.9928, 18.6830, 'active', 'level,flow,temperature', 700, 800, date '1965-06-01'
    union all select 'DU003', 'Esztergom', 'Duna', 47.7928, 18.7400, 'active', 'level,flow,temperature', 600, 700, date '1972-03-15'
    union all select 'DU004', 'Paks', 'Duna', 46.6230, 18.8570, 'active', 'level,flow,temperature', 650, 750, date '1981-09-01'
    union all select 'TI001', 'Szeged', 'Tisza', 46.2530, 20.1414, 'active', 'level,flow,temperature,rain', 700, 800, date '1958-05-20'
    union all select 'TI002', 'Szolnok', 'Tisza', 47.1621, 20.1825, 'active', 'level,flow,temperature', 650, 750, date '1961-07-01'
    union all select 'TI003', 'Tokaj', 'Tisza', 48.1196, 21.4106, 'active', 'level,flow,temperature', 600, 700, date '1970-10-10'
    union all select 'TI004', 'Vásárosnamény', 'Tisza', 48.1259, 22.3128, 'retired', 'level', 550, 650, date '1955-01-01'
    union all select 'DR001', 'Barcs', 'Dráva', 45.9600, 17.4580, 'active', 'level,flow,temperature', 350, 450, date '1975-04-01'
    union all select 'DR002', 'Drávaszabolcs', 'Dráva', 45.8040, 18.2080, 'active', 'level,flow,temperature', 400, 500, date '1978-08-01'
    union all select 'RA001', 'Győr', 'Rába', 47.6875, 17.6504, 'active', 'level,flow,temperature,rain', 300, 400, date '1968-02-01'
    union all select 'RA002', 'Szentgotthárd', 'Rába', 46.9525, 16.2735, 'active', 'level,flow,temperature', 250, 350, date '1990-05-05'
    union all select 'MA001', 'Makó', 'Maros', 46.2190, 20.4800, 'active', 'level,flow,temperature', 400, 500, date '1966-03-01'
    union all select 'SZ001', 'Csenger', 'Szamos', 47.8350, 22.6800, 'active', 'level,flow,temperature', 450, 550, date '1973-11-11'
    union all select 'KO001', 'Gyula', 'Körös', 46.6460, 21.2810, 'active', 'level,flow,temperature', 500, 600, date '1969-07-07'
    union all select 'ZA001', 'Jásztelek', 'Zagyva', 47.4840, 20.0010, 'active', 'level,flow,temperature', 350, 450, date '1985-09-09'
) as v
join rivers r on r.name = v.river
order by field(v.code, 'DU001', 'DU002', 'DU003', 'DU004', 'TI001', 'TI002', 'TI003', 'TI004',
         'DR001', 'DR002', 'RA001', 'RA002', 'MA001', 'SZ001', 'KO001', 'ZA001');

-- Hourly readings for 90 days (h = 0 .. 2160): a slow swing, pseudo-noise from
-- a sine hash, and a flood wave 20 days ago (6 hours later at each station)
-- that crosses the warning and alarm levels, so the alert trigger has work to
-- do. Paks stops reporting 10 days ago, when its maintenance starts.
insert into measurements (station_id, measured_at, level, flow_m3s, water_temp_c)
with recursive hours (h) as (
    select 0
    union all
    select h + 1 from hours where h < 2160
)
select
    g.station_id,
    @anchor - interval (2160 - g.h) hour,
    g.level,
    round(power(greatest(g.level, 0) / 100e0, 1.6) * g.length_km / 10, 2),
    round(15 + 5 * cos(g.h / 2160e0 * pi()) + 1.2 * sin(((g.h % 24) - 9) / 24e0 * 2 * pi())
          + (g.noise2 - 0.5) * 2 + (g.station_id % 3) * 0.5, 1)
from (
    select
        n.station_id,
        n.length_km,
        n.h,
        n.noise2,
        round(n.warning_level_cm * 0.55
              + n.warning_level_cm * 0.2 * sin(n.h / 24e0 / 45 * 2 * pi() + n.station_id)
              + n.alarm_level_cm * 0.6 * exp(-least(power((n.h - (1680 + 6 * n.station_id)) / 36e0, 2), 50))
              + (n.noise1 - 0.5) * 15, 1) as level
    from (
        select
            s.station_id,
            s.warning_level_cm,
            s.alarm_level_cm,
            r.length_km,
            hours.h,
            sin(hours.h * 78.233e0 + s.station_id * 12.9898e0) * 43758.5453e0
                - floor(sin(hours.h * 78.233e0 + s.station_id * 12.9898e0) * 43758.5453e0) as noise1,
            sin(hours.h * 39.346e0 + s.station_id * 11.135e0) * 24634.6345e0
                - floor(sin(hours.h * 39.346e0 + s.station_id * 11.135e0) * 24634.6345e0) as noise2
        from stations s
        join rivers r using (river_id)
        cross join hours
        where s.status <> 'retired'
          and not (s.code = 'DU004' and hours.h > 1920)
    ) as n
) as g
order by g.h, g.station_id;

insert into maintenance_windows (station_id, starts_at, ends_at, note)
select station_id, @anchor - interval 80 day, @anchor - interval 79 day, 'Levelling survey of the gauge zero'
from stations where code = 'RA001'
union all
select station_id, @anchor - interval 60 day, @anchor - interval 58 day, 'Gauge calibration'
from stations where code = 'TI001'
union all
select station_id, @anchor - interval 15 day, @anchor - interval 14 day, 'Flood debris removal at the sensor well'
from stations where code = 'DR001'
union all
select station_id, @anchor - interval 10 day, @anchor + interval 5 day, 'Sensor replacement'
from stations where code = 'DU004';

insert into station_profiles (station_id, profile)
select station_id, vec_fromtext(concat('[', group_concat(avg_level order by hour_of_day separator ','), ']'))
from (
    select station_id, hour(measured_at) as hour_of_day, round(avg(level), 1) as avg_level
    from measurements
    group by station_id, hour(measured_at)
) as h
group by station_id;

-- Leaves a row in the audit table through the trigger and a history row
-- through system versioning.
update stations set status = 'maintenance' where code = 'DU004';

-- Szeged's alerts were handled.
call alert_desk.acknowledge('TI001');
call refresh_daily_summary();

analyze table measurements persistent for columns (level, water_temp_c) indexes ();
analyze table rivers, stations, measurements, alerts, maintenance_windows, station_audit, daily_summary, station_profiles;

-- Events ----------------------------------------------------------------------

create event refresh_daily_summary_nightly
on schedule every 1 day starts current_date + interval 1 day + interval 30 minute
comment 'Rebuilds daily_summary from the measurements'
do call refresh_daily_summary();

create event purge_station_audit
on schedule every 1 week
disable
comment 'Deletes audit rows older than a year'
do delete from station_audit where changed_at < now() - interval 1 year;

-- Roles, users and grants -----------------------------------------------------

create role hydro_readers;
create role hydro_writers;
grant select, show view on waterdata.* to hydro_readers;
grant execute on procedure waterdata.station_stats to hydro_readers;
grant execute on function waterdata.level_status to hydro_readers;
grant execute on function waterdata.cm_to_m to hydro_readers;
grant execute on function waterdata.geo_distance_km to hydro_readers;
grant execute on function waterdata.spread to hydro_readers;
grant hydro_readers to hydro_writers;
grant insert, update, delete on waterdata.measurements to hydro_writers;
grant update (acknowledged) on waterdata.alerts to hydro_writers;
grant execute on procedure waterdata.acknowledge_alerts to hydro_writers;
grant execute on package waterdata.alert_desk to hydro_writers;

create user analyst identified by 'Wds_Test_2026';
grant hydro_readers to analyst;
set default role hydro_readers for analyst;

create user gauge_feed identified by 'Wds_Test_2026';
grant hydro_writers to gauge_feed;
set default role hydro_writers for gauge_feed;
