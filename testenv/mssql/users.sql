-- Test users for Query Analyzer as: the same names, passwords (the name and
-- "_2026") and rights on every server (see testenv/README.md). Runs after
-- waterdata.sql; again on its own, it sets them anew.

use master;
go
declare @name sysname, @sql nvarchar(max);
declare names cursor local for
    select name from (values ('wds_reader'), ('wds_writer'), ('wds_developer'),
        ('wds_executor'), ('wds_stations'), ('wds_noaccess'), ('wds_dba')) v (name);
open names;
fetch next from names into @name;
while @@fetch_status = 0
begin
    set @sql = case when suser_id(@name) is null then N'create' else N'alter' end
        + N' login ' + quotename(@name)
        + N' with password = N''' + @name + N'_2026'', check_policy = off';
    exec (@sql);
    -- wds_noaccess has no user in waterdata, so it starts in master.
    set @sql = N'alter login ' + quotename(@name) + N' with default_database = '
        + case when @name = N'wds_noaccess' then N'master' else N'waterdata' end;
    exec (@sql);
    fetch next from names into @name;
end;
close names;
deallocate names;
grant view server state to wds_dba;
alter server role dbcreator add member wds_dba;
go

use waterdata;
go
declare @name sysname, @sql nvarchar(max);
declare names cursor local for
    select name from (values ('wds_reader'), ('wds_writer'), ('wds_developer'),
        ('wds_executor'), ('wds_stations'), ('wds_dba')) v (name);
open names;
fetch next from names into @name;
while @@fetch_status = 0
begin
    if user_id(@name) is not null
    begin
        set @sql = N'drop user ' + quotename(@name);
        exec (@sql);
    end;
    set @sql = N'create user ' + quotename(@name) + N' for login ' + quotename(@name)
        + N' with default_schema = hydro';
    exec (@sql);
    fetch next from names into @name;
end;
close names;
deallocate names;
go

-- Reads every table and view.
alter role db_datareader add member wds_reader;

-- Reads and changes rows; no DDL.
alter role db_datareader add member wds_writer;
alter role db_datawriter add member wds_writer;

-- Rows, and creates, alters and drops objects.
alter role db_datareader add member wds_developer;
alter role db_datawriter add member wds_developer;
alter role db_ddladmin add member wds_developer;
grant execute, view definition on schema::hydro to wds_developer;

-- Runs the procedures and functions, and reads no table itself.
grant execute on schema::hydro to wds_executor;

-- Two tables, and three columns of the readings.
grant select on hydro.stations to wds_stations;
grant select on hydro.rivers to wds_stations;
grant select (station_id, measured_at, level) on hydro.measurements to wds_stations;

-- wds_noaccess logs in and has no user here.

-- Owns the database.
alter role db_owner add member wds_dba;
go
