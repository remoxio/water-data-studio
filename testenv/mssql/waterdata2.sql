-- waterdata2: a copy of waterdata that drifted, for comparing databases and
-- the scripts that bring one in line with the other. Restored from a backup
-- of waterdata, so run after waterdata.sql:
--
--   sqlcmd -S localhost -U sa -C -I -b -f 65001 -i waterdata2.sql
--
-- Only in waterdata:   table maintenance_windows; column measurements.water_temp_c;
--                      check rivers_length_check; index stations_name;
--                      statistics measurements_flow_temp; procedure acknowledge_alerts;
--                      trigger stations_audit
-- Only in waterdata2:  table sensors; columns stations.elevation_m, alerts.note;
--                      index alerts_raised_at
-- Different:           rivers.name nvarchar(50) -> (80); stations.name nvarchar(100) -> (60);
--                      rivers.length_km decimal(6,1) -> (7,2);
--                      measurements.flow_m3s decimal(9,2) -> (10,3);
--                      stations.installed_on nullable; stations.status default;
--                      alerts_station_fk no longer cascades; view open_alerts adds
--                      the river; function cm_to_m rounds; the description of
--                      measurements
-- Data:                river Sajó and station SA001 added; ZA001 removed;
--                      DU001 renamed, TI001's levels raised; the last day of
--                      readings missing; DU002's levels on one day 5 cm higher;
--                      Tisza alerts acknowledged; DR001's alerts gone;
--                      station_audit empty; schema_changes logs this script

use master;
go

if db_id(N'waterdata2') is not null
begin
    alter database waterdata2 set single_user with rollback immediate;
    drop database waterdata2;
end;
go

declare @dir nvarchar(400) = cast(serverproperty('InstanceDefaultDataPath') as nvarchar(400));
declare @backup nvarchar(500) = @dir + N'waterdata2-source.bak';
backup database waterdata to disk = @backup with init, copy_only;
declare @sql nvarchar(max) = N'
restore database waterdata2 from disk = N''' + @backup + N''' with
    move N''waterdata'' to N''' + @dir + N'waterdata2.mdf'',
    move N''waterdata_log'' to N''' + @dir + N'waterdata2_log.ldf'',
    move N''waterdata_archive'' to N''' + @dir + N'waterdata2_archive.ndf'',
    move N''waterdata_inmem'' to N''' + @dir + N'waterdata2_inmem'';';
exec (@sql);
-- Service Broker tells databases apart by an identifier the backup copied.
alter database waterdata2 set new_broker with rollback immediate;
go

use waterdata2;
go

-- Data ---------------------------------------------------------------------------

insert into hydro.rivers (name, length_km, countries) values (N'Sajó', 125, N'["SK","HU"]');
insert into hydro.stations
    (code, name, river_id, location, status, warning_level_cm, alarm_level_cm, installed_on)
select 'SA001', N'Miskolc', river_id, geography::Point(48.1035, 20.7784, 4326), 'active', 300, 400, '1992-04-01'
from hydro.rivers where name = N'Sajó';
update hydro.stations set name = N'Budapest-Vigadó tér' where code = 'DU001';
update hydro.stations set warning_level_cm = 720, alarm_level_cm = 820 where code = 'TI001';
delete from hydro.stations where code = 'ZA001';

delete from hydro.measurements
where measured_at >= dateadd(day, -1, (select max(measured_at) from hydro.measurements));
update hydro.measurements set level = level + 5
where station_id = (select station_id from hydro.stations where code = 'DU002')
  and convert(date, measured_at) = dateadd(day, 30, (select convert(date, min(measured_at)) from hydro.measurements));

update hydro.alerts set acknowledged = 1
where station_id in (select station_id from hydro.stations where code like 'TI%');
delete from hydro.alerts where station_id = (select station_id from hydro.stations where code = 'DR001');
delete from hydro.station_audit;
go

-- Schema -------------------------------------------------------------------------

drop table hydro.maintenance_windows;

create table hydro.sensors (
    sensor_id int identity constraint sensors_pk primary key,
    station_id int not null
        constraint sensors_station_fk references hydro.stations on delete cascade,
    kind varchar(20) not null
        constraint sensors_kind_check check (kind in ('level', 'flow', 'temperature', 'rain')),
    serial_no varchar(40) not null constraint sensors_serial_no_key unique,
    installed_on date null
);
exec sys.sp_addextendedproperty N'MS_Description', N'Instruments at the stations',
    N'SCHEMA', N'hydro', N'TABLE', N'sensors';
insert into hydro.sensors (station_id, kind, serial_no, installed_on)
select s.station_id, k.kind, s.code + '-' + upper(left(k.kind, 1)), s.installed_on
from hydro.stations s cross join (values ('level'), ('flow')) as k (kind)
where s.status = 'active';
go

drop statistics hydro.measurements.measurements_flow_temp;
alter table hydro.measurements drop column water_temp_c;
alter table hydro.stations add elevation_m decimal(6, 1) null;
alter table hydro.alerts add note nvarchar(200) null;
go

-- What depends on the columns that change type goes and comes back.
drop index stations_name on hydro.stations;
drop view hydro.station_day_totals;
drop index measurements_columnstore on hydro.measurements;
alter table hydro.measurements drop constraint measurements_flow_check;
alter table hydro.rivers drop constraint rivers_name_key;
alter table hydro.rivers drop constraint rivers_length_check;

alter table hydro.rivers alter column name nvarchar(80) not null;
alter table hydro.stations alter column name nvarchar(60) not null;
alter table hydro.rivers alter column length_km decimal(7, 2) not null;
alter table hydro.measurements alter column flow_m3s decimal(10, 3) null;

alter table hydro.rivers add constraint rivers_name_key unique (name);
alter table hydro.measurements add constraint measurements_flow_check check (flow_m3s >= 0);
create nonclustered columnstore index measurements_columnstore
    on hydro.measurements (station_id, measured_at, level, flow_m3s);
go

create view hydro.station_day_totals
with schemabinding
as
select
    m.station_id,
    convert(date, m.measured_at) as day,
    count_big(*) as readings,
    sum(m.level) as level_sum,
    sum(isnull(m.flow_m3s, 0)) as flow_sum
from hydro.measurements m
group by m.station_id, convert(date, m.measured_at);
go

create unique clustered index station_day_totals_key on hydro.station_day_totals (station_id, day);

alter table hydro.stations alter column installed_on date null;
alter table hydro.stations drop constraint stations_status_default;
alter table hydro.stations add constraint stations_status_default default 'maintenance' for status;
alter table hydro.alerts drop constraint alerts_station_fk;
alter table hydro.alerts add constraint alerts_station_fk
    foreign key (station_id) references hydro.stations (station_id);

create index alerts_raised_at on hydro.alerts (raised_at);
go

alter view hydro.open_alerts
as
select a.alert_no, s.code, s.name as station, r.name as river, a.raised_at, a.level, a.water_level
from hydro.alerts a
join hydro.stations s on s.station_id = a.station_id
join hydro.rivers r on r.river_id = s.river_id
where a.acknowledged = 0;
go

alter function hydro.cm_to_m (@cm decimal(9, 1))
returns decimal(9, 3)
with schemabinding, returns null on null input
as
begin
    return round(@cm / 100, 2);
end;
go

drop procedure hydro.acknowledge_alerts;
drop trigger hydro.stations_audit;
exec sys.sp_updateextendedproperty N'MS_Description', N'Hourly readings, the last day not loaded yet',
    N'SCHEMA', N'hydro', N'TABLE', N'measurements';
go
