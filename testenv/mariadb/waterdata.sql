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

create table station_photos (
    station_id int not null primary key,
    taken_on date not null,
    photo mediumblob not null,
    caption varchar(100),
    constraint station_photos_station foreign key (station_id) references stations (station_id) on delete cascade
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

-- Photos of the staff gauges, PNG in a binary column.
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-09-18',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001414944415478DAED98C16D833014863F4796B8C20215F20ADDA0EA0A5D212B70AD7A638B8E901132096203726C5A0972410E2676C0AF55A422FB601E967FFBF97F7EEF17A867E46D470247356DAD865D29DDB981BE15827BDB09C0EDA47F28DBBDF3D8FA25E90018C6D74EB2B3721E0FBDDBF90920BF37750F7C7FFAC06AD9EBAF77F8F0BB5D80CAC529592C4DCD2AEA1078B19DEB5400A3C05955B109B6B514683CE07245F5B5CAA2E7A38690746415B52B49DA75645CC4BBC2B96626677AEE4A60051326CC048F6716D88E56D62BD8FCCBBBAD5ED721DFACF5738806032F2D3C1DFF2E31E2D876E39EAAA7AC0C7558910C9A25F3B9FA462223CC142A49A8869325F18E59DE8C6A0075653FCA4CA112846A4D4A794D2D4E298A9455F1A15A975223CB43371DD5517934B155B181BF15ABB4B997821BFF27B028A540A9FD2FCE7C014FF055D8250072A90000000049454E44AE426082,
       'Staff gauge at Budapest'
from stations where code = 'DU001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-10-02',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001334944415478DAED58CB0DC2300C7DA92271250BA02A2BB00162055660855EE1D81BA330029354D9A01CA9900A074493D01462231510C921B1ACBED8B1FDF2A99883DF322430A949DAE7AD81E65A6E0D5071C1A6EBE8E0D6E9C78DB6F186DF2D929A8EB9D41CCB536F18AFB6D7009A1D2038E0D306D8BA5E33DC562CB727054AA1986B6ECAB40192C093A2E057D837455B72813A00CE4D84B779C87296DF666CCD506D5BE003D81E42597086A6848FEDC0BEB63F831E0E981E5C9E7E11EDBED1E854E94FD5B658C621579D74DE93C1001606981DBE8418B468FB794FBB276F1BAA0188E973F1CE1FAB95BD739320A6547152753976417C22E63DAD0400E79A421253AA18A98AA15450946C4A412556D153154729659F54562B493C7264A1FEE16F45A6DD273F115C859FC02C4A0142ACDF58F31519235413428707EE0000000049454E44AE426082,
       'Staff gauge at Mohács'
from stations where code = 'DU002';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-03-11',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A63010000013D4944415478DAED584B0E8230107D439AB0850B98A657F006C62B7805AFC0D6B8E3161EC1237812C20D70E9270117225268B11D1317D82EDAE9E74DA76F3A9D002DC12F1102D8AB88C9D90291E4EE5C0075C904D75DC50097BDFAA76CD75A33A74B5259A79AB6AD383B93D6FCF46E276700485EDD2D80DBC1154CBAD5971DB077373B0528618764DAEFC419721FB056AE797800BDC0719661166C0B2E5019C0B274B0569A768EE453A3394DC419723DFD08DD90568951C335C7207589A129160DCA4E98B21E4F7D607B328B4EBB4AFDDFDDA6B5DBBA4D27DD8FDE6000AB12589CBE605BF77B783D79CF50852E215A4589E15A314A871E627015C755CDB923714294A3510100F466DF4B0CAE62B8CA25A48CA2608714D21055FEAE720BA996E5A6EA8F0AAF38EAC994CEF46FC52837D75C7061FE0466851440B4FDE2CC0F3EB055D8422A829F0000000049454E44AE426082,
       'Staff gauge at Esztergom'
from stations where code = 'DU003';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-04-27',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001404944415478DAED58C18D8330109C8D56E20B0D44C82D5C07A7B4702DA405BED1FDE8E24A4809A904D101795E7212E4831CEC6087DD3B453A643FECC1F2D8CBAC7757406FD0B70D1259D4D87D6CB029B5273740DF2AC9BDED14E476D2BF54EDDE19567C49BA3B1EC6B1D39C4CCEF0D2BB9D9F01200F2CDD03B87E05C914B5FAFB007C46CC2E00CAD5215944966615EA2839D62E754A80227256555885DAAC259A1972B920F1DAA2C2FEAC41A86A64156AB71AB16BC8B8C9EC0E971A5E2563DF94C00E262C9809BE9E79A2B6A4A87A64F32FEF36ED96313F2CFA398AC900DE5B607BFABBC090A9EDFA3D654F5D1AEA60EB631096F0D7F2437514C0E42A8DAB86B3153102CB87590600BAAB2F82C9550A572D09A959C8EA904291A24AEEAA652135AA3C74D35916C5D10453B196BF15CF6A73AF2537F39FC0AA900288F6BF78E71B10A355D8EC3394E60000000049454E44AE426082,
       'Staff gauge at Paks'
from stations where code = 'DU004';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-11-05',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C40000012A4944415478DAED57CD0DC22014FEB0C433AEA00B34C1013CB8822B7400A7F0E8B95338400F1DC1090C0B18BD5A6BF5A0A96D410BCFA4FE415278217CBCE67DEF7B0093A0B71E3CD8A971EB9585C290EAB950C0860A5665E70E2E2A7DB7D156B5E1CB9364E7B4FCBCA37816B5A1CBDC664004E0B8220943EC0F4B604EFB6D265EA18AF5A388AC6764B12F804EE09F8936A702A5011CAEDB714168F21C84D71D4F6B73B411DF810DF0FD8E101877C862D4B125B83EABEF201F07ECE1C524902DD1D69D5A5325DF95DB6C66879C96569E3A6758028C04B0551F220CFB68EF35DE7DF5A495A104009F3C37C768AE650B7BAAC4F5F354BD46559E96727F628EB5594F55D754D948CA687AAABAA5CA4E52B723364FAAB3FF4815777B84322A78A03FB5A6544901DC812ABD5D00327F5E9B0DF37D9C0000000049454E44AE426082,
       'Staff gauge at Szeged'
from stations where code = 'TI001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-02-20',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001364944415478DAED57C10D8230147D15E2B9AEA00B90D4013CB8822B30805378F4CC140EC0811198C07401835715D183A6026DA1AD8644ED4F687F7E78FDE4BFFF4A4B18DC6D040FB6B2B0E6571C53D7CC1507F6AE602E067B70551B87AD366F4C3FDD24452B702B5C32D3C634646F93DAA8B41580CB4E230C7AECFEEAD31658EB3E9B5060E22C49D20D1DC748F4E01E3B277E03B4028FE3183F51EDD015C814E028EFC705912A73103D56BCE6DADE16C016F8754608942B9C1334B102DC8CCA2B307DC1B4079380F5545B4E6A4C15FBCADE262B33E4527865669D3905661438F0CF09C3BCDA478977BF7BBA6D43298070D1EDCED17E976CCCA9A28FC753F51E55652614DBE1CEA5A8A76A68AA4C24A5743D55C3526526A9E75FB24CEBD17FA4CAE24C722BDA173E0BB07CEB224B574901A10555B2DD01339F6089106828180000000049454E44AE426082,
       'Staff gauge at Szolnok'
from stations where code = 'TI002';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-05-08',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001374944415478DAED57C1ADC2300C7DA115E774032416A81406E0C00AACD001988223E74EC1003D300213A02E80CA157E7FE14009B4096D6CA41E20961A5B695E1CF9C5AE2B14F83282079324EC5F72C068C2F57C00AA9C09AEF4C000E72FE3A0D1AE1AEA4B2E49D1FDFE5AEB82E35934D4A0775B9E0040025802F8DB92C0420FE70DB0221E3B028464A76454EB7182940C7EC825F50590041E2709BE22DA2117A82CE078DF8F0B629BE720BEEFF8BFB7471BE913D8023F7B84C0BAC3254513ABC1CD597307F53E606F1B9340F544DB74EA4C95FABDBB2D966EEB16DA2A77E46367C05402C79C19ED93C1BBAF9EBC32940108E7DDE60CEDB562ED4E95BC3F9EAACFA82A773AE93ACC9931EBA91A9A2A9794B29A9EAA61A9724BA9FA435766AFB3BF4815A127B916ED7F4A0238327B920537A5809040952937A0C45FA63CB4AF0B0000000049454E44AE426082,
       'Staff gauge at Tokaj'
from stations where code = 'TI003';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-08-30',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E855B9C3609648288C96C828283C3C3C1E325A6D919324000001404944415478DAED58518A8330107D8981FEEA0DC41308B99357F077E99FB7E8850A3D41F006DDCF7561B3FBA1B5D12435198A2C9201CD30CCCB849979499449D0852381A344386C0ABCA4465680EE89603DBF08E0DE78EF9A6DBD188ED924F795E1771AEF94C86C31ECDADBF92700E4B66B03E0FBF21ACC7CABFEFA00CE5BCB2E0096932959B85D4F2DBA6DB047862E6D8051E053DBE210D91654A07480EBDB362EAB5D91B37A9CF1E7E6EDED19B8023FEF08997386A1C3123B8397567B06E94F98F76292C98D6CDB41834B25536FEF488C22CA9D15FF23DBAC09A7EF28066142235F81B21F9FF76E430A785C38BD6A89B5EF04AE9ED345A8E9A0A3944AF773125FA8A5651500C08DECC7A8A95484528550CAA90A32A5502556C5972A8C525396B532AD228A4786CEAB43FDADF0C5A9D6DFE41160654726530AE0A1E7B353FE00C1E75AD7FC01DB340000000049454E44AE426082,
       'Staff gauge at Barcs'
from stations where code = 'DR001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-01-15',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E873AA8C609648467D5FC828283C3C3C1E325AD770E679000001294944415478DAED58410E8320101C90A4D7FA03E30B4CF853BFE0B53D7AEBC79AF802E20F7AAD87D21EB48A8215B689495B36113684D99581010293A01B4704079908E9ACC0336A6605E88608D64341003746B929DB7A527DF522B9FAF67CF4F59592994DAA4DD77609A03DEF69E0DB1138B10FD8667B22785796F431B755DC00FF936D41054A07B8A8D77149E1CA9C145DC47BED661BD5089C81C73B42E28CD056986207F0B4D58E2097095BBC982472856D3BA9F754C9B8B63714461AB66FA73FC0363BF86BBF33436DBEBF7D01B2A6FBAC312BE075AF5C7433CCFBF6E07C0C17E0C6838E7262E86620F18D9B59AD0200B8C17E881BA78A30553E9272BA822C29E45155E153E527A99E65ADCC5611A423C3E7F93FBC56F07CF6641002567666B2A400EE7BC43AED099EC7599FE0B29F930000000049454E44AE426082,
       'Staff gauge at Győr'
from stations where code = 'RA001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-06-03',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E8AA967D6096487D6950C828283C3C3C1E325A1EB04609000001404944415478DAED58416AC330101CC9825CDD1F18BFC0A03FE50BBE96DEFC8B7C28901718FD203D3681AA3DC8D8B22527AB0D98B4D182E54178B46277672D2434F82691C949A6DCCB1AD45CCFD6003D976CC6219D6C318DDB467BD8B0799522394FF8E7CCF15C3A5C6E5FDB02D3B86E7B00D743288CF293B0EBAF77E023B26D51026F6C490A0275D7A28B922976E972034C22EFDA16FF22DA8A4BD4117273BACF2B9A98E7A2712B7E9F566B7B242EC8D319A188AE70E930E78EE4F96CB8825E0FD8EAC1A4D077A21D3A25A74AE7DADE501869ED7ADEA21F8AB6D8D315E8CCAB796AAA8E4065DCF3446DA80720ABDBB0C2F2DB81EC9D5A1360FED1715265CD18C41BB00A661500482FFA2930A78A912A8AA4A250B125853AAB2A3D5534490D51B6BD3FAB9274E46159FFF5DB0A929F7A793590400EAF33145B5280A4FEDCA3F60BDBE55A36AD6A58B00000000049454E44AE426082,
       'Staff gauge at Makó'
from stations where code = 'MA001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-12-09',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E88C9BAA6096485F6E7DC828283C3C3C1E325A51FBE4CF0000013C4944415478DAED58CB8D8330107D369672251D202A40724F69816BB437BAD886564A05C81D648F9B95D69B0388F807F1CC8103F2489891CDF3586FFCCCC842836F12054C32B53E640D5A6E646B80910B364B43075BA7DD976DE3BD8EB549EEDBE3FF774EE4DA7BEDB9B785D34E7601F0FB99278CFA3B58F5CF15F8C85CB6A881335B9222809E7A0CD9E0D01E43390049E053DFE3106C2B2E5027C0DDED3DAEEA5291AB6E9AF1EF96661BC30B18805F3542959CE131C0C72E60BF379E41AF13B65A9854FA0DDB71D0EC54E9B2B77714C699F4B97F1C8B4BBE882673B66D2EDB5F4063A6E728B5E7084036DB6E83F0DB19EC54A804B7FCE838A9B2662171C36DA25E0500D2619FE2965431529523A9A4ABD892425B54454F559EA46696EDE8F62A928E1C5FB647BCAD88E2B4E13500011C5F5D28B6A400995B1924ED09393959416CFB03970000000049454E44AE426082,
       'Staff gauge at Csenger'
from stations where code = 'SZ001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-03-24',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E89BA0736096486E7346C828283C3C3C1E325A212CAC08000001324944415478DAED984B0E82301086FF96266EF506841390F44E5C81AD71C7293C91892720DC4097626275518422453BB3201ADB8476D2F4EB9479C0A44283DF24224C6A8A4CD4902957730D9886099BBE63C08DD32F6A6D331A7E35484EA4E5F76E3C71348BD1B0546C1700AEFB3300ACC9F0650BEC84736AFAB1378058D38FBD2A51599AF1CE6D153F8024785596FC08FB266B2B2EA83D707EFCCC25B94F7392DB1D6FC7D9D8EEC11778A81112EF0E6D8531DBC3E3D9E90E7ADE60B38549A23F587BAA34D8553AC6F672B028C2F3C03627F2420D7600D2C63EB1F6B445E1B3A49C1553BCAEEDE06CD88E20C61F1DC755A6E98DF8464C27B30A00A4637D8A185DC57055484A7945C54E296431ABE8AE0A4BA9CECAA6766715298F1C5966FF705B21B3E1B6800CD753CDEC9402646859E16D0FF46F58285A7AE0230000000049454E44AE426082,
       'Staff gauge at Gyula'
from stations where code = 'KO001';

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
