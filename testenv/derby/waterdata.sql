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

create table hydro.station_photos (
    station_id integer not null,
    taken_on date not null,
    photo blob(1M) not null,
    caption varchar(100),
    constraint station_photos_pk primary key (station_id),
    constraint station_photos_station_fk foreign key (station_id) references hydro.stations on delete cascade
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

-- Photos of the staff gauges, PNG in a binary column.
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2025-09-18'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001414944415478DAED98C16D833014863F4796B8C20215F20ADDA0EA0A5D212B70AD7A638B8E901132096203726C5A0972410E2676C0AF55A422FB601E967FFBF97F7EEF17A867E46D470247356DAD865D29DDB981BE15827BDB09C0EDA47F28DBBDF3D8FA25E90018C6D74EB2B3721E0FBDDBF90920BF37750F7C7FFAC06AD9EBAF77F8F0BB5D80CAC529592C4DCD2AEA1078B19DEB5400A3C05955B109B6B514683CE07245F5B5CAA2E7A38690746415B52B49DA75645CC4BBC2B96626677AEE4A60051326CC048F6716D88E56D62BD8FCCBBBAD5ED721DFACF5738806032F2D3C1DFF2E31E2D876E39EAAA7AC0C7558910C9A25F3B9FA462223CC142A49A8869325F18E59DE8C6A0075653FCA4CA112846A4D4A794D2D4E298A9455F1A15A975223CB43371DD5517934B155B181BF15ABB4B997821BFF27B028A540A9FD2FCE7C014FF055D8250072A90000000049454E44AE426082' as blob),
       'Staff gauge at Budapest'
from hydro.stations where code = 'DU001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2025-10-02'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001334944415478DAED58CB0DC2300C7DA92271250BA02A2BB00162055660855EE1D81BA330029354D9A01CA9900A074493D01462231510C921B1ACBED8B1FDF2A99883DF322430A949DAE7AD81E65A6E0D5071C1A6EBE8E0D6E9C78DB6F186DF2D929A8EB9D41CCB536F18AFB6D7009A1D2038E0D306D8BA5E33DC562CB727054AA1986B6ECAB40192C093A2E057D837455B72813A00CE4D84B779C87296DF666CCD506D5BE003D81E42597086A6848FEDC0BEB63F831E0E981E5C9E7E11EDBED1E854E94FD5B658C621579D74DE93C1001606981DBE8418B468FB794FBB276F1BAA0188E973F1CE1FAB95BD739320A6547152753976417C22E63DAD0400E79A421253AA18A98AA15450946C4A412556D153154729659F54562B493C7264A1FEE16F45A6DD273F115C859FC02C4A0142ACDF58F31519235413428707EE0000000049454E44AE426082' as blob),
       'Staff gauge at Mohács'
from hydro.stations where code = 'DU002';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2026-03-11'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A63010000013D4944415478DAED584B0E8230107D439AB0850B98A657F006C62B7805AFC0D6B8E3161EC1237812C20D70E9270117225268B11D1317D82EDAE9E74DA76F3A9D002DC12F1102D8AB88C9D90291E4EE5C0075C904D75DC50097BDFAA76CD75A33A74B5259A79AB6AD383B93D6FCF46E276700485EDD2D80DBC1154CBAD5971DB077373B0528618764DAEFC419721FB056AE797800BDC0719661166C0B2E5019C0B274B0569A768EE453A3394DC419723DFD08DD90568951C335C7207589A129160DCA4E98B21E4F7D607B328B4EBB4AFDDFDDA6B5DBBA4D27DD8FDE6000AB12589CBE605BF77B783D79CF50852E215A4589E15A314A871E627015C755CDB923714294A3510100F466DF4B0CAE62B8CA25A48CA2608714D21055FEAE720BA996E5A6EA8F0AAF38EAC994CEF46FC52837D75C7061FE0466851440B4FDE2CC0F3EB055D8422A829F0000000049454E44AE426082' as blob),
       'Staff gauge at Esztergom'
from hydro.stations where code = 'DU003';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2026-04-27'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001404944415478DAED58C18D8330109C8D56E20B0D44C82D5C07A7B4702DA405BED1FDE8E24A4809A904D101795E7212E4831CEC6087DD3B453A643FECC1F2D8CBAC7757406FD0B70D1259D4D87D6CB029B5273740DF2AC9BDED14E476D2BF54EDDE19567C49BA3B1EC6B1D39C4CCEF0D2BB9D9F01200F2CDD03B87E05C914B5FAFB007C46CC2E00CAD5215944966615EA2839D62E754A80227256555885DAAC259A1972B920F1DAA2C2FEAC41A86A64156AB71AB16BC8B8C9EC0E971A5E2563DF94C00E262C9809BE9E79A2B6A4A87A64F32FEF36ED96313F2CFA398AC900DE5B607BFABBC090A9EDFA3D654F5D1AEA60EB631096F0D7F2437514C0E42A8DAB86B3153102CB87590600BAAB2F82C9550A572D09A959C8EA904291A24AEEAA652135AA3C74D35916C5D10453B196BF15CF6A73AF2537F39FC0AA900288F6BF78E71B10A355D8EC3394E60000000049454E44AE426082' as blob),
       'Staff gauge at Paks'
from hydro.stations where code = 'DU004';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2025-11-05'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C40000012A4944415478DAED57CD0DC22014FEB0C433AEA00B34C1013CB8822B7400A7F0E8B95338400F1DC1090C0B18BD5A6BF5A0A96D410BCFA4FE415278217CBCE67DEF7B0093A0B71E3CD8A971EB9585C290EAB950C0860A5665E70E2E2A7DB7D156B5E1CB9364E7B4FCBCA37816B5A1CBDC664004E0B8220943EC0F4B604EFB6D265EA18AF5A388AC6764B12F804EE09F8936A702A5011CAEDB714168F21C84D71D4F6B73B411DF810DF0FD8E101877C862D4B125B83EABEF201F07ECE1C524902DD1D69D5A5325DF95DB6C66879C96569E3A6758028C04B0551F220CFB68EF35DE7DF5A495A104009F3C37C768AE650B7BAAC4F5F354BD46559E96727F628EB5594F55D754D948CA687AAABAA5CA4E52B723364FAAB3FF4815777B84322A78A03FB5A6544901DC812ABD5D00327F5E9B0DF37D9C0000000049454E44AE426082' as blob),
       'Staff gauge at Szeged'
from hydro.stations where code = 'TI001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2026-02-20'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001364944415478DAED57C10D8230147D15E2B9AEA00B90D4013CB8822B30805378F4CC140EC0811198C07401835715D183A6026DA1AD8644ED4F687F7E78FDE4BFFF4A4B18DC6D040FB6B2B0E6571C53D7CC1507F6AE602E067B70551B87AD366F4C3FDD24452B702B5C32D3C634646F93DAA8B41580CB4E230C7AECFEEAD31658EB3E9B5060E22C49D20D1DC748F4E01E3B277E03B4028FE3183F51EDD015C814E028EFC705912A73103D56BCE6DADE16C016F8754608942B9C1334B102DC8CCA2B307DC1B4079380F5545B4E6A4C15FBCADE262B33E4527865669D3905661438F0CF09C3BCDA478977BF7BBA6D43298070D1EDCED17E976CCCA9A28FC753F51E55652614DBE1CEA5A8A76A68AA4C24A5743D55C3526526A9E75FB24CEBD17FA4CAE24C722BDA173E0BB07CEB224B574901A10555B2DD01339F6089106828180000000049454E44AE426082' as blob),
       'Staff gauge at Szolnok'
from hydro.stations where code = 'TI002';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2026-05-08'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001374944415478DAED57C1ADC2300C7DA115E774032416A81406E0C00AACD001988223E74EC1003D300213A02E80CA157E7FE14009B4096D6CA41E20961A5B695E1CF9C5AE2B14F83282079324EC5F72C068C2F57C00AA9C09AEF4C000E72FE3A0D1AE1AEA4B2E49D1FDFE5AEB82E35934D4A0775B9E0040025802F8DB92C0420FE70DB0221E3B028464A76454EB7182940C7EC825F50590041E2709BE22DA2117A82CE078DF8F0B629BE720BEEFF8BFB7471BE913D8023F7B84C0BAC3254513ABC1CD597307F53E606F1B9340F544DB74EA4C95FABDBB2D966EEB16DA2A77E46367C05402C79C19ED93C1BBAF9EBC32940108E7DDE60CEDB562ED4E95BC3F9EAACFA82A773AE93ACC9931EBA91A9A2A9794B29A9EAA61A9724BA9FA435766AFB3BF4815A127B916ED7F4A0238327B920537A5809040952937A0C45FA63CB4AF0B0000000049454E44AE426082' as blob),
       'Staff gauge at Tokaj'
from hydro.stations where code = 'TI003';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2025-08-30'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E855B9C3609648288C96C828283C3C3C1E325A6D919324000001404944415478DAED58518A8330107D8981FEEA0DC41308B99357F077E99FB7E8850A3D41F006DDCF7561B3FBA1B5D12435198A2C9201CD30CCCB849979499449D0852381A344386C0ABCA4465680EE89603DBF08E0DE78EF9A6DBD188ED924F795E1771AEF94C86C31ECDADBF92700E4B66B03E0FBF21ACC7CABFEFA00CE5BCB2E0096932959B85D4F2DBA6DB047862E6D8051E053DBE210D91654A07480EBDB362EAB5D91B37A9CF1E7E6EDED19B8023FEF08997386A1C3123B8397567B06E94F98F76292C98D6CDB41834B25536FEF488C22CA9D15FF23DBAC09A7EF28066142235F81B21F9FF76E430A785C38BD6A89B5EF04AE9ED345A8E9A0A3944AF773125FA8A5651500C08DECC7A8A95484528550CAA90A32A5502556C5972A8C525396B532AD228A4786CEAB43FDADF0C5A9D6DFE41160654726530AE0A1E7B353FE00C1E75AD7FC01DB340000000049454E44AE426082' as blob),
       'Staff gauge at Barcs'
from hydro.stations where code = 'DR001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2026-01-15'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E873AA8C609648467D5FC828283C3C3C1E325AD770E679000001294944415478DAED58410E8320101C90A4D7FA03E30B4CF853BFE0B53D7AEBC79AF802E20F7AAD87D21EB48A8215B689495B36113684D99581010293A01B4704079908E9ACC0336A6605E88608D64341003746B929DB7A527DF522B9FAF67CF4F59592994DAA4DD77609A03DEF69E0DB1138B10FD8667B22785796F431B755DC00FF936D41054A07B8A8D77149E1CA9C145DC47BED661BD5089C81C73B42E28CD056986207F0B4D58E2097095BBC982472856D3BA9F754C9B8B63714461AB66FA73FC0363BF86BBF33436DBEBF7D01B2A6FBAC312BE075AF5C7433CCFBF6E07C0C17E0C6838E7262E86620F18D9B59AD0200B8C17E881BA78A30553E9272BA822C29E45155E153E527A99E65ADCC5611A423C3E7F93FBC56F07CF6641002567666B2A400EE7BC43AED099EC7599FE0B29F930000000049454E44AE426082' as blob),
       'Staff gauge at Győr'
from hydro.stations where code = 'RA001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2026-06-03'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E8AA967D6096487D6950C828283C3C3C1E325A1EB04609000001404944415478DAED58416AC330101CC9825CDD1F18BFC0A03FE50BBE96DEFC8B7C28901718FD203D3681AA3DC8D8B22527AB0D98B4D182E54178B46277672D2434F82691C949A6DCCB1AD45CCFD6003D976CC6219D6C318DDB467BD8B0799522394FF8E7CCF15C3A5C6E5FDB02D3B86E7B00D743288CF293B0EBAF77E023B26D51026F6C490A0275D7A28B922976E972034C22EFDA16FF22DA8A4BD4117273BACF2B9A98E7A2712B7E9F566B7B242EC8D319A188AE70E930E78EE4F96CB8825E0FD8EAC1A4D077A21D3A25A74AE7DADE501869ED7ADEA21F8AB6D8D315E8CCAB796AAA8E4065DCF3446DA80720ABDBB0C2F2DB81EC9D5A1360FED1715265CD18C41BB00A661500482FFA2930A78A912A8AA4A250B125853AAB2A3D5534490D51B6BD3FAB9274E46159FFF5DB0A929F7A793590400EAF33145B5280A4FEDCA3F60BDBE55A36AD6A58B00000000049454E44AE426082' as blob),
       'Staff gauge at Makó'
from hydro.stations where code = 'MA001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2025-12-09'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E88C9BAA6096485F6E7DC828283C3C3C1E325A51FBE4CF0000013C4944415478DAED58CB8D8330107D369672251D202A40724F69816BB437BAD886564A05C81D648F9B95D69B0388F807F1CC8103F2489891CDF3586FFCCCC842836F12054C32B53E640D5A6E646B80910B364B43075BA7DD976DE3BD8EB549EEDBE3FF774EE4DA7BEDB9B785D34E7601F0FB99278CFA3B58F5CF15F8C85CB6A881335B9222809E7A0CD9E0D01E43390049E053DFE3106C2B2E5027C0DDED3DAEEA5291AB6E9AF1EF96661BC30B18805F3542959CE131C0C72E60BF379E41AF13B65A9854FA0DDB71D0EC54E9B2B77714C699F4B97F1C8B4BBE882673B66D2EDB5F4063A6E728B5E7084036DB6E83F0DB19EC54A804B7FCE838A9B2662171C36DA25E0500D2619FE2965431529523A9A4ABD892425B54454F559EA46696EDE8F62A928E1C5FB647BCAD88E2B4E13500011C5F5D28B6A400995B1924ED09393959416CFB03970000000049454E44AE426082' as blob),
       'Staff gauge at Csenger'
from hydro.stations where code = 'SZ001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, date('2026-03-24'),
       cast(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E89BA0736096486E7346C828283C3C3C1E325A212CAC08000001324944415478DAED984B0E82301086FF96266EF506841390F44E5C81AD71C7293C91892720DC4097626275518422453BB3201ADB8476D2F4EB9479C0A44283DF24224C6A8A4CD4902957730D9886099BBE63C08DD32F6A6D331A7E35484EA4E5F76E3C71348BD1B0546C1700AEFB3300ACC9F0650BEC84736AFAB1378058D38FBD2A51599AF1CE6D153F8024785596FC08FB266B2B2EA83D707EFCCC25B94F7392DB1D6FC7D9D8EEC11778A81112EF0E6D8531DBC3E3D9E90E7ADE60B38549A23F587BAA34D8553AC6F672B028C2F3C03627F2420D7600D2C63EB1F6B445E1B3A49C1553BCAEEDE06CD88E20C61F1DC755A6E98DF8464C27B30A00A4637D8A185DC57055484A7945C54E296431ABE8AE0A4BA9CECAA6766715298F1C5966FF705B21B3E1B6800CD753CDEC9402646859E16D0FF46F58285A7AE0230000000049454E44AE426082' as blob),
       'Staff gauge at Gyula'
from hydro.stations where code = 'KO001';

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
