-- waterdata2: a copy of waterdata that drifted, for comparing databases and
-- the scripts that bring one in line with the other. load-sample.sh copies
-- waterdata into waterdata2 with mysqldump; this script then changes it.
--
-- Only in waterdata:   table maintenance_windows; column measurements.water_temp_c;
--                      check rivers_length_positive; index stations_name;
--                      procedure acknowledge_alerts; triggers station_audit_update,
--                      station_audit_delete
-- Only in waterdata2:  table sensors; columns stations.elevation_m, alerts.note;
--                      index alerts_raised_at
-- Different:           rivers.name varchar(60) -> (80); stations.name varchar(60) -> (40);
--                      rivers.length_km decimal(6,1) -> (7,2);
--                      measurements.flow_m3s decimal(9,2) -> (10,3);
--                      stations.installed_on nullable; stations.status default;
--                      alerts_station no longer cascades; view open_alerts adds the
--                      river; function cm_to_m rounds; the comment on measurements;
--                      station_audit in its own file, not tablespace hydro_ts
-- Data:                river Sajó and station SA001 added; ZA001 removed;
--                      DU001 renamed, TI001's levels raised; the last day of
--                      readings missing; DU002's levels on one day 5 cm higher;
--                      Tisza alerts acknowledged; DR001's alerts gone;
--                      station_audit empty; daily_summary refreshed

use waterdata2;

-- Data ------------------------------------------------------------------------

insert into rivers (name, length_km, countries) values ('Sajó', 125, json_array('SK', 'HU'));
insert into stations (code, name, river_id, location, status, warning_level_cm, alarm_level_cm, installed_on)
select 'SA001', 'Miskolc', river_id, st_pointfromtext('POINT(20.7784 48.1035)', 4326, 'axis-order=long-lat'),
       'active', 300, 400, date '1992-04-01'
from rivers where name = 'Sajó';
update stations set name = 'Budapest-Vigadó tér' where code = 'DU001';
update stations set warning_level_cm = 720, alarm_level_cm = 820 where code = 'TI001';
delete from stations where code = 'ZA001';

set @last = (select max(measured_at) from measurements);
delete from measurements where measured_at >= @last - interval 1 day;
set @day = (select date(min(measured_at)) + interval 30 day from measurements);
update measurements set level = level + 5
where station_id = (select station_id from stations where code = 'DU002') and measured_on = @day;

update alerts set acknowledged = true
where station_id in (select station_id from stations where code like 'TI%');
delete from alerts where station_id = (select station_id from stations where code = 'DR001');
delete from station_audit;
call refresh_daily_summary();

-- Schema ----------------------------------------------------------------------

drop table maintenance_windows;

create table sensors (
    sensor_id int not null auto_increment primary key,
    station_id int not null,
    kind varchar(20) not null,
    serial_no varchar(40) not null,
    installed_on date,
    constraint sensors_serial_no unique (serial_no),
    constraint sensors_kind check (kind in ('level', 'flow', 'temperature', 'rain')),
    constraint sensors_station foreign key (station_id) references stations (station_id) on delete cascade
) comment = 'Instruments at the stations';
insert into sensors (station_id, kind, serial_no, installed_on)
select s.station_id, k.kind, concat(convert(s.code using utf8mb4), '-', upper(left(k.kind, 1))), s.installed_on
from stations s cross join (select 'level' as kind union all select 'flow') as k
where s.status = 'active';

analyze table measurements drop histogram on water_temp_c;
alter table measurements drop column water_temp_c;
alter table stations add column elevation_m decimal(6, 1) null;
alter table alerts add column note varchar(200) null;

alter table stations drop index stations_name;
alter table rivers drop check rivers_length_positive;
alter table rivers modify name varchar(80) not null;
alter table stations modify name varchar(40) not null;
alter table rivers modify length_km decimal(7, 2) not null;
alter table measurements modify flow_m3s decimal(10, 3);

alter table stations modify installed_on date null;
alter table stations alter column status set default 'maintenance';
alter table alerts drop foreign key alerts_station;
alter table alerts add constraint alerts_station foreign key (station_id) references stations (station_id);
create index alerts_raised_at on alerts (raised_at);

create or replace sql security invoker view open_alerts as
select a.alert_no, s.code, s.name as station, r.name as river, a.raised_at, a.level, a.water_level
from alerts a
join stations s using (station_id)
join rivers r using (river_id)
where not a.acknowledged;

drop function cm_to_m;
create function cm_to_m(cm decimal(9, 1))
returns decimal(10, 3)
deterministic no sql
return round(cm / 100, 2);

drop procedure acknowledge_alerts;
drop trigger station_audit_update;
drop trigger station_audit_delete;
alter table measurements comment = 'Hourly readings, the last day not loaded yet';
-- waterdata's script drops hydro_ts, which must be empty then.
alter table station_audit tablespace innodb_file_per_table;

grant select, show view on waterdata2.* to hydro_readers;
