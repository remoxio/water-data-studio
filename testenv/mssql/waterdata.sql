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
