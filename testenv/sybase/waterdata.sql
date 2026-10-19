-- Water Data Studio sample database for SAP ASE 16: river gauging on
-- Hungarian rivers, the same domain as postgres/waterdata.sql. Every run
-- re-creates the `waterdata` database and the server objects it owns
-- (logins, login profile, roles, remote server). Objects belong to the user
-- `hydro`, which plays the part of the PostgreSQL schema.
-- Run with testenv/sybase/load-sample.sh.
--
-- Object types:
--   server:   database devices, database, logins, login profile, roles (with
--             a role hierarchy), remote server with external login
--   database: users, group, alias, segment, threshold, user-defined
--             messages, user-defined datatypes, encryption key
--   hydro:    tables (range-partitioned, proxy table, encrypted column),
--             identity and computed columns (materialized and virtual),
--             constraints (primary key, foreign key, unique, check, default),
--             indexes (clustered, nonclustered, unique, local, on a segment,
--             function-based, on a computed column), rules and defaults
--             (bound to datatypes and columns), views (incl. WITH CHECK
--             OPTION), precomputed result set, triggers (insert, update,
--             delete, INSTEAD OF on a view, several on one table),
--             procedures, SQL functions, predicated privileges

use master
go

-- Dynamic server options needed by the range partitions, the encrypted column
-- and the predicated privilege below.
if not exists (select 1 from master..sysconfigures where name = 'enable semantic partitioning' and value = 1)
    exec sp_configure 'enable semantic partitioning', 1
go
if not exists (select 1 from master..sysconfigures where name = 'enable encrypted columns' and value = 1)
    exec sp_configure 'enable encrypted columns', 1
go
if not exists (select 1 from master..sysconfigures where name = 'enable predicated privileges' and value = 1)
    exec sp_configure 'enable predicated privileges', 1
go

declare @spid int, @cmd varchar(40)
select @spid = min(spid) from master..sysprocesses
where spid <> @@spid
  and suid > 0
  and (dbid = db_id('waterdata') or suid in (suser_id('hydro'), suser_id('analyst'), suser_id('hydro_admin')))
while @spid is not null
begin
    select @cmd = 'kill ' + convert(varchar(10), @spid)
    exec (@cmd)
    select @spid = min(spid) from master..sysprocesses
    where spid > @spid
      and spid <> @@spid
      and suid > 0
      and (dbid = db_id('waterdata') or suid in (suser_id('hydro'), suser_id('analyst'), suser_id('hydro_admin')))
end
go

if db_id('waterdata') is not null
    drop database waterdata
go
if exists (select 1 from master..sysservers where srvname = 'WDS_LOOPBACK')
    exec sp_dropserver WDS_LOOPBACK, droplogins
go
if suser_id('hydro') is not null
    drop login hydro
go
if suser_id('analyst') is not null
    drop login analyst
go
if suser_id('hydro_admin') is not null
    drop login hydro_admin
go
if exists (select 1 from master..syslogins where name = 'hydro_profile')
    drop login profile hydro_profile
go
if role_id('hydro_writer_role') is not null
    drop role hydro_writer_role with override
go
if role_id('hydro_reader_role') is not null
    drop role hydro_reader_role with override
go

if not exists (select 1 from master..sysdevices where name = 'waterdata_data')
    disk init name = 'waterdata_data', physname = '/opt/sybase/data/waterdata_data.dat', size = '200M'
go
if not exists (select 1 from master..sysdevices where name = 'waterdata_log')
    disk init name = 'waterdata_log', physname = '/opt/sybase/data/waterdata_log.dat', size = '100M'
go

create database waterdata on waterdata_data = '150M' log on waterdata_log = '80M'
go
exec sp_dboption waterdata, 'trunc log on chkpt', true
go
exec sp_dboption waterdata, 'select into/bulkcopy/pllsort', true
go

create login profile hydro_profile with default database waterdata
go
create login hydro with password "Wds_Test_2026" default database waterdata
go
create login analyst with password "Wds_Test_2026" default database waterdata login profile hydro_profile
go
create login hydro_admin with password "Wds_Test_2026" default database waterdata
go
create role hydro_reader_role
go
create role hydro_writer_role
go
grant role hydro_reader_role to hydro_writer_role
go
grant role hydro_reader_role to analyst
go
exec sp_modifylogin analyst, 'add default role', hydro_reader_role
go

exec sp_addserver WDS_LOOPBACK, ASEnterprise, MYSYBASE
go
exec sp_addexternlogin WDS_LOOPBACK, sa, hydro, "Wds_Test_2026"
go

use waterdata
go
checkpoint
go

-- Users, segment, messages, datatypes -------------------------------------------

exec sp_adduser hydro
go
exec sp_addgroup hydro_readers
go
exec sp_adduser analyst, analyst, hydro_readers
go
exec sp_addalias hydro_admin, dbo
go
grant create table, create view, create procedure, create function, create default, create rule to hydro
go
grant create encryption key to hydro
go

exec sp_addsegment hydro_index_seg, waterdata, waterdata_data
go
exec sp_addmessage 20001, 'Retired stations keep their history and cannot be deleted.'
go
exec sp_addmessage 20002, 'Maintenance windows of a station must not overlap.'
go
exec sp_encryption system_encr_passwd, "Wds_Test_2026"
go

exec sp_addtype station_code, 'char(5)', 'not null'
go
exec sp_addtype level_cm, 'numeric(7,1)', 'not null'
go
create rule station_code_rule as @code like '[A-Z][A-Z][0-9][0-9][0-9]'
go
create rule level_cm_rule as @level between -500 and 2000
go
exec sp_bindrule station_code_rule, station_code
go
exec sp_bindrule level_cm_rule, level_cm
go

create procedure log_space_warning
    @dbname varchar(30),
    @segmentname varchar(30),
    @space_left int,
    @status int
as
    print 'Free space on segment %1! of database %2! fell to %3! pages', @segmentname, @dbname, @space_left
go
exec sp_addthreshold waterdata, logsegment, 1024, log_space_warning
go

-- Everything below belongs to hydro ------------------------------------------------

setuser 'hydro'
go

create rule station_status_rule as @status in ('active', 'maintenance', 'retired')
go
create default no_note as '(no note)'
go

create table rivers (
    river_id int identity not null,
    name varchar(30) not null,
    length_km numeric(6, 1) not null,
    countries varchar(60) not null,
    constraint rivers_pk primary key clustered (river_id),
    constraint rivers_name_key unique nonclustered (name),
    constraint rivers_length_check check (length_km > 0)
)
go

create table stations (
    station_id int identity not null,
    code station_code,
    name univarchar(60) not null,
    river_id int not null,
    latitude numeric(9, 4) not null,
    longitude numeric(9, 4) not null,
    status varchar(12) default 'active' not null,
    warning_level_cm level_cm,
    alarm_level_cm level_cm,
    installed_on date not null,
    river_code as substring(code, 1, 2) materialized,
    constraint stations_pk primary key clustered (station_id),
    constraint stations_code_key unique nonclustered (code),
    constraint stations_river_fk foreign key (river_id) references rivers (river_id),
    constraint alarm_above_warning check (alarm_level_cm > warning_level_cm)
) lock datarows
go
exec sp_bindrule station_status_rule, 'stations.status'
go

declare @month datetime, @k int, @sql varchar(4000)
select @month = convert(datetime, convert(char(6), getdate(), 112) + '01')
select @sql = 'create table measurements (
    measurement_id bigint identity not null,
    station_id int not null,
    measured_at datetime not null,
    water_level level_cm,
    flow_m3s numeric(9, 2) null,
    water_temp_c numeric(4, 1) null,
    water_level_m as convert(numeric(7, 3), water_level / 100),
    constraint measurements_pk primary key nonclustered (measurement_id),
    constraint measurements_station_fk foreign key (station_id) references stations (station_id),
    constraint measurements_flow_check check (flow_m3s >= 0)
) lock datarows
partition by range (measured_at) ('
select @k = -3
while @k <= 0
begin
    select @sql = @sql + 'p' + convert(char(6), dateadd(mm, @k, @month), 112)
        + ' values <= (''' + convert(char(8), dateadd(dd, -1, dateadd(mm, @k + 1, @month)), 112) + ' 23:59:59''), '
    select @k = @k + 1
end
select @sql = @sql + 'pfuture values <= (MAX))'
exec (@sql)
go

create table alerts (
    alert_no int identity not null,
    station_id int not null,
    raised_at datetime not null,
    alert_level varchar(6) not null,
    water_level level_cm,
    acknowledged bit default 0 not null,
    constraint alerts_pk primary key clustered (alert_no),
    constraint alerts_station_fk foreign key (station_id) references stations (station_id),
    constraint alerts_level_check check (alert_level in ('green', 'yellow', 'orange', 'red'))
) lock datarows
go
exec sp_chgattribute alerts, 'identity_burn_max', 0, '999'
go

create table maintenance_windows (
    window_id int identity not null,
    station_id int not null,
    starts_at datetime not null,
    ends_at datetime not null,
    note varchar(200) null,
    constraint maintenance_windows_pk primary key clustered (window_id),
    constraint maintenance_windows_station_fk foreign key (station_id) references stations (station_id),
    constraint maintenance_windows_period check (ends_at > starts_at)
)
go
exec sp_bindefault no_note, 'maintenance_windows.note'
go

create table station_audit (
    audit_id numeric(12, 0) identity not null,
    station_id int not null,
    changed_at datetime default getdate() not null,
    changed_by varchar(30) default suser_name() not null,
    old_row varchar(400) null,
    new_row varchar(400) null,
    constraint station_audit_pk primary key clustered (audit_id)
)
go

create encryption key contact_key for AES
go

create table station_contacts (
    station_id int not null,
    contact_name varchar(60) not null,
    phone varchar(20) null encrypt with contact_key,
    constraint station_contacts_pk primary key clustered (station_id),
    constraint station_contacts_station_fk foreign key (station_id) references stations (station_id)
)
go

create table hours (
    h int not null,
    constraint hours_pk primary key clustered (h)
)
go

-- Indexes ---------------------------------------------------------------------------

create unique clustered index one_reading_per_hour on measurements (station_id, measured_at) local index
go
create nonclustered index stations_name on stations (name) on hydro_index_seg
go
create nonclustered index stations_river_code on stations (river_code)
go
create nonclustered index stations_name_upper on stations (upper(name))
go
create nonclustered index alerts_station on alerts (station_id, raised_at)
go

-- Functions -------------------------------------------------------------------------

create function level_status (@station_id int, @level numeric(7, 1))
returns varchar(6)
as
begin
    declare @status varchar(6)
    select @status = case
            when @level >= alarm_level_cm + 50 then 'red'
            when @level >= alarm_level_cm then 'orange'
            when @level >= warning_level_cm then 'yellow'
            else 'green'
        end
    from hydro.stations
    where station_id = @station_id
    return @status
end
go

create function cm_to_m (@cm numeric(9, 1))
returns numeric(9, 3)
as
begin
    return @cm / 100
end
go

create function geo_distance_km (@lat1 float, @lon1 float, @lat2 float, @lon2 float)
returns float
as
begin
    return 2 * 6371 * asin(sqrt(
        power(sin(radians(@lat2 - @lat1) / 2), 2)
        + cos(radians(@lat1)) * cos(radians(@lat2)) * power(sin(radians(@lon2 - @lon1) / 2), 2)))
end
go

-- Views -----------------------------------------------------------------------------

create view latest_levels
as
select
    s.code,
    s.name as station,
    r.name as river,
    m.measured_at,
    m.water_level,
    m.flow_m3s,
    hydro.level_status(s.station_id, m.water_level) as status
from stations s, rivers r, measurements m
where r.river_id = s.river_id
  and m.station_id = s.station_id
  and m.measured_at = (select max(x.measured_at) from measurements x where x.station_id = s.station_id)
go

create view open_alerts
as
select a.alert_no, s.code, s.name as station, a.raised_at, a.alert_level, a.water_level
from alerts a, stations s
where s.station_id = a.station_id
  and a.acknowledged = 0
go

create view active_stations
as
select station_id, code, name, river_id, status, warning_level_cm, alarm_level_cm
from stations
where status = 'active'
with check option
go

-- Triggers --------------------------------------------------------------------------

create trigger measurement_alert on measurements
for insert
as
begin
    insert into alerts (station_id, raised_at, alert_level, water_level)
    select i.station_id, i.measured_at,
           case
               when i.water_level >= s.alarm_level_cm + 50 then 'red'
               when i.water_level >= s.alarm_level_cm then 'orange'
               else 'yellow'
           end,
           i.water_level
    from inserted i, stations s
    where s.station_id = i.station_id
      and i.water_level >= s.warning_level_cm
end
go

create trigger stations_keep_retired on stations
for delete
order 1
as
begin
    if exists (select 1 from deleted where status = 'retired')
        rollback trigger with raiserror 20001
end
go

create trigger stations_audit on stations
for update, delete
order 2
as
begin
    insert into station_audit (station_id, old_row, new_row)
    select d.station_id,
           'code=' + d.code + '; status=' + d.status
               + '; warning_level_cm=' + convert(varchar(10), d.warning_level_cm)
               + '; alarm_level_cm=' + convert(varchar(10), d.alarm_level_cm),
           case when i.station_id is not null then
               'code=' + i.code + '; status=' + i.status
                   + '; warning_level_cm=' + convert(varchar(10), i.warning_level_cm)
                   + '; alarm_level_cm=' + convert(varchar(10), i.alarm_level_cm)
           end
    from deleted d
    left outer join inserted i on i.station_id = d.station_id
end
go

create trigger maintenance_no_overlap on maintenance_windows
for insert, update
as
begin
    if exists (
        select 1
        from inserted i, maintenance_windows w
        where w.station_id = i.station_id
          and w.window_id <> i.window_id
          and w.starts_at < i.ends_at
          and i.starts_at < w.ends_at)
        rollback trigger with raiserror 20002
end
go

create trigger open_alerts_acknowledge on open_alerts
instead of delete
as
begin
    update alerts
    set acknowledged = 1
    where alert_no in (select alert_no from deleted)
end
go

-- Procedures ------------------------------------------------------------------------

create procedure fill_hours @count int
as
begin
    declare @h int
    select @h = isnull(max(h) + 1, 0) from hours
    begin transaction
    while @h < @count
    begin
        insert into hours (h) values (@h)
        select @h = @h + 1
    end
    commit transaction
end
go

create procedure acknowledge_alerts
    @code char(5),
    @acknowledged int = null output
as
begin
    update alerts
    set acknowledged = 1
    where acknowledged = 0
      and station_id in (select station_id from stations where code = @code)
    select @acknowledged = @@rowcount
end
go

-- Data ------------------------------------------------------------------------------

insert into rivers (name, length_km, countries) values ('Duna', 2850, 'DE,AT,SK,HU,HR,RS,RO,BG,MD,UA')
insert into rivers (name, length_km, countries) values ('Tisza', 966, 'UA,RO,HU,SK,RS')
insert into rivers (name, length_km, countries) values ('Dráva', 749, 'IT,AT,SI,HR,HU')
insert into rivers (name, length_km, countries) values ('Rába', 311, 'AT,HU')
insert into rivers (name, length_km, countries) values ('Maros', 761, 'RO,HU')
insert into rivers (name, length_km, countries) values ('Szamos', 418, 'RO,HU')
insert into rivers (name, length_km, countries) values ('Körös', 91, 'HU')
insert into rivers (name, length_km, countries) values ('Zagyva', 179, 'HU')
go

create table #seed (
    n int not null,
    code char(5) not null,
    name univarchar(60) not null,
    river varchar(30) not null,
    lat numeric(9, 4) not null,
    lon numeric(9, 4) not null,
    status varchar(12) not null,
    warn numeric(7, 1) not null,
    alarm numeric(7, 1) not null,
    installed date not null
)
go
insert into #seed values (1, 'DU001', 'Budapest', 'Duna', 47.4979, 19.0402, 'active', 650, 750, '19600401')
insert into #seed values (2, 'DU002', 'Mohács', 'Duna', 45.9928, 18.6830, 'active', 700, 800, '19650601')
insert into #seed values (3, 'DU003', 'Esztergom', 'Duna', 47.7928, 18.7400, 'active', 600, 700, '19720315')
insert into #seed values (4, 'DU004', 'Paks', 'Duna', 46.6230, 18.8570, 'active', 650, 750, '19810901')
insert into #seed values (5, 'TI001', 'Szeged', 'Tisza', 46.2530, 20.1414, 'active', 700, 800, '19580520')
insert into #seed values (6, 'TI002', 'Szolnok', 'Tisza', 47.1621, 20.1825, 'active', 650, 750, '19610701')
insert into #seed values (7, 'TI003', 'Tokaj', 'Tisza', 48.1196, 21.4106, 'active', 600, 700, '19701010')
insert into #seed values (8, 'TI004', 'Vásárosnamény', 'Tisza', 48.1259, 22.3128, 'retired', 550, 650, '19550101')
insert into #seed values (9, 'DR001', 'Barcs', 'Dráva', 45.9600, 17.4580, 'active', 350, 450, '19750401')
insert into #seed values (10, 'DR002', 'Drávaszabolcs', 'Dráva', 45.8040, 18.2080, 'active', 400, 500, '19780801')
insert into #seed values (11, 'RA001', U&'Gy\0151r', 'Rába', 47.6875, 17.6504, 'active', 300, 400, '19680201')
insert into #seed values (12, 'RA002', 'Szentgotthárd', 'Rába', 46.9525, 16.2735, 'active', 250, 350, '19900505')
insert into #seed values (13, 'MA001', 'Makó', 'Maros', 46.2190, 20.4800, 'active', 400, 500, '19660301')
insert into #seed values (14, 'SZ001', 'Csenger', 'Szamos', 47.8350, 22.6800, 'active', 450, 550, '19731111')
insert into #seed values (15, 'KO001', 'Gyula', 'Körös', 46.6460, 21.2810, 'active', 500, 600, '19690707')
insert into #seed values (16, 'ZA001', 'Jásztelek', 'Zagyva', 47.4840, 20.0010, 'active', 350, 450, '19850909')
go

insert into stations (code, name, river_id, latitude, longitude, status, warning_level_cm, alarm_level_cm, installed_on)
select v.code, v.name, r.river_id, v.lat, v.lon, v.status, v.warn, v.alarm, v.installed
from #seed v, rivers r
where r.name = v.river
order by v.n
go
drop table #seed
go

insert into station_contacts (station_id, contact_name, phone)
select station_id, 'Duty officer ' + code, '+36 30 000 ' + right('000' + convert(varchar(4), station_id), 4)
from stations
where status <> 'retired'
go

exec fill_hours 2161
go

-- Hourly readings for 90 days (h = 0 .. 2160, now = 2160): a slow seasonal
-- swing, sine-based pseudo-noise, and a flood wave 20 days ago (6 hours later
-- at each next station) that crosses the warning and alarm levels, so the
-- alert trigger has work to do. Paks stops reporting 10 days ago.
declare @now datetime
select @now = dateadd(hh, datediff(hh, '19000101', getdate()), '19000101')

insert into measurements (station_id, measured_at, water_level, flow_m3s, water_temp_c)
select
    g.station_id,
    g.measured_at,
    g.water_level,
    convert(numeric(9, 2), round(power(convert(float, case when g.water_level > 0 then g.water_level else 0 end) / 100, 1.6)
        * g.length_km / 10, 2)),
    convert(numeric(4, 1), round(11 + 7 * sin((g.h / 24.0e0 + 200) / 365 * 2 * pi()) + sin(g.h * 0.9e0 + g.station_id), 1))
from (
    select
        w.station_id,
        w.length_km,
        w.h,
        dateadd(hh, w.h - 2160, @now) as measured_at,
        convert(numeric(7, 1), round(
              w.warn * 0.55
            + w.warn * 0.2 * sin(w.h / 24.0e0 / 45 * 2 * pi() + w.station_id)
            + w.alarm * 0.6 * exp(-(case when w.x * w.x > 50 then 50 else w.x * w.x end))
            + 7.5 * sin(w.h * 1.7e0 + w.station_id * 3.1e0), 1)) as water_level
    from (
        select
            s.station_id,
            convert(float, r.length_km) as length_km,
            h.h,
            convert(float, s.warning_level_cm) as warn,
            convert(float, s.alarm_level_cm) as alarm,
            convert(float, h.h - 1680 - 6 * s.station_id) / 36 as x
        from stations s, rivers r, hours h
        where r.river_id = s.river_id
          and s.status <> 'retired'
          and not (s.code = 'DU004' and h.h > 1920)
    ) w
) g

insert into maintenance_windows (station_id, starts_at, ends_at, note)
select station_id, dateadd(dd, -10, @now), dateadd(dd, 5, @now), 'Sensor replacement'
from stations where code = 'DU004'

insert into maintenance_windows (station_id, starts_at, ends_at, note)
select station_id, dateadd(dd, -60, @now), dateadd(dd, -58, @now), 'Gauge calibration'
from stations where code = 'TI001'

insert into maintenance_windows (station_id, starts_at, ends_at)
select station_id, dateadd(dd, -45, @now), dateadd(dd, -44, @now)
from stations where code = 'RA001'
go

-- Leaves a row in the audit table through the trigger.
update stations set status = 'maintenance' where code = 'DU004'
go

-- Szeged's alerts were handled; Szentgotthárd's through the view.
exec acknowledge_alerts 'TI001'
go
delete from open_alerts where code = 'RA002'
go

set ansinull on
set arithabort on
set arithignore off
set string_rtruncation on
go

create precomputed result set daily_summary
manual refresh
as
select
    station_id,
    convert(date, measured_at) as day,
    count_big(*) as readings,
    sum(water_level) as level_sum,
    sum(flow_m3s) as flow_sum,
    min(water_level) as min_level,
    max(water_level) as max_level
from hydro.measurements
group by station_id, convert(date, measured_at)
go

set ansinull off
set string_rtruncation off
go

create procedure refresh_daily_summary
as
    exec ('refresh precomputed result set hydro.daily_summary')
go

create proxy_table rivers_remote at 'WDS_LOOPBACK.waterdata.hydro.rivers'
go

update index statistics measurements
go
update index statistics alerts
go

-- Privileges ------------------------------------------------------------------------

grant select on rivers to hydro_readers
grant select on rivers to hydro_reader_role
grant select on stations where status <> 'retired' to hydro_reader_role
grant select on measurements to hydro_reader_role
grant select on alerts to hydro_reader_role
grant select on maintenance_windows to hydro_reader_role
grant select on station_audit to hydro_reader_role
grant select on station_contacts to hydro_reader_role
grant decrypt on station_contacts (phone) to hydro_reader_role
grant select on latest_levels to hydro_reader_role
grant select on open_alerts to hydro_reader_role
grant select on active_stations to hydro_reader_role
grant select on rivers_remote to hydro_reader_role
grant execute on level_status to hydro_reader_role
grant execute on cm_to_m to hydro_reader_role
grant execute on geo_distance_km to hydro_reader_role
grant insert, update, delete on measurements to hydro_writer_role
grant insert, update, delete on alerts to hydro_writer_role
grant execute on acknowledge_alerts to hydro_writer_role
go

setuser
go
