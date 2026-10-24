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

create table station_photos (
    station_id int not null,
    taken_on date not null,
    photo image not null,
    caption univarchar(100) null,
    constraint station_photos_pk primary key clustered (station_id),
    constraint station_photos_station_fk foreign key (station_id) references stations (station_id)
)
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

-- Photos of the staff gauges, PNG in a binary column.
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-09-18',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001414944415478DAED98C16D833014863F4796B8C20215F20ADDA0EA0A5D212B70AD7A638B8E901132096203726C5A0972410E2676C0AF55A422FB601E967FFBF97F7EEF17A867E46D470247356DAD865D29DDB981BE15827BDB09C0EDA47F28DBBDF3D8FA25E90018C6D74EB2B3721E0FBDDBF90920BF37750F7C7FFAC06AD9EBAF77F8F0BB5D80CAC529592C4DCD2AEA1078B19DEB5400A3C05955B109B6B514683CE07245F5B5CAA2E7A38690746415B52B49DA75645CC4BBC2B96626677AEE4A60051326CC048F6716D88E56D62BD8FCCBBBAD5ED721DFACF5738806032F2D3C1DFF2E31E2D876E39EAAA7AC0C7558910C9A25F3B9FA462223CC142A49A8869325F18E59DE8C6A0075653FCA4CA112846A4D4A794D2D4E298A9455F1A15A975223CB43371DD5517934B155B181BF15ABB4B997821BFF27B028A540A9FD2FCE7C014FF055D8250072A90000000049454E44AE426082,
       'Staff gauge at Budapest'
from stations where code = 'DU001'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-10-02',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001334944415478DAED58CB0DC2300C7DA92271250BA02A2BB00162055660855EE1D81BA330029354D9A01CA9900A074493D01462231510C921B1ACBED8B1FDF2A99883DF322430A949DAE7AD81E65A6E0D5071C1A6EBE8E0D6E9C78DB6F186DF2D929A8EB9D41CCB536F18AFB6D7009A1D2038E0D306D8BA5E33DC562CB727054AA1986B6ECAB40192C093A2E057D837455B72813A00CE4D84B779C87296DF666CCD506D5BE003D81E42597086A6848FEDC0BEB63F831E0E981E5C9E7E11EDBED1E854E94FD5B658C621579D74DE93C1001606981DBE8418B468FB794FBB276F1BAA0188E973F1CE1FAB95BD739320A6547152753976417C22E63DAD0400E79A421253AA18A98AA15450946C4A412556D153154729659F54562B493C7264A1FEE16F45A6DD273F115C859FC02C4A0142ACDF58F31519235413428707EE0000000049454E44AE426082,
       'Staff gauge at Mohács'
from stations where code = 'DU002'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-03-11',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A63010000013D4944415478DAED584B0E8230107D439AB0850B98A657F006C62B7805AFC0D6B8E3161EC1237812C20D70E9270117225268B11D1317D82EDAE9E74DA76F3A9D002DC12F1102D8AB88C9D90291E4EE5C0075C904D75DC50097BDFAA76CD75A33A74B5259A79AB6AD383B93D6FCF46E276700485EDD2D80DBC1154CBAD5971DB077373B0528618764DAEFC419721FB056AE797800BDC0719661166C0B2E5019C0B274B0569A768EE453A3394DC419723DFD08DD90568951C335C7207589A129160DCA4E98B21E4F7D607B328B4EBB4AFDDFDDA6B5DBBA4D27DD8FDE6000AB12589CBE605BF77B783D79CF50852E215A4589E15A314A871E627015C755CDB923714294A3510100F466DF4B0CAE62B8CA25A48CA2608714D21055FEAE720BA996E5A6EA8F0AAF38EAC994CEF46FC52837D75C7061FE0466851440B4FDE2CC0F3EB055D8422A829F0000000049454E44AE426082,
       'Staff gauge at Esztergom'
from stations where code = 'DU003'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-04-27',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001404944415478DAED58C18D8330109C8D56E20B0D44C82D5C07A7B4702DA405BED1FDE8E24A4809A904D101795E7212E4831CEC6087DD3B453A643FECC1F2D8CBAC7757406FD0B70D1259D4D87D6CB029B5273740DF2AC9BDED14E476D2BF54EDDE19567C49BA3B1EC6B1D39C4CCEF0D2BB9D9F01200F2CDD03B87E05C914B5FAFB007C46CC2E00CAD5215944966615EA2839D62E754A80227256555885DAAC259A1972B920F1DAA2C2FEAC41A86A64156AB71AB16BC8B8C9EC0E971A5E2563DF94C00E262C9809BE9E79A2B6A4A87A64F32FEF36ED96313F2CFA398AC900DE5B607BFABBC090A9EDFA3D654F5D1AEA60EB631096F0D7F2437514C0E42A8DAB86B3153102CB87590600BAAB2F82C9550A572D09A959C8EA904291A24AEEAA652135AA3C74D35916C5D10453B196BF15CF6A73AF2537F39FC0AA900288F6BF78E71B10A355D8EC3394E60000000049454E44AE426082,
       'Staff gauge at Paks'
from stations where code = 'DU004'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-11-05',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C40000012A4944415478DAED57CD0DC22014FEB0C433AEA00B34C1013CB8822B7400A7F0E8B95338400F1DC1090C0B18BD5A6BF5A0A96D410BCFA4FE415278217CBCE67DEF7B0093A0B71E3CD8A971EB9585C290EAB950C0860A5665E70E2E2A7DB7D156B5E1CB9364E7B4FCBCA37816B5A1CBDC664004E0B8220943EC0F4B604EFB6D265EA18AF5A388AC6764B12F804EE09F8936A702A5011CAEDB714168F21C84D71D4F6B73B411DF810DF0FD8E101877C862D4B125B83EABEF201F07ECE1C524902DD1D69D5A5325DF95DB6C66879C96569E3A6758028C04B0551F220CFB68EF35DE7DF5A495A104009F3C37C768AE650B7BAAC4F5F354BD46559E96727F628EB5594F55D754D948CA687AAABAA5CA4E52B723364FAAB3FF4815777B84322A78A03FB5A6544901DC812ABD5D00327F5E9B0DF37D9C0000000049454E44AE426082,
       'Staff gauge at Szeged'
from stations where code = 'TI001'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-02-20',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001364944415478DAED57C10D8230147D15E2B9AEA00B90D4013CB8822B30805378F4CC140EC0811198C07401835715D183A6026DA1AD8644ED4F687F7E78FDE4BFFF4A4B18DC6D040FB6B2B0E6571C53D7CC1507F6AE602E067B70551B87AD366F4C3FDD24452B702B5C32D3C634646F93DAA8B41580CB4E230C7AECFEEAD31658EB3E9B5060E22C49D20D1DC748F4E01E3B277E03B4028FE3183F51EDD015C814E028EFC705912A73103D56BCE6DADE16C016F8754608942B9C1334B102DC8CCA2B307DC1B4079380F5545B4E6A4C15FBCADE262B33E4527865669D3905661438F0CF09C3BCDA478977BF7BBA6D43298070D1EDCED17E976CCCA9A28FC753F51E55652614DBE1CEA5A8A76A68AA4C24A5743D55C3526526A9E75FB24CEBD17FA4CAE24C722BDA173E0BB07CEB224B574901A10555B2DD01339F6089106828180000000049454E44AE426082,
       'Staff gauge at Szolnok'
from stations where code = 'TI002'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-05-08',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001374944415478DAED57C1ADC2300C7DA115E774032416A81406E0C00AACD001988223E74EC1003D300213A02E80CA157E7FE14009B4096D6CA41E20961A5B695E1CF9C5AE2B14F83282079324EC5F72C068C2F57C00AA9C09AEF4C000E72FE3A0D1AE1AEA4B2E49D1FDFE5AEB82E35934D4A0775B9E0040025802F8DB92C0420FE70DB0221E3B028464A76454EB7182940C7EC825F50590041E2709BE22DA2117A82CE078DF8F0B629BE720BEEFF8BFB7471BE913D8023F7B84C0BAC3254513ABC1CD597307F53E606F1B9340F544DB74EA4C95FABDBB2D966EEB16DA2A77E46367C05402C79C19ED93C1BBAF9EBC32940108E7DDE60CEDB562ED4E95BC3F9EAACFA82A773AE93ACC9931EBA91A9A2A9794B29A9EAA61A9724BA9FA435766AFB3BF4815A127B916ED7F4A0238327B920537A5809040952937A0C45FA63CB4AF0B0000000049454E44AE426082,
       'Staff gauge at Tokaj'
from stations where code = 'TI003'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-08-30',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E855B9C3609648288C96C828283C3C3C1E325A6D919324000001404944415478DAED58518A8330107D8981FEEA0DC41308B99357F077E99FB7E8850A3D41F006DDCF7561B3FBA1B5D12435198A2C9201CD30CCCB849979499449D0852381A344386C0ABCA4465680EE89603DBF08E0DE78EF9A6DBD188ED924F795E1771AEF94C86C31ECDADBF92700E4B66B03E0FBF21ACC7CABFEFA00CE5BCB2E0096932959B85D4F2DBA6DB047862E6D8051E053DBE210D91654A07480EBDB362EAB5D91B37A9CF1E7E6EDED19B8023FEF08997386A1C3123B8397567B06E94F98F76292C98D6CDB41834B25536FEF488C22CA9D15FF23DBAC09A7EF28066142235F81B21F9FF76E430A785C38BD6A89B5EF04AE9ED345A8E9A0A3944AF773125FA8A5651500C08DECC7A8A95484528550CAA90A32A5502556C5972A8C525396B532AD228A4786CEAB43FDADF0C5A9D6DFE41160654726530AE0A1E7B353FE00C1E75AD7FC01DB340000000049454E44AE426082,
       'Staff gauge at Barcs'
from stations where code = 'DR001'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-01-15',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E873AA8C609648467D5FC828283C3C3C1E325AD770E679000001294944415478DAED58410E8320101C90A4D7FA03E30B4CF853BFE0B53D7AEBC79AF802E20F7AAD87D21EB48A8215B689495B36113684D99581010293A01B4704079908E9ACC0336A6605E88608D64341003746B929DB7A527DF522B9FAF67CF4F59592994DAA4DD77609A03DEF69E0DB1138B10FD8667B22785796F431B755DC00FF936D41054A07B8A8D77149E1CA9C145DC47BED661BD5089C81C73B42E28CD056986207F0B4D58E2097095BBC982472856D3BA9F754C9B8B63714461AB66FA73FC0363BF86BBF33436DBEBF7D01B2A6FBAC312BE075AF5C7433CCFBF6E07C0C17E0C6838E7262E86620F18D9B59AD0200B8C17E881BA78A30553E9272BA822C29E45155E153E527A99E65ADCC5611A423C3E7F93FBC56F07CF6641002567666B2A400EE7BC43AED099EC7599FE0B29F930000000049454E44AE426082,
       U&'Staff gauge at Gy\0151r'
from stations where code = 'RA001'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-06-03',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E8AA967D6096487D6950C828283C3C3C1E325A1EB04609000001404944415478DAED58416AC330101CC9825CDD1F18BFC0A03FE50BBE96DEFC8B7C28901718FD203D3681AA3DC8D8B22527AB0D98B4D182E54178B46277672D2434F82691C949A6DCCB1AD45CCFD6003D976CC6219D6C318DDB467BD8B0799522394FF8E7CCF15C3A5C6E5FDB02D3B86E7B00D743288CF293B0EBAF77E023B26D51026F6C490A0275D7A28B922976E972034C22EFDA16FF22DA8A4BD4117273BACF2B9A98E7A2712B7E9F566B7B242EC8D319A188AE70E930E78EE4F96CB8825E0FD8EAC1A4D077A21D3A25A74AE7DADE501869ED7ADEA21F8AB6D8D315E8CCAB796AAA8E4065DCF3446DA80720ABDBB0C2F2DB81EC9D5A1360FED1715265CD18C41BB00A661500482FFA2930A78A912A8AA4A250B125853AAB2A3D5534490D51B6BD3FAB9274E46159FFF5DB0A929F7A793590400EAF33145B5280A4FEDCA3F60BDBE55A36AD6A58B00000000049454E44AE426082,
       'Staff gauge at Makó'
from stations where code = 'MA001'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-12-09',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E88C9BAA6096485F6E7DC828283C3C3C1E325A51FBE4CF0000013C4944415478DAED58CB8D8330107D369672251D202A40724F69816BB437BAD886564A05C81D648F9B95D69B0388F807F1CC8103F2489891CDF3586FFCCCC842836F12054C32B53E640D5A6E646B80910B364B43075BA7DD976DE3BD8EB549EEDBE3FF774EE4DA7BEDB9B785D34E7601F0FB99278CFA3B58F5CF15F8C85CB6A881335B9222809E7A0CD9E0D01E43390049E053DFE3106C2B2E5027C0DDED3DAEEA5291AB6E9AF1EF96661BC30B18805F3542959CE131C0C72E60BF379E41AF13B65A9854FA0DDB71D0EC54E9B2B77714C699F4B97F1C8B4BBE882673B66D2EDB5F4063A6E728B5E7084036DB6E83F0DB19EC54A804B7FCE838A9B2662171C36DA25E0500D2619FE2965431529523A9A4ABD892425B54454F559EA46696EDE8F62A928E1C5FB647BCAD88E2B4E13500011C5F5D28B6A400995B1924ED09393959416CFB03970000000049454E44AE426082,
       'Staff gauge at Csenger'
from stations where code = 'SZ001'
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-03-24',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E89BA0736096486E7346C828283C3C3C1E325A212CAC08000001324944415478DAED984B0E82301086FF96266EF506841390F44E5C81AD71C7293C91892720DC4097626275518422453BB3201ADB8476D2F4EB9479C0A44283DF24224C6A8A4CD4902957730D9886099BBE63C08DD32F6A6D331A7E35484EA4E5F76E3C71348BD1B0546C1700AEFB3300ACC9F0650BEC84736AFAB1378058D38FBD2A51599AF1CE6D153F8024785596FC08FB266B2B2EA83D707EFCCC25B94F7392DB1D6FC7D9D8EEC11778A81112EF0E6D8531DBC3E3D9E90E7ADE60B38549A23F587BAA34D8553AC6F672B028C2F3C03627F2420D7600D2C63EB1F6B445E1B3A49C1553BCAEEDE06CD88E20C61F1DC755A6E98DF8464C27B30A00A4637D8A185DC57055484A7945C54E296431ABE8AE0A4BA9CECAA6766715298F1C5966FF705B21B3E1B6800CD753CDEC9402646859E16D0FF46F58285A7AE0230000000049454E44AE426082,
       'Staff gauge at Gyula'
from stations where code = 'KO001'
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
