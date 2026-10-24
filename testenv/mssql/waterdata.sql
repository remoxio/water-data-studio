-- Water Data Studio sample database for SQL Server 2022: river gauging on
-- Hungarian rivers, the same domain as postgres/waterdata.sql. Every run
-- re-creates the `waterdata` database and the server objects it owns
-- (login, server role, credential, audits, server trigger, linked server,
-- Agent job).
-- Run with testenv/mssql/load-sample.sh.
--
-- Object types:
--   server:   login, server role, credential, server audit and server audit
--             specification, server DDL trigger, linked server, SQL Agent job
--             with schedule
--   database: filegroups (incl. memory-optimized), schemas, users (with and
--             without login), database roles, application role, master key,
--             certificate, asymmetric and symmetric keys, database scoped
--             credential, database audit specification, partition function
--             and scheme, full-text catalog, full-text stoplist, search
--             property list, Service Broker message type, contract, queues,
--             services, route, remote service binding and broker priority,
--             event notification, Always Encrypted column master key and
--             column encryption key, database DDL trigger, plan guide,
--             extended properties
--   schema:   tables (graph node and edge, system-versioned temporal with its
--             history table, partitioned, memory-optimized, append-only
--             ledger, clustered columnstore), computed columns, constraints
--             (primary key, foreign key, unique, check, default, edge),
--             indexes (clustered, nonclustered, unique, filtered, included
--             columns, columnstore, XML, spatial, hash, indexed view),
--             statistics, views (indexed, WITH CHECK OPTION), DML triggers
--             (AFTER, INSTEAD OF), procedures (incl. natively compiled,
--             table-valued parameter, signed), functions (scalar, inline and
--             multi-statement table-valued), sequence, synonym, alias types,
--             table type, XML schema collection, legacy rule and default,
--             security policy (row-level security), dynamic data masking,
--             sensitivity classification

:on error exit
set nocount on;
set ansi_nulls, ansi_padding, ansi_warnings, arithabort, concat_null_yields_null, quoted_identifier on;
set numeric_roundabort off;
go

use master;
go

if db_id(N'waterdata') is not null
begin
    alter database waterdata set single_user with rollback immediate;
    drop database waterdata;
end;

if exists (select * from sys.server_triggers where name = N'waterdata_login_changes')
    drop trigger waterdata_login_changes on all server;

declare @kill nvarchar(max) = N'';
select @kill += N'kill ' + cast(session_id as nvarchar(10)) + N';'
from sys.dm_exec_sessions
where login_name = N'waterdata_analyst';
exec (@kill);

if suser_id(N'waterdata_analyst') is not null
    drop login waterdata_analyst;
if exists (select * from sys.server_principals where name = N'waterdata_monitors' and type = 'R')
    drop server role waterdata_monitors;
if exists (select * from sys.credentials where name = N'waterdata_archive')
    drop credential waterdata_archive;
if exists (select * from sys.server_audit_specifications where name = N'waterdata_failed_logins')
begin
    alter server audit specification waterdata_failed_logins with (state = off);
    drop server audit specification waterdata_failed_logins;
end;
if exists (select * from sys.server_audits where name = N'waterdata_audit')
begin
    alter server audit waterdata_audit with (state = off);
    drop server audit waterdata_audit;
end;
if exists (select * from sys.servers where name = N'WATERDATA_LOOPBACK')
    exec sp_dropserver N'WATERDATA_LOOPBACK', N'droplogins';
if exists (select * from msdb.dbo.sysjobs where name = N'waterdata - refresh daily summary')
    exec msdb.dbo.sp_delete_job @job_name = N'waterdata - refresh daily summary';
go

create database waterdata;
go

alter database waterdata set recovery simple;
alter database waterdata set enable_broker with rollback immediate;

declare @dir nvarchar(400) = cast(serverproperty('InstanceDefaultDataPath') as nvarchar(400));
declare @sql nvarchar(max) = N'
alter database waterdata add filegroup waterdata_archive;
alter database waterdata add file (name = N''waterdata_archive'', filename = N''' + @dir + N'waterdata_archive.ndf'', size = 16MB)
    to filegroup waterdata_archive;
alter database waterdata add filegroup waterdata_inmem contains memory_optimized_data;
alter database waterdata add file (name = N''waterdata_inmem'', filename = N''' + @dir + N'waterdata_inmem'')
    to filegroup waterdata_inmem;';
exec (@sql);
go

-- Server-level objects ------------------------------------------------------

create login waterdata_analyst
    with password = N'Wds_Test_2026', default_database = waterdata, check_policy = off;

create server role waterdata_monitors;
grant view server state to waterdata_monitors;
alter server role waterdata_monitors add member waterdata_analyst;

create server audit waterdata_audit
    to file (filepath = N'/var/opt/mssql/log/', maxsize = 10 mb, max_rollover_files = 2)
    with (on_failure = continue);
create server audit specification waterdata_failed_logins
    for server audit waterdata_audit
    add (failed_login_group)
    with (state = off);

create credential waterdata_archive
    with identity = N'hydro_archive', secret = N'sample-not-a-real-secret';

exec sp_addlinkedserver
    @server = N'WATERDATA_LOOPBACK', @srvproduct = N'', @provider = N'MSOLEDBSQL',
    @datasrc = N'localhost', @catalog = N'waterdata';

exec msdb.dbo.sp_add_job
    @job_name = N'waterdata - refresh daily summary',
    @description = N'Recomputes hydro.daily_summary every night.',
    @owner_login_name = N'sa';
exec msdb.dbo.sp_add_jobstep
    @job_name = N'waterdata - refresh daily summary', @step_name = N'refresh',
    @subsystem = N'TSQL', @database_name = N'waterdata',
    @command = N'exec hydro.refresh_daily_summary;';
exec msdb.dbo.sp_add_jobschedule
    @job_name = N'waterdata - refresh daily summary', @name = N'waterdata nightly',
    @freq_type = 4, @freq_interval = 1, @active_start_time = 20000;
exec msdb.dbo.sp_add_jobserver @job_name = N'waterdata - refresh daily summary';
go

-- Logs login changes into the sample while it exists and is usable.
create trigger waterdata_login_changes on all server
for ddl_login_events
as
begin
    set nocount on;
    if databasepropertyex(N'waterdata', 'Status') = N'ONLINE'
       and databasepropertyex(N'waterdata', 'UserAccess') = N'MULTI_USER'
       and has_perms_by_name(N'waterdata.hydro.schema_changes', N'OBJECT', N'INSERT') = 1
    begin
        declare @e xml = eventdata();
        insert into waterdata.hydro.schema_changes (event_type, object_name, command)
        values (
            @e.value('(/EVENT_INSTANCE/EventType)[1]', 'nvarchar(64)'),
            @e.value('(/EVENT_INSTANCE/ObjectName)[1]', 'nvarchar(128)'),
            @e.value('(/EVENT_INSTANCE/TSQLCommand/CommandText)[1]', 'nvarchar(max)'));
    end;
end;
go

use waterdata;
go

-- Schemas, types --------------------------------------------------------------

create schema hydro;
go
create schema history;
go

exec sys.sp_addextendedproperty N'MS_Description', N'River gauging: stations, water levels, flows and alerts',
    N'SCHEMA', N'hydro';
exec sys.sp_addextendedproperty N'MS_Description', N'Row versions of system-versioned tables',
    N'SCHEMA', N'history';

create type hydro.station_code from char(5) not null;
create type hydro.level_cm from decimal(7, 1) not null;
exec sys.sp_addextendedproperty N'MS_Description', N'Water level in centimetres above the gauge zero',
    N'SCHEMA', N'hydro', N'TYPE', N'level_cm';

create type hydro.reading_list as table (
    station_code char(5) not null,
    measured_at datetime2(0) not null,
    level decimal(7, 1) not null,
    flow_m3s decimal(9, 2) null,
    primary key (station_code, measured_at)
);
go

create rule hydro.station_code_rule as @code like '[A-Z][A-Z][0-9][0-9][0-9]';
go
create rule hydro.level_cm_rule as @level between -500 and 2000;
go
create default hydro.no_note as N'(no note)';
go

exec sp_bindrule N'hydro.station_code_rule', N'hydro.station_code';
exec sp_bindrule N'hydro.level_cm_rule', N'hydro.level_cm';
go

create xml schema collection hydro.station_equipment as N'
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
           targetNamespace="urn:waterdata:equipment"
           xmlns="urn:waterdata:equipment"
           elementFormDefault="qualified">
  <xs:element name="equipment">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="sensor" maxOccurs="unbounded">
          <xs:complexType>
            <xs:attribute name="kind" type="xs:string" use="required"/>
            <xs:attribute name="installed" type="xs:int"/>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
      <xs:attribute name="telemetry" type="xs:boolean" use="required"/>
    </xs:complexType>
  </xs:element>
</xs:schema>';
go

-- Sequences, partitioning -------------------------------------------------------

create sequence hydro.alert_number_seq as int start with 1000;

declare @month datetime2(0) = datetrunc(month, sysutcdatetime());
declare @bounds nvarchar(max) = (
    select string_agg(N'''' + convert(nchar(10), dateadd(month, value, @month), 23) + N'''', N', ')
           within group (order by value)
    from generate_series(-3, 1));
exec (N'create partition function hydro_by_month (datetime2(0)) as range right for values (' + @bounds + N');');
create partition scheme hydro_by_month_scheme
    as partition hydro_by_month
    to (waterdata_archive, waterdata_archive, [primary], [primary], [primary], [primary]);
go

-- Tables and constraints ----------------------------------------------------------

create table hydro.rivers (
    river_id int identity constraint rivers_pk primary key,
    name nvarchar(50) not null constraint rivers_name_key unique,
    length_km decimal(6, 1) not null constraint rivers_length_check check (length_km > 0),
    countries nvarchar(100) not null constraint rivers_countries_json check (isjson(countries) = 1)
) as node;

create table hydro.flows_into (
    confluence_rkm decimal(6, 1) null,
    constraint flows_into_rivers connection (hydro.rivers to hydro.rivers) on delete cascade
) as edge;

create table hydro.stations (
    station_id int identity constraint stations_pk primary key clustered,
    code hydro.station_code constraint stations_code_key unique,
    name nvarchar(100) not null,
    river_id int not null constraint stations_river_fk references hydro.rivers (river_id),
    location geography not null,
    status varchar(12) not null
        constraint stations_status_default default 'active'
        constraint stations_status_check check (status in ('active', 'maintenance', 'retired')),
    warning_level_cm hydro.level_cm,
    alarm_level_cm hydro.level_cm,
    installed_on date not null,
    equipment xml (document hydro.station_equipment) null,
    river_code as cast(left(code, 2) as char(2)) persisted,
    valid_from datetime2(0) generated always as row start hidden not null,
    valid_to datetime2(0) generated always as row end hidden not null,
    period for system_time (valid_from, valid_to),
    constraint alarm_above_warning check (alarm_level_cm > warning_level_cm)
) with (system_versioning = on (history_table = history.stations_history));

exec sys.sp_addextendedproperty N'MS_Description', N'Two letters for the river, three digits',
    N'SCHEMA', N'hydro', N'TABLE', N'stations', N'COLUMN', N'code';

create table hydro.measurements (
    measurement_id bigint identity not null,
    station_id int not null
        constraint measurements_station_fk references hydro.stations on delete cascade,
    measured_at datetime2(0) not null,
    level hydro.level_cm,
    flow_m3s decimal(9, 2) null constraint measurements_flow_check check (flow_m3s >= 0),
    water_temp_c decimal(4, 1) null,
    level_m as cast(level / 100 as decimal(7, 3)) persisted,
    constraint measurements_pk primary key nonclustered (measurement_id) on [primary],
    constraint one_reading_per_hour unique clustered (measured_at, station_id)
) on hydro_by_month_scheme (measured_at);

exec sys.sp_addextendedproperty N'MS_Description', N'Hourly readings of every station',
    N'SCHEMA', N'hydro', N'TABLE', N'measurements';

create table hydro.alerts (
    alert_no int not null
        constraint alerts_no_default default (next value for hydro.alert_number_seq)
        constraint alerts_pk primary key,
    station_id int not null
        constraint alerts_station_fk references hydro.stations on delete cascade,
    raised_at datetime2(0) not null,
    level varchar(6) not null
        constraint alerts_level_check check (level in ('green', 'yellow', 'orange', 'red')),
    water_level hydro.level_cm,
    acknowledged bit not null constraint alerts_acknowledged_default default 0
);

create table hydro.maintenance_windows (
    window_id int identity constraint maintenance_windows_pk primary key,
    station_id int not null
        constraint maintenance_windows_station_fk references hydro.stations,
    starts_at datetime2(0) not null,
    ends_at datetime2(0) not null,
    note nvarchar(200) null,
    constraint maintenance_windows_period check (ends_at > starts_at)
);
exec sp_bindefault N'hydro.no_note', N'hydro.maintenance_windows.note';

create table hydro.station_photos (
    station_id int constraint station_photos_pk primary key
        constraint station_photos_station_fk references hydro.stations on delete cascade,
    taken_on date not null,
    photo varbinary(max) not null,
    caption nvarchar(100) null
);

create table hydro.station_audit (
    audit_id bigint identity constraint station_audit_pk primary key,
    station_id int not null,
    changed_at datetime2(0) not null constraint station_audit_changed_at_default default sysutcdatetime(),
    changed_by nvarchar(128) masked with (function = 'default()') not null
        constraint station_audit_changed_by_default default suser_sname(),
    old_row nvarchar(max) null constraint station_audit_old_row_json check (isjson(old_row) = 1),
    new_row nvarchar(max) null constraint station_audit_new_row_json check (isjson(new_row) = 1)
);

create table hydro.gauge_calibrations (
    calibration_id int identity constraint gauge_calibrations_pk primary key,
    station_id int not null,
    calibrated_at datetime2(0) not null,
    zero_offset_cm decimal(5, 1) not null,
    technician nvarchar(60) not null
) with (ledger = on (append_only = on));

create table hydro.live_readings (
    station_id int not null
        constraint live_readings_pk primary key nonclustered hash with (bucket_count = 64),
    measured_at datetime2(0) not null,
    level decimal(7, 1) not null,
    index live_readings_time nonclustered (measured_at)
) with (memory_optimized = on, durability = schema_and_data);

create table hydro.daily_summary (
    station_id int not null,
    day date not null,
    min_level decimal(7, 1) not null,
    max_level decimal(7, 1) not null,
    avg_level decimal(7, 1) not null,
    avg_flow_m3s decimal(9, 2) null,
    readings int not null,
    index daily_summary_columnstore clustered columnstore
);

create table hydro.schema_changes (
    change_id int identity constraint schema_changes_pk primary key,
    changed_at datetime2(0) not null constraint schema_changes_changed_at_default default sysutcdatetime(),
    changed_by nvarchar(128) not null constraint schema_changes_changed_by_default default original_login(),
    event_type nvarchar(64) not null,
    object_name nvarchar(300) null,
    command nvarchar(max) null
);
go

-- Indexes, synonyms ------------------------------------------------------------------

create index stations_name on hydro.stations (name);
create index stations_river_code on hydro.stations (river_code) include (status);
create spatial index stations_location on hydro.stations (location) using geography_auto_grid;
create primary xml index stations_equipment on hydro.stations (equipment);
create xml index stations_equipment_path on hydro.stations (equipment)
    using xml index stations_equipment for path;
create index measurements_station_time on hydro.measurements (station_id, measured_at desc)
    with (data_compression = page);
create nonclustered columnstore index measurements_columnstore
    on hydro.measurements (station_id, measured_at, level, flow_m3s);
create index alerts_open on hydro.alerts (station_id) include (raised_at, level) where acknowledged = 0;
create unique index daily_summary_key on hydro.daily_summary (station_id, day);

create synonym hydro.readings for hydro.measurements;
go

-- Functions ------------------------------------------------------------------------

create function hydro.level_status (@station_id int, @level decimal(7, 1))
returns varchar(6)
as
begin
    return (
        select case
            when @level >= s.alarm_level_cm + 50 then 'red'
            when @level >= s.alarm_level_cm then 'orange'
            when @level >= s.warning_level_cm then 'yellow'
            else 'green'
        end
        from hydro.stations s
        where s.station_id = @station_id);
end;
go

create function hydro.cm_to_m (@cm decimal(9, 1))
returns decimal(9, 3)
with schemabinding, returns null on null input
as
begin
    return @cm / 100;
end;
go

create function hydro.geo_distance_km (@a geography, @b geography)
returns float
with schemabinding, returns null on null input
as
begin
    return @a.STDistance(@b) / 1000;
end;
go

create function hydro.station_stats (@code char(5), @from datetime2(0), @to datetime2(0))
returns table
as
return
    select
        count(*) as readings,
        min(m.level) as min_level,
        max(m.level) as max_level,
        cast(round(avg(m.level), 1) as decimal(7, 1)) as avg_level,
        max(m.level) - min(m.level) as level_spread
    from hydro.measurements m
    join hydro.stations s on s.station_id = m.station_id
    where s.code = @code and m.measured_at >= @from and m.measured_at < @to;
go

create function hydro.flood_periods (@code char(5))
returns @periods table (
    started_at datetime2(0) not null,
    ended_at datetime2(0) not null,
    hours int not null,
    peak_level decimal(7, 1) not null
)
as
begin
    insert into @periods (started_at, ended_at, hours, peak_level)
    select min(measured_at), max(measured_at), count(*), max(level)
    from (
        select m.measured_at, m.level,
               datediff(hour, '2000-01-01', m.measured_at)
               - row_number() over (order by m.measured_at) as island
        from hydro.measurements m
        join hydro.stations s on s.station_id = m.station_id
        where s.code = @code and m.level >= s.warning_level_cm
    ) as above_warning
    group by island;
    return;
end;
go

create function hydro.station_visible (@status varchar(12))
returns table
with schemabinding
as
return select 1 as visible where @status <> 'retired' or user_name() <> 'analyst';
go

-- Views ------------------------------------------------------------------------------

create view hydro.latest_levels
as
select
    s.code,
    s.name as station,
    r.name as river,
    m.measured_at,
    m.level,
    m.flow_m3s,
    hydro.level_status(s.station_id, m.level) as status
from hydro.stations s
join hydro.rivers r on r.river_id = s.river_id
cross apply (
    select top (1) x.measured_at, x.level, x.flow_m3s
    from hydro.measurements x
    where x.station_id = s.station_id
    order by x.measured_at desc
) as m;
go

create view hydro.open_alerts
as
select a.alert_no, s.code, s.name as station, a.raised_at, a.level, a.water_level
from hydro.alerts a
join hydro.stations s on s.station_id = a.station_id
where a.acknowledged = 0;
go

create view hydro.active_stations
as
select station_id, code, name, river_id, status, warning_level_cm, alarm_level_cm
from hydro.stations
where status = 'active'
with check option;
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
go

-- Triggers ---------------------------------------------------------------------------

create trigger hydro.measurement_alert on hydro.measurements
after insert
as
begin
    set nocount on;
    insert into hydro.alerts (station_id, raised_at, level, water_level)
    select i.station_id, i.measured_at, x.status, i.level
    from inserted i
    cross apply (select hydro.level_status(i.station_id, i.level)) as x (status)
    where x.status <> 'green';
end;
go

create trigger hydro.stations_audit on hydro.stations
after update, delete
as
begin
    set nocount on;
    insert into hydro.station_audit (station_id, old_row, new_row)
    select
        coalesce(d.station_id, i.station_id),
        case when d.station_id is not null then (
            select d.code, d.name, d.river_id, d.location.STAsText() as location, d.status,
                   d.warning_level_cm, d.alarm_level_cm, d.installed_on
            for json path, without_array_wrapper) end,
        case when i.station_id is not null then (
            select i.code, i.name, i.river_id, i.location.STAsText() as location, i.status,
                   i.warning_level_cm, i.alarm_level_cm, i.installed_on
            for json path, without_array_wrapper) end
    from deleted d
    full join inserted i on i.station_id = d.station_id;
end;
go

create trigger hydro.stations_keep_retired on hydro.stations
after delete
as
begin
    if exists (select * from deleted where status = 'retired')
        throw 50001, N'Retired stations keep their history and cannot be deleted.', 1;
end;
go

create trigger hydro.maintenance_no_overlap on hydro.maintenance_windows
after insert, update
as
begin
    if exists (
        select *
        from inserted i
        join hydro.maintenance_windows w
          on w.station_id = i.station_id
         and w.window_id <> i.window_id
         and w.starts_at < i.ends_at
         and i.starts_at < w.ends_at)
        throw 50002, N'Maintenance windows of a station must not overlap.', 1;
end;
go

create trigger hydro.open_alerts_acknowledge on hydro.open_alerts
instead of delete
as
begin
    set nocount on;
    update a
    set acknowledged = 1
    from hydro.alerts a
    join deleted d on d.alert_no = a.alert_no;
end;
go

-- Procedures -------------------------------------------------------------------------

create procedure hydro.refresh_daily_summary
as
begin
    set nocount on;
    truncate table hydro.daily_summary;
    insert into hydro.daily_summary (station_id, day, min_level, max_level, avg_level, avg_flow_m3s, readings)
    select
        station_id,
        convert(date, measured_at),
        min(level),
        max(level),
        cast(round(avg(level), 1) as decimal(7, 1)),
        cast(round(avg(flow_m3s), 2) as decimal(9, 2)),
        count(*)
    from hydro.measurements
    group by station_id, convert(date, measured_at);
end;
go

create procedure hydro.acknowledge_alerts
    @code char(5),
    @acknowledged int = null output
as
begin
    set nocount on;
    update a
    set acknowledged = 1
    from hydro.alerts a
    join hydro.stations s on s.station_id = a.station_id
    where s.code = @code and a.acknowledged = 0;
    set @acknowledged = @@rowcount;
end;
go

create procedure hydro.load_readings
    @readings hydro.reading_list readonly
as
begin
    set nocount on;
    insert into hydro.measurements (station_id, measured_at, level, flow_m3s)
    select s.station_id, r.measured_at, r.level, r.flow_m3s
    from @readings r
    join hydro.stations s on s.code = r.station_code;
    return @@rowcount;
end;
go

create procedure hydro.set_live_reading
    @station_id int,
    @measured_at datetime2(0),
    @level decimal(7, 1)
with native_compilation, schemabinding
as
begin atomic with (transaction isolation level = snapshot, language = N'us_english')
    update hydro.live_readings
    set measured_at = @measured_at, level = @level
    where station_id = @station_id;
    if @@rowcount = 0
        insert into hydro.live_readings (station_id, measured_at, level)
        values (@station_id, @measured_at, @level);
end;
go

-- Data -------------------------------------------------------------------------------

declare @now datetime2(0) = datetrunc(hour, sysutcdatetime());

insert into hydro.rivers (name, length_km, countries) values
    (N'Duna', 2850, N'["DE","AT","SK","HU","HR","RS","RO","BG","MD","UA"]'),
    (N'Tisza', 966, N'["UA","RO","HU","SK","RS"]'),
    (N'Dráva', 749, N'["IT","AT","SI","HR","HU"]'),
    (N'Rába', 311, N'["AT","HU"]'),
    (N'Maros', 761, N'["RO","HU"]'),
    (N'Szamos', 418, N'["RO","HU"]'),
    (N'Körös', 91, N'["HU"]'),
    (N'Zagyva', 179, N'["HU"]');

insert into hydro.flows_into ($from_id, $to_id, confluence_rkm)
select t.$node_id, m.$node_id, v.rkm
from (values
    (N'Tisza', N'Duna', 1214.5),
    (N'Dráva', N'Duna', 1382.5),
    (N'Rába', N'Duna', 1794.0),
    (N'Maros', N'Tisza', 174.0),
    (N'Szamos', N'Tisza', 686.0),
    (N'Körös', N'Tisza', 243.0),
    (N'Zagyva', N'Tisza', 335.0)
) as v (tributary, main, rkm)
join hydro.rivers t on t.name = v.tributary
join hydro.rivers m on m.name = v.main;

insert into hydro.stations
    (code, name, river_id, location, status, warning_level_cm, alarm_level_cm, installed_on, equipment)
select
    v.code, v.name, r.river_id, geography::Point(v.lat, v.lon, 4326), v.status, v.warn, v.alarm, v.installed,
    cast(N'<equipment xmlns="urn:waterdata:equipment" telemetry="'
        + iif(v.status = 'retired', N'false', N'true') + N'">'
        + N'<sensor kind="staff gauge" installed="' + cast(year(v.installed) as nvarchar(4)) + N'"/>'
        + iif(v.status = 'retired', N'',
              N'<sensor kind="radar" installed="' + cast(2000 + year(v.installed) % 20 as nvarchar(4)) + N'"/>'
            + N'<sensor kind="thermometer" installed="' + cast(2005 + year(v.installed) % 15 as nvarchar(4)) + N'"/>')
        + N'</equipment>' as xml)
from (values
    ('DU001', N'Budapest', N'Duna', 47.4979, 19.0402, 'active', 650, 750, cast('1960-04-01' as date)),
    ('DU002', N'Mohács', N'Duna', 45.9928, 18.6830, 'active', 700, 800, '1965-06-01'),
    ('DU003', N'Esztergom', N'Duna', 47.7928, 18.7400, 'active', 600, 700, '1972-03-15'),
    ('DU004', N'Paks', N'Duna', 46.6230, 18.8570, 'active', 650, 750, '1981-09-01'),
    ('TI001', N'Szeged', N'Tisza', 46.2530, 20.1414, 'active', 700, 800, '1958-05-20'),
    ('TI002', N'Szolnok', N'Tisza', 47.1621, 20.1825, 'active', 650, 750, '1961-07-01'),
    ('TI003', N'Tokaj', N'Tisza', 48.1196, 21.4106, 'active', 600, 700, '1970-10-10'),
    ('TI004', N'Vásárosnamény', N'Tisza', 48.1259, 22.3128, 'retired', 550, 650, '1955-01-01'),
    ('DR001', N'Barcs', N'Dráva', 45.9600, 17.4580, 'active', 350, 450, '1975-04-01'),
    ('DR002', N'Drávaszabolcs', N'Dráva', 45.8040, 18.2080, 'active', 400, 500, '1978-08-01'),
    ('RA001', N'Győr', N'Rába', 47.6875, 17.6504, 'active', 300, 400, '1968-02-01'),
    ('RA002', N'Szentgotthárd', N'Rába', 46.9525, 16.2735, 'active', 250, 350, '1990-05-05'),
    ('MA001', N'Makó', N'Maros', 46.2190, 20.4800, 'active', 400, 500, '1966-03-01'),
    ('SZ001', N'Csenger', N'Szamos', 47.8350, 22.6800, 'active', 450, 550, '1973-11-11'),
    ('KO001', N'Gyula', N'Körös', 46.6460, 21.2810, 'active', 500, 600, '1969-07-07'),
    ('ZA001', N'Jásztelek', N'Zagyva', 47.4840, 20.0010, 'active', 350, 450, '1985-09-09')
) as v (code, name, river, lat, lon, status, warn, alarm, installed)
join hydro.rivers r on r.name = v.river;

-- Hourly readings for 90 days (h = 0 .. 2160, now = 2160): a slow seasonal
-- swing, sine-based pseudo-noise, and a flood wave 20 days ago (6 hours later
-- at each next station) that crosses the warning and alarm levels, so the
-- alert trigger has work to do. Paks stops reporting 10 days ago.
insert into hydro.measurements (station_id, measured_at, level, flow_m3s, water_temp_c)
select
    s.station_id,
    dateadd(hour, g.value - 2160, @now),
    l.level,
    cast(round(power(cast(iif(l.level > 0, l.level, 0) as float) / 100, 1.6) * r.length_km / 10, 2) as decimal(9, 2)),
    cast(round(11 + 7 * sin((g.value / 24.0 + 200) / 365 * 2 * pi()) + sin(g.value * 0.9 + s.station_id), 1)
         as decimal(4, 1))
from hydro.stations s
join hydro.rivers r on r.river_id = s.river_id
cross join generate_series(0, 2160) as g
cross apply (select (g.value - 1680.0 - 6 * s.station_id) / 36) as w (x)
cross apply (select cast(round(
      s.warning_level_cm * 0.55
    + s.warning_level_cm * 0.2 * sin(g.value / 24.0 / 45 * 2 * pi() + s.station_id)
    + s.alarm_level_cm * 0.6 * exp(-iif(w.x * w.x > 50, 50, w.x * w.x))
    + 7.5 * sin(g.value * 1.7 + s.station_id * 3.1), 1) as decimal(7, 1))) as l (level)
where s.status <> 'retired'
  and not (s.code = 'DU004' and g.value > 1920);

insert into hydro.maintenance_windows (station_id, starts_at, ends_at, note)
select station_id, dateadd(day, -10, @now), dateadd(day, 5, @now), N'Sensor replacement'
from hydro.stations where code = 'DU004'
union all
select station_id, dateadd(day, -60, @now), dateadd(day, -58, @now), N'Gauge calibration'
from hydro.stations where code = 'TI001';

insert into hydro.maintenance_windows (station_id, starts_at, ends_at)
select station_id, dateadd(day, -45, @now), dateadd(day, -44, @now)
from hydro.stations where code = 'RA001';

insert into hydro.gauge_calibrations (station_id, calibrated_at, zero_offset_cm, technician)
select station_id, dateadd(day, -5 * station_id, @now), (station_id % 5 - 2) * 0.5, N'Field team ' + river_code
from hydro.stations
where status <> 'retired'
order by station_id;

insert into hydro.live_readings (station_id, measured_at, level)
select station_id, measured_at, level
from (
    select station_id, measured_at, level,
           row_number() over (partition by station_id order by measured_at desc) as rn
    from hydro.measurements
) as latest
where rn = 1;
go

-- Photos of the staff gauges, PNG in a binary column.
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-09-18',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001414944415478DAED98C16D833014863F4796B8C20215F20ADDA0EA0A5D212B70AD7A638B8E901132096203726C5A0972410E2676C0AF55A422FB601E967FFBF97F7EEF17A867E46D470247356DAD865D29DDB981BE15827BDB09C0EDA47F28DBBDF3D8FA25E90018C6D74EB2B3721E0FBDDBF90920BF37750F7C7FFAC06AD9EBAF77F8F0BB5D80CAC529592C4DCD2AEA1078B19DEB5400A3C05955B109B6B514683CE07245F5B5CAA2E7A38690746415B52B49DA75645CC4BBC2B96626677AEE4A60051326CC048F6716D88E56D62BD8FCCBBBAD5ED721DFACF5738806032F2D3C1DFF2E31E2D876E39EAAA7AC0C7558910C9A25F3B9FA462223CC142A49A8869325F18E59DE8C6A0075653FCA4CA112846A4D4A794D2D4E298A9455F1A15A975223CB43371DD5517934B155B181BF15ABB4B997821BFF27B028A540A9FD2FCE7C014FF055D8250072A90000000049454E44AE426082,
       N'Staff gauge at Budapest'
from hydro.stations where code = 'DU001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-10-02',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001334944415478DAED58CB0DC2300C7DA92271250BA02A2BB00162055660855EE1D81BA330029354D9A01CA9900A074493D01462231510C921B1ACBED8B1FDF2A99883DF322430A949DAE7AD81E65A6E0D5071C1A6EBE8E0D6E9C78DB6F186DF2D929A8EB9D41CCB536F18AFB6D7009A1D2038E0D306D8BA5E33DC562CB727054AA1986B6ECAB40192C093A2E057D837455B72813A00CE4D84B779C87296DF666CCD506D5BE003D81E42597086A6848FEDC0BEB63F831E0E981E5C9E7E11EDBED1E854E94FD5B658C621579D74DE93C1001606981DBE8418B468FB794FBB276F1BAA0188E973F1CE1FAB95BD739320A6547152753976417C22E63DAD0400E79A421253AA18A98AA15450946C4A412556D153154729659F54562B493C7264A1FEE16F45A6DD273F115C859FC02C4A0142ACDF58F31519235413428707EE0000000049454E44AE426082,
       N'Staff gauge at Mohács'
from hydro.stations where code = 'DU002';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-03-11',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A63010000013D4944415478DAED584B0E8230107D439AB0850B98A657F006C62B7805AFC0D6B8E3161EC1237812C20D70E9270117225268B11D1317D82EDAE9E74DA76F3A9D002DC12F1102D8AB88C9D90291E4EE5C0075C904D75DC50097BDFAA76CD75A33A74B5259A79AB6AD383B93D6FCF46E276700485EDD2D80DBC1154CBAD5971DB077373B0528618764DAEFC419721FB056AE797800BDC0719661166C0B2E5019C0B274B0569A768EE453A3394DC419723DFD08DD90568951C335C7207589A129160DCA4E98B21E4F7D607B328B4EBB4AFDDFDDA6B5DBBA4D27DD8FDE6000AB12589CBE605BF77B783D79CF50852E215A4589E15A314A871E627015C755CDB923714294A3510100F466DF4B0CAE62B8CA25A48CA2608714D21055FEAE720BA996E5A6EA8F0AAF38EAC994CEF46FC52837D75C7061FE0466851440B4FDE2CC0F3EB055D8422A829F0000000049454E44AE426082,
       N'Staff gauge at Esztergom'
from hydro.stations where code = 'DU003';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-04-27',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001404944415478DAED58C18D8330109C8D56E20B0D44C82D5C07A7B4702DA405BED1FDE8E24A4809A904D101795E7212E4831CEC6087DD3B453A643FECC1F2D8CBAC7757406FD0B70D1259D4D87D6CB029B5273740DF2AC9BDED14E476D2BF54EDDE19567C49BA3B1EC6B1D39C4CCEF0D2BB9D9F01200F2CDD03B87E05C914B5FAFB007C46CC2E00CAD5215944966615EA2839D62E754A80227256555885DAAC259A1972B920F1DAA2C2FEAC41A86A64156AB71AB16BC8B8C9EC0E971A5E2563DF94C00E262C9809BE9E79A2B6A4A87A64F32FEF36ED96313F2CFA398AC900DE5B607BFABBC090A9EDFA3D654F5D1AEA60EB631096F0D7F2437514C0E42A8DAB86B3153102CB87590600BAAB2F82C9550A572D09A959C8EA904291A24AEEAA652135AA3C74D35916C5D10453B196BF15CF6A73AF2537F39FC0AA900288F6BF78E71B10A355D8EC3394E60000000049454E44AE426082,
       N'Staff gauge at Paks'
from hydro.stations where code = 'DU004';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-11-05',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C40000012A4944415478DAED57CD0DC22014FEB0C433AEA00B34C1013CB8822B7400A7F0E8B95338400F1DC1090C0B18BD5A6BF5A0A96D410BCFA4FE415278217CBCE67DEF7B0093A0B71E3CD8A971EB9585C290EAB950C0860A5665E70E2E2A7DB7D156B5E1CB9364E7B4FCBCA37816B5A1CBDC664004E0B8220943EC0F4B604EFB6D265EA18AF5A388AC6764B12F804EE09F8936A702A5011CAEDB714168F21C84D71D4F6B73B411DF810DF0FD8E101877C862D4B125B83EABEF201F07ECE1C524902DD1D69D5A5325DF95DB6C66879C96569E3A6758028C04B0551F220CFB68EF35DE7DF5A495A104009F3C37C768AE650B7BAAC4F5F354BD46559E96727F628EB5594F55D754D948CA687AAABAA5CA4E52B723364FAAB3FF4815777B84322A78A03FB5A6544901DC812ABD5D00327F5E9B0DF37D9C0000000049454E44AE426082,
       N'Staff gauge at Szeged'
from hydro.stations where code = 'TI001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-02-20',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001364944415478DAED57C10D8230147D15E2B9AEA00B90D4013CB8822B30805378F4CC140EC0811198C07401835715D183A6026DA1AD8644ED4F687F7E78FDE4BFFF4A4B18DC6D040FB6B2B0E6571C53D7CC1507F6AE602E067B70551B87AD366F4C3FDD24452B702B5C32D3C634646F93DAA8B41580CB4E230C7AECFEEAD31658EB3E9B5060E22C49D20D1DC748F4E01E3B277E03B4028FE3183F51EDD015C814E028EFC705912A73103D56BCE6DADE16C016F8754608942B9C1334B102DC8CCA2B307DC1B4079380F5545B4E6A4C15FBCADE262B33E4527865669D3905661438F0CF09C3BCDA478977BF7BBA6D43298070D1EDCED17E976CCCA9A28FC753F51E55652614DBE1CEA5A8A76A68AA4C24A5743D55C3526526A9E75FB24CEBD17FA4CAE24C722BDA173E0BB07CEB224B574901A10555B2DD01339F6089106828180000000049454E44AE426082,
       N'Staff gauge at Szolnok'
from hydro.stations where code = 'TI002';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-05-08',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001374944415478DAED57C1ADC2300C7DA115E774032416A81406E0C00AACD001988223E74EC1003D300213A02E80CA157E7FE14009B4096D6CA41E20961A5B695E1CF9C5AE2B14F83282079324EC5F72C068C2F57C00AA9C09AEF4C000E72FE3A0D1AE1AEA4B2E49D1FDFE5AEB82E35934D4A0775B9E0040025802F8DB92C0420FE70DB0221E3B028464A76454EB7182940C7EC825F50590041E2709BE22DA2117A82CE078DF8F0B629BE720BEEFF8BFB7471BE913D8023F7B84C0BAC3254513ABC1CD597307F53E606F1B9340F544DB74EA4C95FABDBB2D966EEB16DA2A77E46367C05402C79C19ED93C1BBAF9EBC32940108E7DDE60CEDB562ED4E95BC3F9EAACFA82A773AE93ACC9931EBA91A9A2A9794B29A9EAA61A9724BA9FA435766AFB3BF4815A127B916ED7F4A0238327B920537A5809040952937A0C45FA63CB4AF0B0000000049454E44AE426082,
       N'Staff gauge at Tokaj'
from hydro.stations where code = 'TI003';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-08-30',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E855B9C3609648288C96C828283C3C3C1E325A6D919324000001404944415478DAED58518A8330107D8981FEEA0DC41308B99357F077E99FB7E8850A3D41F006DDCF7561B3FBA1B5D12435198A2C9201CD30CCCB849979499449D0852381A344386C0ABCA4465680EE89603DBF08E0DE78EF9A6DBD188ED924F795E1771AEF94C86C31ECDADBF92700E4B66B03E0FBF21ACC7CABFEFA00CE5BCB2E0096932959B85D4F2DBA6DB047862E6D8051E053DBE210D91654A07480EBDB362EAB5D91B37A9CF1E7E6EDED19B8023FEF08997386A1C3123B8397567B06E94F98F76292C98D6CDB41834B25536FEF488C22CA9D15FF23DBAC09A7EF28066142235F81B21F9FF76E430A785C38BD6A89B5EF04AE9ED345A8E9A0A3944AF773125FA8A5651500C08DECC7A8A95484528550CAA90A32A5502556C5972A8C525396B532AD228A4786CEAB43FDADF0C5A9D6DFE41160654726530AE0A1E7B353FE00C1E75AD7FC01DB340000000049454E44AE426082,
       N'Staff gauge at Barcs'
from hydro.stations where code = 'DR001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-01-15',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E873AA8C609648467D5FC828283C3C3C1E325AD770E679000001294944415478DAED58410E8320101C90A4D7FA03E30B4CF853BFE0B53D7AEBC79AF802E20F7AAD87D21EB48A8215B689495B36113684D99581010293A01B4704079908E9ACC0336A6605E88608D64341003746B929DB7A527DF522B9FAF67CF4F59592994DAA4DD77609A03DEF69E0DB1138B10FD8667B22785796F431B755DC00FF936D41054A07B8A8D77149E1CA9C145DC47BED661BD5089C81C73B42E28CD056986207F0B4D58E2097095BBC982472856D3BA9F754C9B8B63714461AB66FA73FC0363BF86BBF33436DBEBF7D01B2A6FBAC312BE075AF5C7433CCFBF6E07C0C17E0C6838E7262E86620F18D9B59AD0200B8C17E881BA78A30553E9272BA822C29E45155E153E527A99E65ADCC5611A423C3E7F93FBC56F07CF6641002567666B2A400EE7BC43AED099EC7599FE0B29F930000000049454E44AE426082,
       N'Staff gauge at Győr'
from hydro.stations where code = 'RA001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-06-03',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E8AA967D6096487D6950C828283C3C3C1E325A1EB04609000001404944415478DAED58416AC330101CC9825CDD1F18BFC0A03FE50BBE96DEFC8B7C28901718FD203D3681AA3DC8D8B22527AB0D98B4D182E54178B46277672D2434F82691C949A6DCCB1AD45CCFD6003D976CC6219D6C318DDB467BD8B0799522394FF8E7CCF15C3A5C6E5FDB02D3B86E7B00D743288CF293B0EBAF77E023B26D51026F6C490A0275D7A28B922976E972034C22EFDA16FF22DA8A4BD4117273BACF2B9A98E7A2712B7E9F566B7B242EC8D319A188AE70E930E78EE4F96CB8825E0FD8EAC1A4D077A21D3A25A74AE7DADE501869ED7ADEA21F8AB6D8D315E8CCAB796AAA8E4065DCF3446DA80720ABDBB0C2F2DB81EC9D5A1360FED1715265CD18C41BB00A661500482FFA2930A78A912A8AA4A250B125853AAB2A3D5534490D51B6BD3FAB9274E46159FFF5DB0A929F7A793590400EAF33145B5280A4FEDCA3F60BDBE55A36AD6A58B00000000049454E44AE426082,
       N'Staff gauge at Makó'
from hydro.stations where code = 'MA001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2025-12-09',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E88C9BAA6096485F6E7DC828283C3C3C1E325A51FBE4CF0000013C4944415478DAED58CB8D8330107D369672251D202A40724F69816BB437BAD886564A05C81D648F9B95D69B0388F807F1CC8103F2489891CDF3586FFCCCC842836F12054C32B53E640D5A6E646B80910B364B43075BA7DD976DE3BD8EB549EEDBE3FF774EE4DA7BEDB9B785D34E7601F0FB99278CFA3B58F5CF15F8C85CB6A881335B9222809E7A0CD9E0D01E43390049E053DFE3106C2B2E5027C0DDED3DAEEA5291AB6E9AF1EF96661BC30B18805F3542959CE131C0C72E60BF379E41AF13B65A9854FA0DDB71D0EC54E9B2B77714C699F4B97F1C8B4BBE882673B66D2EDB5F4063A6E728B5E7084036DB6E83F0DB19EC54A804B7FCE838A9B2662171C36DA25E0500D2619FE2965431529523A9A4ABD892425B54454F559EA46696EDE8F62A928E1C5FB647BCAD88E2B4E13500011C5F5D28B6A400995B1924ED09393959416CFB03970000000049454E44AE426082,
       N'Staff gauge at Csenger'
from hydro.stations where code = 'SZ001';
insert into hydro.station_photos (station_id, taken_on, photo, caption)
select station_id, '2026-03-24',
       0x89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E89BA0736096486E7346C828283C3C3C1E325A212CAC08000001324944415478DAED984B0E82301086FF96266EF506841390F44E5C81AD71C7293C91892720DC4097626275518422453BB3201ADB8476D2F4EB9479C0A44283DF24224C6A8A4CD4902957730D9886099BBE63C08DD32F6A6D331A7E35484EA4E5F76E3C71348BD1B0546C1700AEFB3300ACC9F0650BEC84736AFAB1378058D38FBD2A51599AF1CE6D153F8024785596FC08FB266B2B2EA83D707EFCCC25B94F7392DB1D6FC7D9D8EEC11778A81112EF0E6D8531DBC3E3D9E90E7ADE60B38549A23F587BAA34D8553AC6F672B028C2F3C03627F2420D7600D2C63EB1F6B445E1B3A49C1553BCAEEDE06CD88E20C61F1DC755A6E98DF8464C27B30A00A4637D8A185DC57055484A7945C54E296431ABE8AE0A4BA9CECAA6766715298F1C5966FF705B21B3E1B6800CD753CDEC9402646859E16D0FF46F58285A7AE0230000000049454E44AE426082,
       N'Staff gauge at Gyula'
from hydro.stations where code = 'KO001';

-- Leaves a row in the audit and history tables through the trigger.
update hydro.stations set status = 'maintenance' where code = 'DU004';

-- Szeged's alerts were handled; Szentgotthárd's through the view.
exec hydro.acknowledge_alerts 'TI001';
delete from hydro.open_alerts where code = 'RA002';

declare @latest datetime2(0) = (select max(measured_at) from hydro.measurements where station_id = 1);
exec hydro.set_live_reading @station_id = 1, @measured_at = @latest, @level = 412.5;

exec hydro.refresh_daily_summary;
go

-- Security ------------------------------------------------------------------------

create master key encryption by password = N'Wds_Test_2026_master_key';
create certificate hydro_signing
    with subject = N'Water Data Studio sample signing certificate', expiry_date = '2036-12-31';
create asymmetric key hydro_rsa with algorithm = rsa_2048;
create symmetric key hydro_notes_key with algorithm = aes_256 encryption by certificate hydro_signing;
create database scoped credential hydro_archive_credential
    with identity = N'SHARED ACCESS SIGNATURE', secret = N'sample-not-a-real-secret';
add signature to hydro.acknowledge_alerts by certificate hydro_signing;
create column master key hydro_cmk
    with (key_store_provider_name = N'MSSQL_CERTIFICATE_STORE',
          key_path = N'CurrentUser/My/0000000000000000000000000000000000000000');
create column encryption key hydro_cek
    with values (column_master_key = hydro_cmk, algorithm = 'RSA_OAEP',
                 encrypted_value = 0x016E000001630075007200720065006E0074007500730065007200);

create role hydro_readers;
create role hydro_writers;
alter role hydro_readers add member hydro_writers;

create user analyst for login waterdata_analyst with default_schema = hydro;
alter role hydro_readers add member analyst;
create user hydro_loader without login with default_schema = hydro;
alter role hydro_writers add member hydro_loader;
create application role hydro_app with password = N'Wds_Test_2026', default_schema = hydro;

grant select on schema::hydro to hydro_readers;
grant execute on hydro.level_status to hydro_readers;
grant execute on hydro.cm_to_m to hydro_readers;
grant execute on hydro.geo_distance_km to hydro_readers;
grant insert, update, delete on hydro.measurements to hydro_writers;
grant insert, update, delete on hydro.alerts to hydro_writers;
grant execute on hydro.load_readings to hydro_writers;
grant select on schema::hydro to hydro_app;

add sensitivity classification to hydro.station_audit.changed_by
    with (label = 'Confidential', information_type = 'Name', rank = medium);

create database audit specification waterdata_station_changes
    for server audit waterdata_audit
    add (update, delete on object::hydro.stations by public)
    with (state = off);

create security policy hydro.hide_retired_stations
    add filter predicate hydro.station_visible(status) on hydro.stations
    with (state = on);
go

-- Service Broker, full-text, plan guide ------------------------------------------------

create message type [//waterdata/AlertRaised] validation = well_formed_xml;
create contract [//waterdata/AlertContract] ([//waterdata/AlertRaised] sent by initiator);
create queue hydro.alert_queue;
create service [//waterdata/AlertService] on queue hydro.alert_queue ([//waterdata/AlertContract]);
create route waterdata_alert_route with service_name = N'//waterdata/AlertService', address = N'LOCAL';
create remote service binding waterdata_alert_binding
    to service N'//waterdata/RemoteAlertService' with user = hydro_loader, anonymous = off;
create broker priority waterdata_alert_priority
    for conversation
    set (contract_name = [//waterdata/AlertContract], local_service_name = [//waterdata/AlertService], priority_level = 7);

create queue hydro.ddl_event_queue;
create service [//waterdata/DdlEventService] on queue hydro.ddl_event_queue
    ([http://schemas.microsoft.com/SQL/Notifications/PostEventNotification]);
create event notification waterdata_ddl_notification
    on database
    for ddl_table_events
    to service N'//waterdata/DdlEventService', N'current database';

create fulltext catalog hydro_fulltext;
create fulltext stoplist hydro_stoplist;
create search property list hydro_properties;

exec sp_create_plan_guide
    @name = N'waterdata_latest_levels_serial',
    @stmt = N'select * from hydro.latest_levels',
    @type = N'SQL',
    @module_or_batch = null,
    @params = null,
    @hints = N'option (maxdop 1)';
go

create trigger waterdata_schema_changes on database
for ddl_database_level_events
as
begin
    set nocount on;
    declare @e xml = eventdata();
    insert into hydro.schema_changes (event_type, object_name, command)
    values (
        @e.value('(/EVENT_INSTANCE/EventType)[1]', 'nvarchar(64)'),
        nullif(concat_ws(N'.',
            @e.value('(/EVENT_INSTANCE/SchemaName)[1]', 'nvarchar(128)'),
            @e.value('(/EVENT_INSTANCE/ObjectName)[1]', 'nvarchar(128)')), N''),
        @e.value('(/EVENT_INSTANCE/TSQLCommand/CommandText)[1]', 'nvarchar(max)'));
end;
go

-- Logged by the DDL trigger above.
create statistics measurements_flow_temp on hydro.measurements (flow_m3s, water_temp_c) with fullscan;
go
