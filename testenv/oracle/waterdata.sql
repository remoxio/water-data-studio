-- Water Data Studio sample for Oracle AI Database 26ai Free: river gauging on
-- Hungarian rivers in schema HYDRO of FREEPDB1, re-created on every run.
--
--   load-sample.sh pipes it into sqlplus /nolog after defining admin_password
--   (SYSTEM's password); run by hand it prompts for it.
--
-- Object types:
--   database level: tablespace, profile, users, roles, directory, application
--     context, public synonyms, private synonyms in WDS, unified audit policy
--   schema HYDRO: SQL domains (check and enum), object types with bodies,
--     VARRAY and nested table types, sequence, identity columns, cluster with
--     cluster index, heap / index-organized / interval-partitioned / global
--     temporary / external / blockchain / JSON collection tables, nested
--     table storage, virtual / boolean / vector / JSON / interval columns,
--     constraints (primary key, unique, foreign key, check, not null, domain),
--     SQL assertions, indexes (b-tree, unique, bitmap, function-based,
--     reverse, compressed, local partitioned, domain, vector), views (read
--     only, check option, updatable through INSTEAD OF), JSON relational
--     duality view, materialized view with log, dimension, attribute
--     dimension, hierarchy, analytic view, property graph, functions
--     (pipelined, SQL macros, user-defined aggregate), procedures, packages,
--     operator, indextype, triggers (row, statement, compound, INSTEAD OF,
--     DDL), private synonym, database link, AQ queue, scheduler schedule /
--     programs / chain (with its rules, rule set, evaluation context) / job,
--     credential, library, mining model, VPD policy, comments and annotations.

whenever sqlerror exit failure rollback
whenever oserror exit failure
set feedback off verify off sqlblanklines on serveroutput on size unlimited
set linesize 200 pagesize 100

connect system/"&&admin_password"@//localhost/FREEPDB1

begin
    if length('Győr') <> 4 then
        raise_application_error(-20000, 'The client character set is not UTF-8: run sqlplus with NLS_LANG=.AL32UTF8');
    end if;
end;
/

-- Drop the previous sample ----------------------------------------------------

declare
    procedure try(p_sql varchar2) is
    begin
        execute immediate p_sql;
    exception
        when others then
            if sqlcode not in (-1918, -1919, -2380, -959, -1432, -4043) then
                raise;
            end if;
    end;
begin
    for p in (select distinct policy_name from audit_unified_policies where policy_name = 'HYDRO_CHANGES') loop
        for e in (select 1 from audit_unified_enabled_policies where policy_name = 'HYDRO_CHANGES') loop
            execute immediate 'noaudit policy hydro_changes';
        end loop;
        execute immediate 'drop audit policy hydro_changes';
    end loop;
    for s in (select synonym_name from dba_synonyms where owner = 'WDS' and table_owner = 'HYDRO') loop
        execute immediate 'drop synonym wds."' || s.synonym_name || '"';
    end loop;
    for s in (select synonym_name from dba_synonyms where owner = 'PUBLIC' and table_owner = 'HYDRO') loop
        execute immediate 'drop public synonym "' || s.synonym_name || '"';
    end loop;
    for s in (select sid, serial# as serial from v$session where username in ('HYDRO', 'HYDRO_ANALYST')) loop
        begin
            execute immediate 'alter system kill session ''' || s.sid || ',' || s.serial || ''' immediate';
        exception
            when others then null;
        end;
    end loop;
    for u in (select username from dba_users where username in ('HYDRO', 'HYDRO_ANALYST')) loop
        for attempt in 1 .. 30 loop
            begin
                execute immediate 'drop user ' || u.username || ' cascade';
                exit;
            exception
                when others then
                    if sqlcode = -1940 and attempt < 30 then
                        dbms_session.sleep(1);
                    else
                        raise;
                    end if;
            end;
        end loop;
    end loop;
    try('drop role hydro_writer');
    try('drop role hydro_reader');
    try('drop profile hydro_profile cascade');
    try('drop tablespace hydro_data including contents and datafiles');
    try('drop directory hydro_files');
    try('drop context hydro_ctx');
end;
/

-- Tablespace, profile, roles, users -------------------------------------------

declare
    dir varchar2(513);
begin
    select substr(file_name, 1, instr(file_name, '/', -1)) into dir
    from dba_data_files where tablespace_name = 'SYSTEM';
    execute immediate 'create tablespace hydro_data datafile ''' || dir
        || 'hydro_data01.dbf'' size 64m reuse autoextend on next 64m maxsize 4g';
end;
/

create profile hydro_profile limit
    sessions_per_user 50
    failed_login_attempts unlimited
    password_life_time unlimited;

create role hydro_reader;
create role hydro_writer;
grant hydro_reader to hydro_writer;

create user hydro identified by "Wds_Test_2026"
    default tablespace hydro_data
    temporary tablespace temp
    quota unlimited on hydro_data
    profile hydro_profile;

grant create session, create table, create view, create materialized view, create sequence,
    create synonym, create trigger, create procedure, create type, create operator,
    create indextype, create cluster, create dimension, create database link, create job,
    create mining model, create property graph, create domain, create assertion,
    create analytic view, create hierarchy, create attribute dimension, create library,
    create credential
    to hydro;
grant execute on dbms_aqadm to hydro;
grant execute on dbms_aq to hydro;
-- DBMS_RLS comes with the role: SYSTEM cannot grant it directly.
grant db_developer_role to hydro;

-- Scheduler chains are built from rules.
begin
    dbms_rule_adm.grant_system_privilege(dbms_rule_adm.create_rule_obj, 'HYDRO');
    dbms_rule_adm.grant_system_privilege(dbms_rule_adm.create_rule_set_obj, 'HYDRO');
    dbms_rule_adm.grant_system_privilege(dbms_rule_adm.create_evaluation_context_obj, 'HYDRO');
end;
/

create user hydro_analyst identified by "Wds_Test_2026" profile hydro_profile;
grant create session to hydro_analyst;
grant hydro_reader to hydro_analyst;
grant hydro_reader to wds;

-- load-sample.sh creates the operating system directory.
create directory hydro_files as '/opt/oracle/oradata/hydro_files';
grant read, write on directory hydro_files to hydro;

create context hydro_ctx using hydro.hydro_ctx_pkg;

-- Schema HYDRO ----------------------------------------------------------------

connect hydro/"Wds_Test_2026"@//localhost/FREEPDB1
alter session set time_zone = '+00:00';

variable t0 varchar2(19)
exec :t0 := to_char(trunc(sys_extract_utc(systimestamp), 'HH'), 'YYYY-MM-DD HH24:MI:SS')

-- Domains ---------------------------------------------------------------------

create domain station_code as varchar2(5)
    constraint station_code_format check (regexp_like(station_code, '^[A-Z]{2}[0-9]{3}$'))
    annotations (description 'Two letters for the river, three digits');

create domain gauge_level as number(7, 1)
    constraint gauge_level_range check (gauge_level between -500 and 2000)
    annotations (unit 'cm', description 'Water level above the gauge zero');

create domain station_status as enum (
    active = 'active',
    maintenance = 'maintenance',
    retired = 'retired'
);

create domain alert_level as enum (
    green = 'green',
    yellow = 'yellow',
    orange = 'orange',
    red = 'red'
);

-- Types -----------------------------------------------------------------------

create or replace type geo_point as object (
    lat number(8, 5),
    lon number(8, 5),
    member function distance_km(other geo_point) return number deterministic,
    member function to_wkt return varchar2 deterministic
);
/

create or replace type body geo_point is
    member function distance_km(other geo_point) return number deterministic is
        rad constant number := acos(-1) / 180;
    begin
        return round(2 * 6371 * asin(sqrt(
            power(sin((other.lat - lat) * rad / 2), 2)
            + cos(lat * rad) * cos(other.lat * rad) * power(sin((other.lon - lon) * rad / 2), 2))), 3);
    end;

    member function to_wkt return varchar2 deterministic is
    begin
        return 'POINT (' || to_char(lon, 'TM9', 'nls_numeric_characters=''.,''') || ' '
            || to_char(lat, 'TM9', 'nls_numeric_characters=''.,''') || ')';
    end;
end;
/

create or replace type country_list as varray(12) of varchar2(2);
/

create or replace type crew_list as table of varchar2(40);
/

create or replace type station_stats_row as object (
    readings number,
    min_level number,
    max_level number,
    avg_level number,
    level_spread number
);
/

create or replace type station_stats_tab as table of station_stats_row;
/

create or replace type alert_message as object (
    alert_no number,
    station_code varchar2(5),
    level_name varchar2(10),
    water_level_cm number,
    raised_at timestamp(0)
);
/

create or replace type spread_impl as object (
    min_value number,
    max_value number,
    static function odciaggregateinitialize(ctx in out spread_impl) return number,
    member function odciaggregateiterate(self in out spread_impl, value number) return number,
    member function odciaggregateterminate(self in spread_impl, result out number, flags number) return number,
    member function odciaggregatemerge(self in out spread_impl, other spread_impl) return number
);
/

create or replace type body spread_impl is
    static function odciaggregateinitialize(ctx in out spread_impl) return number is
    begin
        ctx := spread_impl(null, null);
        return odciconst.success;
    end;

    member function odciaggregateiterate(self in out spread_impl, value number) return number is
    begin
        if value is not null then
            min_value := least(nvl(min_value, value), value);
            max_value := greatest(nvl(max_value, value), value);
        end if;
        return odciconst.success;
    end;

    member function odciaggregateterminate(self in spread_impl, result out number, flags number) return number is
    begin
        result := max_value - min_value;
        return odciconst.success;
    end;

    member function odciaggregatemerge(self in out spread_impl, other spread_impl) return number is
    begin
        if other.min_value is not null then
            min_value := least(nvl(min_value, other.min_value), other.min_value);
            max_value := greatest(nvl(max_value, other.max_value), other.max_value);
        end if;
        return odciconst.success;
    end;
end;
/

-- Implements the GEO_INDEXTYPE domain index: it keeps no storage and answers
-- distance ranges by scanning the indexed table.
create or replace type geo_index_impl as object (
    cursor_id number,
    static function odcigetinterfaces(ifclist out sys.odciobjectlist) return number,
    static function odciindexcreate(ia sys.odciindexinfo, parms varchar2, env sys.odcienv) return number,
    static function odciindexalter(ia sys.odciindexinfo, parms in out varchar2, alter_option number,
                                   env sys.odcienv) return number,
    static function odciindexdrop(ia sys.odciindexinfo, env sys.odcienv) return number,
    static function odciindextruncate(ia sys.odciindexinfo, env sys.odcienv) return number,
    static function odciindexinsert(ia sys.odciindexinfo, rid varchar2, newval geo_point,
                                    env sys.odcienv) return number,
    static function odciindexdelete(ia sys.odciindexinfo, rid varchar2, oldval geo_point,
                                    env sys.odcienv) return number,
    static function odciindexupdate(ia sys.odciindexinfo, rid varchar2, oldval geo_point, newval geo_point,
                                    env sys.odcienv) return number,
    static function odciindexstart(sctx in out geo_index_impl, ia sys.odciindexinfo, op sys.odcipredinfo,
                                   qi sys.odciqueryinfo, strt number, stop number, origin geo_point,
                                   env sys.odcienv) return number,
    member function odciindexfetch(self in out geo_index_impl, nrows number, rids out sys.odciridlist,
                                   env sys.odcienv) return number,
    member function odciindexclose(self in out geo_index_impl, env sys.odcienv) return number
);
/

create or replace type body geo_index_impl is
    static function odcigetinterfaces(ifclist out sys.odciobjectlist) return number is
    begin
        ifclist := sys.odciobjectlist(sys.odciobject('SYS', 'ODCIINDEX2'));
        return odciconst.success;
    end;

    static function odciindexcreate(ia sys.odciindexinfo, parms varchar2, env sys.odcienv) return number is
    begin
        return odciconst.success;
    end;

    static function odciindexalter(ia sys.odciindexinfo, parms in out varchar2, alter_option number,
                                   env sys.odcienv) return number is
    begin
        return odciconst.success;
    end;

    static function odciindexdrop(ia sys.odciindexinfo, env sys.odcienv) return number is
    begin
        return odciconst.success;
    end;

    static function odciindextruncate(ia sys.odciindexinfo, env sys.odcienv) return number is
    begin
        return odciconst.success;
    end;

    static function odciindexinsert(ia sys.odciindexinfo, rid varchar2, newval geo_point,
                                    env sys.odcienv) return number is
    begin
        return odciconst.success;
    end;

    static function odciindexdelete(ia sys.odciindexinfo, rid varchar2, oldval geo_point,
                                    env sys.odcienv) return number is
    begin
        return odciconst.success;
    end;

    static function odciindexupdate(ia sys.odciindexinfo, rid varchar2, oldval geo_point, newval geo_point,
                                    env sys.odcienv) return number is
    begin
        return odciconst.success;
    end;

    static function odciindexstart(sctx in out geo_index_impl, ia sys.odciindexinfo, op sys.odcipredinfo,
                                   qi sys.odciqueryinfo, strt number, stop number, origin geo_point,
                                   env sys.odcienv) return number is
        c integer := dbms_sql.open_cursor;
        rid varchar2(5072);
        ignored integer;
    begin
        dbms_sql.parse(c,
            'select rowidtochar(t.rowid) from ' || ia.indexcols(1).tableschema || '.' || ia.indexcols(1).tablename
            || ' t where t.' || ia.indexcols(1).colname || '.distance_km(' || $$plsql_unit_owner
            || '.geo_point(:lat, :lon)) between :lo and :hi',
            dbms_sql.native);
        dbms_sql.bind_variable(c, ':lat', origin.lat);
        dbms_sql.bind_variable(c, ':lon', origin.lon);
        dbms_sql.bind_variable(c, ':lo', nvl(strt, 0));
        dbms_sql.bind_variable(c, ':hi', nvl(stop, 1e9));
        dbms_sql.define_column(c, 1, rid, 5072);
        ignored := dbms_sql.execute(c);
        sctx := geo_index_impl(c);
        return odciconst.success;
    end;

    member function odciindexfetch(self in out geo_index_impl, nrows number, rids out sys.odciridlist,
                                   env sys.odcienv) return number is
        rid varchar2(5072);
    begin
        rids := sys.odciridlist();
        while rids.count < nrows loop
            if dbms_sql.fetch_rows(cursor_id) = 0 then
                rids.extend;
                exit;
            end if;
            dbms_sql.column_value(cursor_id, 1, rid);
            rids.extend;
            rids(rids.count) := rid;
        end loop;
        return odciconst.success;
    end;

    member function odciindexclose(self in out geo_index_impl, env sys.odcienv) return number is
        c integer := cursor_id;
    begin
        if dbms_sql.is_open(c) then
            dbms_sql.close_cursor(c);
        end if;
        return odciconst.success;
    end;
end;
/

-- Sequences, cluster ----------------------------------------------------------

create sequence alert_number_seq start with 1000 increment by 1 cache 20;

create cluster station_cluster (station_id number(5)) size 512;
create index station_cluster_ix on cluster station_cluster;

-- Tables and constraints ------------------------------------------------------

create table rivers (
    river_id number(5) generated by default as identity constraint rivers_pk primary key,
    name varchar2(40) not null constraint rivers_name_uq unique,
    international_name nvarchar2(40),
    length_km number(6, 1) not null constraint rivers_length_chk check (length_km > 0),
    countries country_list not null,
    description clob
);

create table stations (
    station_id number(5) generated by default as identity constraint stations_pk primary key,
    code station_code not null constraint stations_code_uq unique,
    name varchar2(60) not null,
    river_id number(5) not null constraint stations_river_fk references rivers,
    location geo_point not null,
    status station_status default 'active' not null,
    warning_level_cm number(7, 1) not null,
    alarm_level_cm number(7, 1) not null,
    installed_on date not null,
    telemetered boolean default true not null,
    report_interval interval day(0) to second(0) default interval '1' hour not null,
    code_hash raw(16) generated always as (standard_hash(code, 'MD5')) virtual,
    hydrograph vector(4, float32),
    constraint stations_alarm_above_warning check (alarm_level_cm > warning_level_cm)
)
annotations (display 'Gauging stations');

create table alert_levels (
    level_name alert_level constraint alert_levels_pk primary key,
    severity number(1) not null constraint alert_levels_severity_uq unique,
    colour varchar2(7) not null,
    description varchar2(60) not null
)
organization index;

create table measurements (
    measurement_id number(12) generated always as identity constraint measurements_pk primary key,
    station_id number(5) not null
        constraint measurements_station_fk references stations on delete cascade,
    measured_at timestamp(0) not null,
    level_cm gauge_level not null,
    flow_m3s number(9, 2) constraint measurements_flow_chk check (flow_m3s >= 0),
    water_temp_c number(4, 1),
    level_m generated always as (level_cm / 100) virtual,
    constraint measurements_one_per_hour unique (station_id, measured_at) using index local
)
partition by range (measured_at) interval (numtoyminterval(1, 'MONTH'))
(partition measurements_old values less than (timestamp '2000-01-01 00:00:00'));

create table alerts (
    alert_no number(10) default alert_number_seq.nextval constraint alerts_pk primary key,
    station_id number(5) not null constraint alerts_station_fk references stations on delete cascade,
    raised_at timestamp(0) not null,
    level_name alert_level not null constraint alerts_level_fk references alert_levels,
    water_level_cm number(7, 1) not null,
    acknowledged boolean default false not null
);

create table maintenance_windows (
    window_id number(5) generated always as identity constraint maintenance_windows_pk primary key,
    station_id number(5) not null constraint maintenance_station_fk references stations,
    starts_at timestamp(0) not null,
    ends_at timestamp(0) not null,
    note varchar2(400),
    crew crew_list,
    constraint maintenance_window_order check (ends_at > starts_at)
)
nested table crew store as maintenance_crew;

create table station_photos (
    station_id number(5) constraint station_photos_pk primary key
        constraint station_photos_station_fk references stations on delete cascade,
    taken_on date not null,
    photo blob not null,
    caption varchar2(100)
);
comment on table station_photos is 'Photos of the stations'' staff gauges, as PNG';

create table station_audit (
    audit_id number(12) generated always as identity constraint station_audit_pk primary key,
    station_id number(5) not null,
    changed_at timestamp with time zone default systimestamp not null,
    changed_by varchar2(128) default user not null,
    old_row json,
    new_row json
);

create table activity_log (
    log_id number(10) generated always as identity constraint activity_log_pk primary key,
    event varchar2(60) not null,
    object_name varchar2(128) not null,
    logged_at timestamp(3) with local time zone default systimestamp not null,
    logged_by varchar2(128) default user not null
);

create table station_links (
    link_id number(5) generated always as identity constraint station_links_pk primary key,
    upstream_id number(5) not null constraint station_links_up_fk references stations,
    downstream_id number(5) not null
        constraint station_links_down_fk references stations deferrable initially immediate,
    distance_km number(6, 1) not null,
    constraint station_links_uq unique (upstream_id, downstream_id),
    constraint station_links_not_self check (upstream_id <> downstream_id)
);

create table gauge_datums (
    station_id number(5) constraint gauge_datums_pk primary key
        constraint gauge_datums_station_fk references stations,
    datum_m number(7, 2) not null,
    surveyed_on date not null
)
cluster station_cluster (station_id);

create table rating_curves (
    station_id number(5) not null constraint rating_curves_station_fk references stations,
    valid_from date not null,
    coef_a number(8, 3) not null,
    exponent_b number(4, 2) not null,
    zero_flow_cm number(5) default 0 not null,
    constraint rating_curves_pk primary key (station_id, valid_from)
)
cluster station_cluster (station_id);

create global temporary table level_forecast (
    code varchar2(5) not null,
    forecast_at timestamp(0) not null,
    level_cm number(7, 1),
    constraint level_forecast_pk primary key (code, forecast_at)
)
on commit preserve rows;

create blockchain table calibration_ledger (
    station_id number(5) not null,
    calibrated_at timestamp(0) not null,
    offset_cm number(4, 1) not null,
    technician varchar2(60) not null
)
no drop until 0 days idle
no delete until 16 days after insert
hashing using "SHA2_512" version "v1";

create json collection table field_notes;

create table gauge_datums_ext (
    code varchar2(5),
    datum_cm number(6),
    surveyed_on date
)
organization external (
    type oracle_loader
    default directory hydro_files
    access parameters (
        records delimited by newline
        skip 1
        nobadfile nologfile nodiscardfile
        fields terminated by ','
        missing field values are null
        (
            code char(5),
            datum_cm char(6),
            surveyed_on char(10) date_format date mask "YYYY-MM-DD"
        )
    )
    location ('gauge_datums.csv')
)
reject limit unlimited;

-- Indexes ---------------------------------------------------------------------

create index stations_name_lower_ix on stations (lower(name));
create index stations_river_ix on stations (river_id);
create index measurements_time_ix on measurements (measured_at) local;
create index alerts_station_time_ix on alerts (station_id, raised_at desc) compress 1;
create index alerts_open_ix on alerts (case when not acknowledged then station_id end);
create bitmap index alerts_level_bix on alerts (level_name);
create index station_audit_station_ix on station_audit (station_id) reverse;
create index station_links_down_ix on station_links (downstream_id);
create index maintenance_station_ix on maintenance_windows (station_id, starts_at);

-- Packages, functions, procedures ---------------------------------------------

create or replace package hydro_pkg as
    c_version constant varchar2(8) := '1.0';

    function classify(p_level number, p_warning number, p_alarm number) return varchar2 deterministic;
    function flow_from_level(p_station_id number, p_level_cm number) return number;
    procedure add_reading(p_code varchar2, p_at timestamp, p_level_cm number, p_water_temp_c number default null);
    procedure stage_forecast(p_code varchar2, p_hours pls_integer default 24);
    procedure publish_alerts(p_level_name varchar2 default 'red');
end hydro_pkg;
/

create or replace package body hydro_pkg as
    function classify(p_level number, p_warning number, p_alarm number) return varchar2 deterministic is
    begin
        return case
            when p_level >= p_alarm + 50 then 'red'
            when p_level >= p_alarm then 'orange'
            when p_level >= p_warning then 'yellow'
            else 'green'
        end;
    end;

    function flow_from_level(p_station_id number, p_level_cm number) return number is
        flow number;
    begin
        select round(coef_a * power(greatest(p_level_cm - zero_flow_cm, 0) / 100, exponent_b), 2)
        into flow
        from rating_curves
        where station_id = p_station_id and valid_from <= sysdate
        order by valid_from desc
        fetch first row only;
        return flow;
    exception
        when no_data_found then
            return null;
    end;

    procedure add_reading(p_code varchar2, p_at timestamp, p_level_cm number, p_water_temp_c number default null) is
        id stations.station_id%type;
    begin
        select station_id into id from stations where code = p_code;
        insert into measurements (station_id, measured_at, level_cm, flow_m3s, water_temp_c)
        values (id, p_at, p_level_cm, flow_from_level(id, p_level_cm), p_water_temp_c);
    end;

    -- Linear extrapolation of the last six readings into LEVEL_FORECAST.
    procedure stage_forecast(p_code varchar2, p_hours pls_integer default 24) is
    begin
        delete from level_forecast where code = p_code;
        insert into level_forecast (code, forecast_at, level_cm)
        select p_code, l.last_at + numtodsinterval(h.h, 'HOUR'), round(l.last_level + l.slope * h.h, 1)
        from (
            select max(measured_at) as last_at,
                   max(level_cm) keep (dense_rank last order by measured_at) as last_level,
                   regr_slope(level_cm, (cast(measured_at as date) - date '2000-01-01') * 24) as slope
            from (
                select m.measured_at, m.level_cm
                from measurements m
                join stations s on s.station_id = m.station_id
                where s.code = p_code
                order by m.measured_at desc
                fetch first 6 rows only
            )
        ) l
        cross join (select level as h from dual connect by level <= p_hours) h
        where l.last_at is not null;
    end;

    procedure publish_alerts(p_level_name varchar2 default 'red') is
        options dbms_aq.enqueue_options_t;
        properties dbms_aq.message_properties_t;
        id raw(16);
    begin
        for a in (
            select a.alert_no, s.code, a.level_name, a.water_level_cm, a.raised_at
            from alerts a
            join stations s on s.station_id = a.station_id
            where a.level_name = p_level_name and not a.acknowledged
            order by a.alert_no
        ) loop
            dbms_aq.enqueue(
                queue_name => 'ALERT_QUEUE',
                enqueue_options => options,
                message_properties => properties,
                payload => alert_message(a.alert_no, a.code, a.level_name, a.water_level_cm, a.raised_at),
                msgid => id);
        end loop;
    end;
end hydro_pkg;
/

create or replace package hydro_ctx_pkg as
    procedure enable_audit_view;
    function audit_predicate(p_schema varchar2, p_object varchar2) return varchar2;
end hydro_ctx_pkg;
/

create or replace package body hydro_ctx_pkg as
    procedure enable_audit_view is
    begin
        dbms_session.set_context('HYDRO_CTX', 'AUDIT_VIEW', 'Y');
    end;

    -- VPD: the owner, the browsing account and writers who opted in see the audit trail.
    function audit_predicate(p_schema varchar2, p_object varchar2) return varchar2 is
    begin
        if sys_context('USERENV', 'SESSION_USER') in ('HYDRO', 'WDS', 'SYS', 'SYSTEM')
           or sys_context('HYDRO_CTX', 'AUDIT_VIEW') = 'Y' then
            return null;
        end if;
        return '1 = 0';
    end;
end hydro_ctx_pkg;
/

create or replace function level_status(p_station_id number, p_level_cm number) return varchar2 is
    status varchar2(10);
begin
    select hydro_pkg.classify(p_level_cm, warning_level_cm, alarm_level_cm) into status
    from stations
    where station_id = p_station_id;
    return status;
exception
    when no_data_found then
        return null;
end;
/

create or replace function geo_distance_km(a geo_point, b geo_point) return number deterministic is
begin
    return a.distance_km(b);
end;
/

create or replace function spread(value number) return number
    parallel_enable aggregate using spread_impl;
/

create or replace function cm_to_m(cm number) return varchar2 sql_macro(scalar) is
begin
    return 'cm / 100';
end;
/

create or replace function readings_between(p_from timestamp, p_to timestamp) return varchar2 sql_macro(table) is
begin
    return 'select * from measurements where measured_at >= p_from and measured_at < p_to';
end;
/

create or replace function station_stats(p_code varchar2, p_from timestamp, p_to timestamp)
    return station_stats_tab pipelined is
begin
    for r in (
        select count(*) as readings, min(m.level_cm) as min_level, max(m.level_cm) as max_level,
               round(avg(m.level_cm), 1) as avg_level, spread(m.level_cm) as level_spread
        from measurements m
        join stations s on s.station_id = m.station_id
        where s.code = p_code and m.measured_at >= p_from and m.measured_at < p_to
    ) loop
        pipe row (station_stats_row(r.readings, r.min_level, r.max_level, r.avg_level, r.level_spread));
    end loop;
    return;
end;
/

create or replace procedure acknowledge_alerts(p_code varchar2) is
begin
    update alerts
    set acknowledged = true
    where not acknowledged
      and station_id = (select station_id from stations where code = p_code);
end;
/

create or replace procedure refresh_daily_summary is
begin
    dbms_mview.refresh('DAILY_SUMMARY', method => '?');
end;
/

-- Operator, indextype ---------------------------------------------------------

create operator geo_distance binding (geo_point, geo_point) return number using geo_distance_km;
create indextype geo_indextype for geo_distance(geo_point, geo_point) using geo_index_impl;
create index stations_location_dix on stations (location) indextype is geo_indextype;

-- Triggers on measurements ----------------------------------------------------

-- Collects the readings at or above the warning level and raises their
-- alerts in one statement.
create or replace trigger measurement_alerts
for insert on measurements
compound trigger
    type level_map is table of number index by pls_integer;
    type alert_rows is table of alerts%rowtype index by pls_integer;
    warning_levels level_map;
    alarm_levels level_map;
    pending alert_rows;

    before statement is
    begin
        for s in (select station_id, warning_level_cm, alarm_level_cm from stations) loop
            warning_levels(s.station_id) := s.warning_level_cm;
            alarm_levels(s.station_id) := s.alarm_level_cm;
        end loop;
    end before statement;

    after each row is
        level_name varchar2(10) := hydro_pkg.classify(
            :new.level_cm, warning_levels(:new.station_id), alarm_levels(:new.station_id));
        n pls_integer;
    begin
        if level_name <> 'green' then
            n := pending.count + 1;
            pending(n).station_id := :new.station_id;
            pending(n).raised_at := :new.measured_at;
            pending(n).level_name := level_name;
            pending(n).water_level_cm := :new.level_cm;
        end if;
    end after each row;

    after statement is
    begin
        forall i in 1 .. pending.count
            insert into alerts (station_id, raised_at, level_name, water_level_cm)
            values (pending(i).station_id, pending(i).raised_at, pending(i).level_name, pending(i).water_level_cm);
        pending.delete;
    end after statement;
end measurement_alerts;
/

create or replace trigger measurements_activity
after insert or delete on measurements
declare
    event varchar2(10) := case when inserting then 'INSERT' else 'DELETE' end;
begin
    insert into activity_log (event, object_name) values (event, 'MEASUREMENTS');
end;
/

-- Views -----------------------------------------------------------------------

create or replace view latest_levels as
select s.code, s.name as station, r.name as river, m.measured_at, m.level_cm, m.flow_m3s,
       level_status(s.station_id, m.level_cm) as status
from stations s
join rivers r on r.river_id = s.river_id
join (
    select station_id, measured_at, level_cm, flow_m3s,
           row_number() over (partition by station_id order by measured_at desc) as rn
    from measurements
) m on m.station_id = s.station_id and m.rn = 1;

create or replace view open_alerts as
select a.alert_no, s.code, s.name as station, a.raised_at, a.level_name, a.water_level_cm
from alerts a
join stations s on s.station_id = a.station_id
where not a.acknowledged
with read only;

create or replace view active_stations as
select station_id, code, name, river_id, warning_level_cm, alarm_level_cm, installed_on
from stations
where status = 'active'
with check option constraint active_stations_check;

create or replace view station_directory as
select s.station_id, s.code, s.name as station, s.status, r.river_id, r.name as river,
       s.location.lat as lat, s.location.lon as lon, s.warning_level_cm, s.alarm_level_cm
from stations s
join rivers r on r.river_id = s.river_id;

create or replace trigger station_directory_update
instead of update on station_directory
for each row
begin
    update stations
    set name = :new.station,
        status = :new.status,
        warning_level_cm = :new.warning_level_cm,
        alarm_level_cm = :new.alarm_level_cm
    where station_id = :old.station_id;
end;
/

-- Data ------------------------------------------------------------------------

insert into rivers (river_id, name, international_name, length_km, countries, description)
select v.id, v.name, v.intl, v.length_km, v.countries, v.description
from (values
    (1, 'Duna', 'Danube', 2850, country_list('DE', 'AT', 'SK', 'HU', 'HR', 'RS', 'RO', 'BG', 'MD', 'UA'),
        'Second longest river of Europe; crosses Hungary from Szob to Mohács.'),
    (2, 'Tisza', 'Tisza', 966, country_list('UA', 'RO', 'HU', 'SK', 'RS'),
        'Longest tributary of the Danube; floods in spring and early summer.'),
    (3, 'Dráva', 'Drava', 749, country_list('IT', 'AT', 'SI', 'HR', 'HU'),
        'Forms most of the Hungarian-Croatian border.'),
    (4, 'Rába', 'Raab', 311, country_list('AT', 'HU'),
        'Joins the Mosoni-Duna at Győr.'),
    (5, 'Maros', 'Mureș', 761, country_list('RO', 'HU'),
        'Joins the Tisza at Szeged.'),
    (6, 'Szamos', 'Someș', 418, country_list('RO', 'HU'),
        'Joins the Tisza near Vásárosnamény.'),
    (7, 'Körös', 'Criș', 91, country_list('HU'),
        'Hármas-Körös below the confluence of its three branches.'),
    (8, 'Zagyva', 'Zagyva', 179, country_list('HU'),
        'Joins the Tisza at Szolnok.')
) v (id, name, intl, length_km, countries, description);

insert into stations
    (station_id, code, name, river_id, location, status, warning_level_cm, alarm_level_cm, installed_on)
select v.id, v.code, v.name, r.river_id, geo_point(v.lat, v.lon), v.status, v.warn, v.alarm, v.installed
from (values
    (1, 'DU001', 'Budapest', 'Duna', 47.4979, 19.0402, 'active', 650, 750, date '1960-04-01'),
    (2, 'DU002', 'Mohács', 'Duna', 45.9928, 18.6830, 'active', 700, 800, date '1965-06-01'),
    (3, 'DU003', 'Esztergom', 'Duna', 47.7928, 18.7400, 'active', 600, 700, date '1972-03-15'),
    (4, 'DU004', 'Paks', 'Duna', 46.6230, 18.8570, 'active', 650, 750, date '1981-09-01'),
    (5, 'TI001', 'Szeged', 'Tisza', 46.2530, 20.1414, 'active', 700, 800, date '1958-05-20'),
    (6, 'TI002', 'Szolnok', 'Tisza', 47.1621, 20.1825, 'active', 650, 750, date '1961-07-01'),
    (7, 'TI003', 'Tokaj', 'Tisza', 48.1196, 21.4106, 'active', 600, 700, date '1970-10-10'),
    (8, 'TI004', 'Vásárosnamény', 'Tisza', 48.1259, 22.3128, 'retired', 550, 650, date '1955-01-01'),
    (9, 'DR001', 'Barcs', 'Dráva', 45.9600, 17.4580, 'active', 350, 450, date '1975-04-01'),
    (10, 'DR002', 'Drávaszabolcs', 'Dráva', 45.8040, 18.2080, 'active', 400, 500, date '1978-08-01'),
    (11, 'RA001', 'Győr', 'Rába', 47.6875, 17.6504, 'active', 300, 400, date '1968-02-01'),
    (12, 'RA002', 'Szentgotthárd', 'Rába', 46.9525, 16.2735, 'active', 250, 350, date '1990-05-05'),
    (13, 'MA001', 'Makó', 'Maros', 46.2190, 20.4800, 'active', 400, 500, date '1966-03-01'),
    (14, 'SZ001', 'Csenger', 'Szamos', 47.8350, 22.6800, 'active', 450, 550, date '1973-11-11'),
    (15, 'KO001', 'Gyula', 'Körös', 46.6460, 21.2810, 'active', 500, 600, date '1969-07-07'),
    (16, 'ZA001', 'Jásztelek', 'Zagyva', 47.4840, 20.0010, 'active', 350, 450, date '1985-09-09')
) v (id, code, name, river, lat, lon, status, warn, alarm, installed)
join rivers r on r.name = v.river;

alter table rivers modify river_id generated by default as identity (start with limit value);
alter table stations modify station_id generated by default as identity (start with limit value);

insert into alert_levels (level_name, severity, colour, description) values
    ('green', 0, '#2E7D32', 'Below the warning level'),
    ('yellow', 1, '#F9A825', 'Warning level reached'),
    ('orange', 2, '#EF6C00', 'Alarm level reached'),
    ('red', 3, '#C62828', 'At least 50 cm above the alarm level');

insert into rating_curves (station_id, valid_from, coef_a, exponent_b, zero_flow_cm)
select s.station_id, s.installed_on, r.length_km / 10, 1.6, 0
from stations s
join rivers r on r.river_id = s.river_id;

declare
    f utl_file.file_type := utl_file.fopen('HYDRO_FILES', 'gauge_datums.csv', 'w');
begin
    utl_file.put_line(f, 'code,datum_cm,surveyed_on');
    for s in (
        select code, round((76 + (st.location.lat - 45.8) * 9) * 100) + mod(station_id * 37, 11) as datum_cm,
               date '2015-03-01' + station_id * 61 as surveyed_on
        from stations st
        order by station_id
    ) loop
        utl_file.put_line(f, s.code || ',' || s.datum_cm || ',' || to_char(s.surveyed_on, 'YYYY-MM-DD'));
    end loop;
    utl_file.fclose(f);
end;
/

insert into gauge_datums (station_id, datum_m, surveyed_on)
select s.station_id, e.datum_cm / 100, e.surveyed_on
from gauge_datums_ext e
join stations s on s.code = e.code;

-- Hourly readings for 90 days: a slow swing, deterministic noise and a flood
-- wave 20 days before the load (six hours apart per station) that crosses the
-- warning and alarm levels. Paks stops reporting 10 days before the load.
insert into measurements (station_id, measured_at, level_cm, flow_m3s, water_temp_c)
select g.station_id,
       g.measured_at,
       g.level_cm,
       round(g.coef_a * power(greatest(g.level_cm - g.zero_flow_cm, 0) / 100, g.exponent_b), 2),
       round(11 + 7 * sin((g.h / 24 + 200) / 365 * 2 * acos(-1))
             + (mod(g.h * 31 + g.station_id * 17, 101) / 100 - 0.5) * 2, 1)
from (
    select s.station_id, h.h, rc.coef_a, rc.exponent_b, rc.zero_flow_cm,
           to_timestamp(:t0, 'YYYY-MM-DD HH24:MI:SS') - numtodsinterval(2160 - h.h, 'HOUR') as measured_at,
           round(
               s.warning_level_cm * 0.55
               + s.warning_level_cm * 0.2 * sin(h.h / 24 / 45 * 2 * acos(-1) + s.station_id)
               + s.alarm_level_cm * 0.6 * exp(-least(power((h.h - 1680 - 6 * s.station_id) / 24 / 1.5, 2), 50))
               + (mod(h.h * 7919 + s.station_id * 104729, 997) / 997 - 0.5) * 15,
           1) as level_cm
    from stations s
    join rating_curves rc on rc.station_id = s.station_id
    cross join (select level - 1 as h from dual connect by level <= 2161) h
    where s.status <> 'retired'
      and not (s.code = 'DU004' and h.h > 2160 - 240)
) g
order by g.station_id, g.measured_at;

insert into maintenance_windows (station_id, starts_at, ends_at, note, crew)
select s.station_id,
       to_timestamp(:t0, 'YYYY-MM-DD HH24:MI:SS') + numtodsinterval(v.start_days, 'DAY'),
       to_timestamp(:t0, 'YYYY-MM-DD HH24:MI:SS') + numtodsinterval(v.end_days, 'DAY'),
       v.note, v.crew
from (values
    ('DU004', -10, 5, 'Sensor replacement', crew_list('Kovács Péter', 'Nagy Anna')),
    ('TI001', -60, -58, 'Gauge calibration', crew_list('Szabó János'))
) v (code, start_days, end_days, note, crew)
join stations s on s.code = v.code;

-- A four-number fingerprint of each hydrograph, relative to the alarm level.
merge into stations s
using (
    select station_id, avg(level_cm) as avg_level, max(level_cm) as max_level,
           stddev(level_cm) as sd_level, avg(flow_m3s) as avg_flow
    from measurements
    group by station_id
) m
on (s.station_id = m.station_id)
when matched then update set s.hydrograph = to_vector(json_array(
    round(m.avg_level / s.alarm_level_cm, 4),
    round(m.max_level / s.alarm_level_cm, 4),
    round(m.sd_level / s.alarm_level_cm, 4),
    round(ln(1 + m.avg_flow) / 10, 4)), 4, float32);

create vector index stations_hydrograph_vix on stations (hydrograph)
    organization neighbor partitions
    distance euclidean
    with target accuracy 90;

-- Triggers on stations --------------------------------------------------------

create or replace trigger station_audit_trg
after update or delete on stations
for each row
begin
    if deleting then
        insert into station_audit (station_id, old_row)
        values (:old.station_id,
                json_object('code' value :old.code, 'name' value :old.name, 'status' value :old.status,
                            'warning_level_cm' value :old.warning_level_cm,
                            'alarm_level_cm' value :old.alarm_level_cm returning json));
    else
        insert into station_audit (station_id, old_row, new_row)
        values (:old.station_id,
                json_object('code' value :old.code, 'name' value :old.name, 'status' value :old.status,
                            'warning_level_cm' value :old.warning_level_cm,
                            'alarm_level_cm' value :old.alarm_level_cm returning json),
                json_object('code' value :new.code, 'name' value :new.name, 'status' value :new.status,
                            'warning_level_cm' value :new.warning_level_cm,
                            'alarm_level_cm' value :new.alarm_level_cm returning json));
    end if;
end;
/

create or replace trigger stations_keep_retired
before delete on stations
for each row
when (old.status = 'retired')
begin
    raise_application_error(-20001, 'Retired station ' || :old.code || ' keeps its history');
end;
/

-- Photos of the staff gauges, PNG in a binary column.
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-09-18',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001414944415478DAED98C16D833014863F4796B8C20215F20ADDA0EA0A5D212B70AD7A638B8E901132096203726C5A0972410E2676C0AF55A422FB601E967FFBF97F7EEF17A867E46D470247356DAD865D29DDB981BE15827BDB09C0EDA47F28DBBDF3D8FA25E90018C6D74EB2B3721E0FBDDBF90920BF37750F7C7FFAC06AD9EBAF77F8F0BB5D80CAC529592C4DCD2AEA1078B19DEB5400A3C05955B109B6B514683CE07245F5B5CAA2E7A38690746415B52B49DA75645CC4BBC2B96626677AEE4A60051326CC048F6716D88E56D62BD8FCCBBBAD5ED721DFACF5738806032F2D3C1DFF2E31E2D876E39EAAA7AC0C7558910C9A25F3B9FA462223CC142A49A8869325F18E59DE8C6A0075653FCA4CA112846A4D4A794D2D4E298A9455F1A15A975223CB43371DD5517934B155B181BF15ABB4B997821BFF27B028A540A9FD2FCE7C014FF055D8250072A90000000049454E44AE426082'),
       'Staff gauge at Budapest'
from stations where code = 'DU001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-10-02',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001334944415478DAED58CB0DC2300C7DA92271250BA02A2BB00162055660855EE1D81BA330029354D9A01CA9900A074493D01462231510C921B1ACBED8B1FDF2A99883DF322430A949DAE7AD81E65A6E0D5071C1A6EBE8E0D6E9C78DB6F186DF2D929A8EB9D41CCB536F18AFB6D7009A1D2038E0D306D8BA5E33DC562CB727054AA1986B6ECAB40192C093A2E057D837455B72813A00CE4D84B779C87296DF666CCD506D5BE003D81E42597086A6848FEDC0BEB63F831E0E981E5C9E7E11EDBED1E854E94FD5B658C621579D74DE93C1001606981DBE8418B468FB794FBB276F1BAA0188E973F1CE1FAB95BD739320A6547152753976417C22E63DAD0400E79A421253AA18A98AA15450946C4A412556D153154729659F54562B493C7264A1FEE16F45A6DD273F115C859FC02C4A0142ACDF58F31519235413428707EE0000000049454E44AE426082'),
       'Staff gauge at Mohács'
from stations where code = 'DU002';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-03-11',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A63010000013D4944415478DAED584B0E8230107D439AB0850B98A657F006C62B7805AFC0D6B8E3161EC1237812C20D70E9270117225268B11D1317D82EDAE9E74DA76F3A9D002DC12F1102D8AB88C9D90291E4EE5C0075C904D75DC50097BDFAA76CD75A33A74B5259A79AB6AD383B93D6FCF46E276700485EDD2D80DBC1154CBAD5971DB077373B0528618764DAEFC419721FB056AE797800BDC0719661166C0B2E5019C0B274B0569A768EE453A3394DC419723DFD08DD90568951C335C7207589A129160DCA4E98B21E4F7D607B328B4EBB4AFDDFDDA6B5DBBA4D27DD8FDE6000AB12589CBE605BF77B783D79CF50852E215A4589E15A314A871E627015C755CDB923714294A3510100F466DF4B0CAE62B8CA25A48CA2608714D21055FEAE720BA996E5A6EA8F0AAF38EAC994CEF46FC52837D75C7061FE0466851440B4FDE2CC0F3EB055D8422A829F0000000049454E44AE426082'),
       'Staff gauge at Esztergom'
from stations where code = 'DU003';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-04-27',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001404944415478DAED58C18D8330109C8D56E20B0D44C82D5C07A7B4702DA405BED1FDE8E24A4809A904D101795E7212E4831CEC6087DD3B453A643FECC1F2D8CBAC7757406FD0B70D1259D4D87D6CB029B5273740DF2AC9BDED14E476D2BF54EDDE19567C49BA3B1EC6B1D39C4CCEF0D2BB9D9F01200F2CDD03B87E05C914B5FAFB007C46CC2E00CAD5215944966615EA2839D62E754A80227256555885DAAC259A1972B920F1DAA2C2FEAC41A86A64156AB71AB16BC8B8C9EC0E971A5E2563DF94C00E262C9809BE9E79A2B6A4A87A64F32FEF36ED96313F2CFA398AC900DE5B607BFABBC090A9EDFA3D654F5D1AEA60EB631096F0D7F2437514C0E42A8DAB86B3153102CB87590600BAAB2F82C9550A572D09A959C8EA904291A24AEEAA652135AA3C74D35916C5D10453B196BF15CF6A73AF2537F39FC0AA900288F6BF78E71B10A355D8EC3394E60000000049454E44AE426082'),
       'Staff gauge at Paks'
from stations where code = 'DU004';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-11-05',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C40000012A4944415478DAED57CD0DC22014FEB0C433AEA00B34C1013CB8822B7400A7F0E8B95338400F1DC1090C0B18BD5A6BF5A0A96D410BCFA4FE415278217CBCE67DEF7B0093A0B71E3CD8A971EB9585C290EAB950C0860A5665E70E2E2A7DB7D156B5E1CB9364E7B4FCBCA37816B5A1CBDC664004E0B8220943EC0F4B604EFB6D265EA18AF5A388AC6764B12F804EE09F8936A702A5011CAEDB714168F21C84D71D4F6B73B411DF810DF0FD8E101877C862D4B125B83EABEF201F07ECE1C524902DD1D69D5A5325DF95DB6C66879C96569E3A6758028C04B0551F220CFB68EF35DE7DF5A495A104009F3C37C768AE650B7BAAC4F5F354BD46559E96727F628EB5594F55D754D948CA687AAABAA5CA4E52B723364FAAB3FF4815777B84322A78A03FB5A6544901DC812ABD5D00327F5E9B0DF37D9C0000000049454E44AE426082'),
       'Staff gauge at Szeged'
from stations where code = 'TI001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-02-20',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001364944415478DAED57C10D8230147D15E2B9AEA00B90D4013CB8822B30805378F4CC140EC0811198C07401835715D183A6026DA1AD8644ED4F687F7E78FDE4BFFF4A4B18DC6D040FB6B2B0E6571C53D7CC1507F6AE602E067B70551B87AD366F4C3FDD24452B702B5C32D3C634646F93DAA8B41580CB4E230C7AECFEEAD31658EB3E9B5060E22C49D20D1DC748F4E01E3B277E03B4028FE3183F51EDD015C814E028EFC705912A73103D56BCE6DADE16C016F8754608942B9C1334B102DC8CCA2B307DC1B4079380F5545B4E6A4C15FBCADE262B33E4527865669D3905661438F0CF09C3BCDA478977BF7BBA6D43298070D1EDCED17E976CCCA9A28FC753F51E55652614DBE1CEA5A8A76A68AA4C24A5743D55C3526526A9E75FB24CEBD17FA4CAE24C722BDA173E0BB07CEB224B574901A10555B2DD01339F6089106828180000000049454E44AE426082'),
       'Staff gauge at Szolnok'
from stations where code = 'TI002';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-05-08',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001374944415478DAED57C1ADC2300C7DA115E774032416A81406E0C00AACD001988223E74EC1003D300213A02E80CA157E7FE14009B4096D6CA41E20961A5B695E1CF9C5AE2B14F83282079324EC5F72C068C2F57C00AA9C09AEF4C000E72FE3A0D1AE1AEA4B2E49D1FDFE5AEB82E35934D4A0775B9E0040025802F8DB92C0420FE70DB0221E3B028464A76454EB7182940C7EC825F50590041E2709BE22DA2117A82CE078DF8F0B629BE720BEEFF8BFB7471BE913D8023F7B84C0BAC3254513ABC1CD597307F53E606F1B9340F544DB74EA4C95FABDBB2D966EEB16DA2A77E46367C05402C79C19ED93C1BBAF9EBC32940108E7DDE60CEDB562ED4E95BC3F9EAACFA82A773AE93ACC9931EBA91A9A2A9794B29A9EAA61A9724BA9FA435766AFB3BF4815A127B916ED7F4A0238327B920537A5809040952937A0C45FA63CB4AF0B0000000049454E44AE426082'),
       'Staff gauge at Tokaj'
from stations where code = 'TI003';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-08-30',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E855B9C3609648288C96C828283C3C3C1E325A6D919324000001404944415478DAED58518A8330107D8981FEEA0DC41308B99357F077E99FB7E8850A3D41F006DDCF7561B3FBA1B5D12435198A2C9201CD30CCCB849979499449D0852381A344386C0ABCA4465680EE89603DBF08E0DE78EF9A6DBD188ED924F795E1771AEF94C86C31ECDADBF92700E4B66B03E0FBF21ACC7CABFEFA00CE5BCB2E0096932959B85D4F2DBA6DB047862E6D8051E053DBE210D91654A07480EBDB362EAB5D91B37A9CF1E7E6EDED19B8023FEF08997386A1C3123B8397567B06E94F98F76292C98D6CDB41834B25536FEF488C22CA9D15FF23DBAC09A7EF28066142235F81B21F9FF76E430A785C38BD6A89B5EF04AE9ED345A8E9A0A3944AF773125FA8A5651500C08DECC7A8A95484528550CAA90A32A5502556C5972A8C525396B532AD228A4786CEAB43FDADF0C5A9D6DFE41160654726530AE0A1E7B353FE00C1E75AD7FC01DB340000000049454E44AE426082'),
       'Staff gauge at Barcs'
from stations where code = 'DR001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-01-15',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E873AA8C609648467D5FC828283C3C3C1E325AD770E679000001294944415478DAED58410E8320101C90A4D7FA03E30B4CF853BFE0B53D7AEBC79AF802E20F7AAD87D21EB48A8215B689495B36113684D99581010293A01B4704079908E9ACC0336A6605E88608D64341003746B929DB7A527DF522B9FAF67CF4F59592994DAA4DD77609A03DEF69E0DB1138B10FD8667B22785796F431B755DC00FF936D41054A07B8A8D77149E1CA9C145DC47BED661BD5089C81C73B42E28CD056986207F0B4D58E2097095BBC982472856D3BA9F754C9B8B63714461AB66FA73FC0363BF86BBF33436DBEBF7D01B2A6FBAC312BE075AF5C7433CCFBF6E07C0C17E0C6838E7262E86620F18D9B59AD0200B8C17E881BA78A30553E9272BA822C29E45155E153E527A99E65ADCC5611A423C3E7F93FBC56F07CF6641002567666B2A400EE7BC43AED099EC7599FE0B29F930000000049454E44AE426082'),
       'Staff gauge at Győr'
from stations where code = 'RA001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-06-03',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E8AA967D6096487D6950C828283C3C3C1E325A1EB04609000001404944415478DAED58416AC330101CC9825CDD1F18BFC0A03FE50BBE96DEFC8B7C28901718FD203D3681AA3DC8D8B22527AB0D98B4D182E54178B46277672D2434F82691C949A6DCCB1AD45CCFD6003D976CC6219D6C318DDB467BD8B0799522394FF8E7CCF15C3A5C6E5FDB02D3B86E7B00D743288CF293B0EBAF77E023B26D51026F6C490A0275D7A28B922976E972034C22EFDA16FF22DA8A4BD4117273BACF2B9A98E7A2712B7E9F566B7B242EC8D319A188AE70E930E78EE4F96CB8825E0FD8EAC1A4D077A21D3A25A74AE7DADE501869ED7ADEA21F8AB6D8D315E8CCAB796AAA8E4065DCF3446DA80720ABDBB0C2F2DB81EC9D5A1360FED1715265CD18C41BB00A661500482FFA2930A78A912A8AA4A250B125853AAB2A3D5534490D51B6BD3FAB9274E46159FFF5DB0A929F7A793590400EAF33145B5280A4FEDCA3F60BDBE55A36AD6A58B00000000049454E44AE426082'),
       'Staff gauge at Makó'
from stations where code = 'MA001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2025-12-09',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E88C9BAA6096485F6E7DC828283C3C3C1E325A51FBE4CF0000013C4944415478DAED58CB8D8330107D369672251D202A40724F69816BB437BAD886564A05C81D648F9B95D69B0388F807F1CC8103F2489891CDF3586FFCCCC842836F12054C32B53E640D5A6E646B80910B364B43075BA7DD976DE3BD8EB549EEDBE3FF774EE4DA7BEDB9B785D34E7601F0FB99278CFA3B58F5CF15F8C85CB6A881335B9222809E7A0CD9E0D01E43390049E053DFE3106C2B2E5027C0DDED3DAEEA5291AB6E9AF1EF96661BC30B18805F3542959CE131C0C72E60BF379E41AF13B65A9854FA0DDB71D0EC54E9B2B77714C699F4B97F1C8B4BBE882673B66D2EDB5F4063A6E728B5E7084036DB6E83F0DB19EC54A804B7FCE838A9B2662171C36DA25E0500D2619FE2965431529523A9A4ABD892425B54454F559EA46696EDE8F62A928E1C5FB647BCAD88E2B4E13500011C5F5D28B6A400995B1924ED09393959416CFB03970000000049454E44AE426082'),
       'Staff gauge at Csenger'
from stations where code = 'SZ001';
insert into station_photos (station_id, taken_on, photo, caption)
select station_id, date '2026-03-24',
       hextoraw('89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E89BA0736096486E7346C828283C3C3C1E325A212CAC08000001324944415478DAED984B0E82301086FF96266EF506841390F44E5C81AD71C7293C91892720DC4097626275518422453BB3201ADB8476D2F4EB9479C0A44283DF24224C6A8A4CD4902957730D9886099BBE63C08DD32F6A6D331A7E35484EA4E5F76E3C71348BD1B0546C1700AEFB3300ACC9F0650BEC84736AFAB1378058D38FBD2A51599AF1CE6D153F8024785596FC08FB266B2B2EA83D707EFCCC25B94F7392DB1D6FC7D9D8EEC11778A81112EF0E6D8531DBC3E3D9E90E7ADE60B38549A23F587BAA34D8553AC6F672B028C2F3C03627F2420D7600D2C63EB1F6B445E1B3A49C1553BCAEEDE06CD88E20C61F1DC755A6E98DF8464C27B30A00A4637D8A185DC57055484A7945C54E296431ABE8AE0A4BA9CECAA6766715298F1C5966FF705B21B3E1B6800CD753CDEC9402646859E16D0FF46F58285A7AE0230000000049454E44AE426082'),
       'Staff gauge at Gyula'
from stations where code = 'KO001';

update stations set status = 'maintenance' where code = 'DU004';

begin
    acknowledge_alerts('TI001');
end;
/

insert into station_links (upstream_id, downstream_id, distance_km)
select u.station_id, d.station_id, round(u.location.distance_km(d.location), 1)
from (values
    ('DU003', 'DU001'), ('DU001', 'DU004'), ('DU004', 'DU002'),
    ('TI004', 'TI003'), ('TI003', 'TI002'), ('TI002', 'TI001'),
    ('DR001', 'DR002'), ('RA002', 'RA001'), ('RA001', 'DU003'),
    ('MA001', 'TI001'), ('SZ001', 'TI003'), ('KO001', 'TI001'), ('ZA001', 'TI002')
) v (up, down)
join stations u on u.code = v.up
join stations d on d.code = v.down;

insert into calibration_ledger (station_id, calibrated_at, offset_cm, technician)
select station_id,
       to_timestamp(:t0, 'YYYY-MM-DD HH24:MI:SS') - numtodsinterval(station_id * 3, 'DAY'),
       mod(station_id * 7, 5) - 2,
       case mod(station_id, 3) when 0 then 'Kovács Péter' when 1 then 'Nagy Anna' else 'Szabó János' end
from stations
where status <> 'retired'
order by station_id;

insert into field_notes (data)
select json_object(
           '_id' value s.code || '-flood',
           'station' value s.code,
           'observedAt' value to_timestamp(:t0, 'YYYY-MM-DD HH24:MI:SS')
               - numtodsinterval(480 - 6 * s.station_id, 'HOUR'),
           'observer' value case mod(s.station_id, 3) when 0 then 'Kovács Péter' when 1 then 'Nagy Anna'
                                 else 'Szabó János' end,
           'peakLevelCm' value (select max(m.level_cm) from measurements m where m.station_id = s.station_id),
           'iceCover' value false,
           'tags' value json_array('flood', lower(r.name)),
           'note' value 'Flood wave passing ' || s.name
       returning json)
from stations s
join rivers r on r.river_id = s.river_id
where s.status <> 'retired';

commit;

-- Assertions ------------------------------------------------------------------

create assertion no_overlapping_maintenance check (
    not exists (
        select 'x'
        from maintenance_windows a, maintenance_windows b
        where a.station_id = b.station_id
          and a.window_id <> b.window_id
          and a.starts_at < b.ends_at
          and b.starts_at < a.ends_at
    )
);

create assertion alerts_reach_warning_level check (
    not exists (
        select 'x'
        from alerts a, stations s
        where a.station_id = s.station_id
          and a.water_level_cm < s.warning_level_cm
    )
);

-- Materialized view, dimensions, analytic view --------------------------------

create materialized view log on measurements
    with rowid, sequence (station_id, measured_at, level_cm, flow_m3s)
    including new values;

create materialized view daily_summary
    build immediate
    refresh fast on demand
as
select station_id,
       trunc(measured_at) as day,
       min(level_cm) as min_level_cm,
       max(level_cm) as max_level_cm,
       avg(level_cm) as avg_level_cm,
       sum(level_cm) as sum_level_cm,
       count(level_cm) as level_count,
       avg(flow_m3s) as avg_flow_m3s,
       sum(flow_m3s) as sum_flow_m3s,
       count(flow_m3s) as flow_count,
       count(*) as readings
from measurements
group by station_id, trunc(measured_at);

begin
    refresh_daily_summary;
end;
/

create dimension station_geography
    level station is (stations.station_id)
    level river is (rivers.river_id)
    hierarchy flow_path (
        station child of river
        join key (stations.river_id) references river
    )
    attribute station determines (stations.code, stations.name)
    attribute river determines (rivers.name);

create attribute dimension station_attr_dim
using station_directory
attributes (station_id, code, station, river_id, river)
level station
    key station_id
    member name station
    member caption code
    order by station
    determines (river_id)
level river
    key river_id
    member name river
    order by river
all member name 'All rivers';

create hierarchy station_hier using station_attr_dim (station child of river);

create analytic view river_levels_av
using daily_summary
dimension by (
    station_attr_dim key station_id references station_id
    hierarchies (station_hier default)
)
measures (
    readings fact readings,
    peak_level_cm fact max_level_cm aggregate by max,
    level_sum fact sum_level_cm,
    avg_level_cm as (round(level_sum / readings, 1))
)
default measure readings;

-- JSON duality view, property graph -------------------------------------------

create json relational duality view station_dv as
stations @insert @update @nodelete
{
    _id : station_id,
    code : code,
    name : name,
    status : status,
    warningLevelCm : warning_level_cm,
    alarmLevelCm : alarm_level_cm,
    river : rivers @noinsert @noupdate @nodelete { riverId : river_id, name : name },
    maintenance : maintenance_windows @insert @update @delete
    [
        { windowId : window_id, startsAt : starts_at, endsAt : ends_at, note : note }
    ]
};

create property graph river_network
    vertex tables (
        stations key (station_id) label station properties (code, name, status),
        rivers key (river_id) label river properties (name, length_km)
    )
    edge tables (
        station_links key (link_id)
            source key (upstream_id) references stations (station_id)
            destination key (downstream_id) references stations (station_id)
            label flows_to properties (distance_km),
        stations as station_on_river key (station_id)
            source key (station_id) references stations (station_id)
            destination key (river_id) references rivers (river_id)
            label on_river no properties
    );

-- Synonym, database link, queue, scheduler, credential, library, model --------

create synonym readings for measurements;

create database link wds_loopback
    connect to wds identified by "Wds_Test_2026"
    using '//localhost:1521/FREEPDB1';

declare
    n number;
begin
    select count(*) into n from dual@wds_loopback;
end;
/

begin
    dbms_aqadm.create_queue_table(
        queue_table => 'ALERT_QT',
        queue_payload_type => 'ALERT_MESSAGE',
        comment => 'Red alerts for the dispatch service');
    dbms_aqadm.create_queue(queue_name => 'ALERT_QUEUE', queue_table => 'ALERT_QT');
    dbms_aqadm.start_queue(queue_name => 'ALERT_QUEUE');
    hydro_pkg.publish_alerts('red');
    commit;
end;
/

begin
    dbms_scheduler.create_schedule(
        schedule_name => 'NIGHTLY',
        start_date => systimestamp at time zone 'UTC',
        repeat_interval => 'FREQ=DAILY;BYHOUR=2;BYMINUTE=0;BYSECOND=0',
        comments => 'Every night at 02:00 UTC');
    dbms_scheduler.create_program(
        program_name => 'REFRESH_SUMMARY_PRG',
        program_type => 'STORED_PROCEDURE',
        program_action => 'REFRESH_DAILY_SUMMARY',
        enabled => true,
        comments => 'Refreshes DAILY_SUMMARY');
    dbms_scheduler.create_program(
        program_name => 'GATHER_STATS_PRG',
        program_type => 'PLSQL_BLOCK',
        program_action => 'begin dbms_stats.gather_table_stats(user, ''MEASUREMENTS''); end;',
        enabled => true,
        comments => 'Gathers optimizer statistics of MEASUREMENTS');
    dbms_scheduler.create_chain(chain_name => 'NIGHTLY_CHAIN', comments => 'Refresh, then statistics');
    dbms_scheduler.define_chain_step('NIGHTLY_CHAIN', 'REFRESH', 'REFRESH_SUMMARY_PRG');
    dbms_scheduler.define_chain_step('NIGHTLY_CHAIN', 'STATS', 'GATHER_STATS_PRG');
    dbms_scheduler.define_chain_rule('NIGHTLY_CHAIN', 'TRUE', 'START REFRESH', 'START_REFRESH');
    dbms_scheduler.define_chain_rule('NIGHTLY_CHAIN', 'REFRESH COMPLETED', 'START STATS', 'THEN_STATS');
    dbms_scheduler.define_chain_rule('NIGHTLY_CHAIN', 'STATS COMPLETED', 'END', 'CHAIN_DONE');
    dbms_scheduler.enable('NIGHTLY_CHAIN');
    dbms_scheduler.create_job(
        job_name => 'NIGHTLY_JOB',
        job_type => 'CHAIN',
        job_action => 'NIGHTLY_CHAIN',
        schedule_name => 'NIGHTLY',
        enabled => true,
        comments => 'Nightly refresh of the daily summary and statistics');
    dbms_credential.create_credential(
        credential_name => 'GAUGE_UPLOAD',
        username => 'gauge',
        password => 'Wds_Test_2026',
        comments => 'Account for uploading gauge files');
end;
/

create or replace library hydro_libm as '/usr/lib64/libm.so.6';
/

begin
    dbms_data_mining.create_model2(
        model_name => 'FLOW_MODEL',
        mining_function => 'REGRESSION',
        data_query => 'select m.measurement_id, m.level_cm, r.length_km, m.flow_m3s
                       from measurements m
                       join stations s on s.station_id = m.station_id
                       join rivers r on r.river_id = s.river_id
                       where mod(m.measurement_id, 8) = 0',
        set_list => dbms_data_mining.setting_list('ALGO_NAME' => 'ALGO_GENERALIZED_LINEAR_MODEL'),
        case_id_column_name => 'MEASUREMENT_ID',
        target_column_name => 'FLOW_M3S');
end;
/

begin
    dbms_rls.add_policy(
        object_schema => 'HYDRO',
        object_name => 'STATION_AUDIT',
        policy_name => 'STATION_AUDIT_READERS',
        function_schema => 'HYDRO',
        policy_function => 'HYDRO_CTX_PKG.AUDIT_PREDICATE',
        statement_types => 'SELECT');
end;
/

-- Comments, annotations -------------------------------------------------------

comment on table rivers is 'Rivers with their length and the countries they cross';
comment on column rivers.countries is 'ISO 3166-1 alpha-2 codes from source to mouth';
comment on table stations is 'Gauging stations with warning and alarm levels';
comment on column stations.code is 'Two letters for the river, three digits';
comment on column stations.location is 'WGS 84 latitude and longitude';
comment on column stations.hydrograph is 'Average, maximum and spread of the level relative to the alarm level, and log flow';
comment on table measurements is 'Hourly readings of every station, partitioned by month';
comment on column measurements.measured_at is 'UTC';
comment on column measurements.level_m is 'Level in metres';
comment on table alerts is 'Readings at or above the warning level, raised by trigger MEASUREMENT_ALERTS';
comment on table alert_levels is 'Alert colours from green to red';
comment on table maintenance_windows is 'Planned work on a station; windows of a station never overlap';
comment on table station_audit is 'Changes of STATIONS, visible to the owner and HYDRO_CTX_PKG.ENABLE_AUDIT_VIEW callers';
comment on table activity_log is 'Bulk loads into MEASUREMENTS and DDL in schema HYDRO';
comment on table station_links is 'Downstream neighbours along the river network';
comment on table gauge_datums is 'Gauge zero elevations above the Baltic Sea, loaded from GAUGE_DATUMS_EXT';
comment on table rating_curves is 'Stage-discharge relation: flow = coef_a * ((level - zero_flow_cm) / 100) ^ exponent_b';
comment on table level_forecast is 'Session scratch table filled by HYDRO_PKG.STAGE_FORECAST';
comment on table calibration_ledger is 'Tamper-evident record of gauge calibrations';
comment on table field_notes is 'Observer notes as JSON documents';
comment on table latest_levels is 'Most recent reading of every station with its alert level';
comment on table open_alerts is 'Alerts not yet acknowledged';
comment on table station_directory is 'Stations with their river; updatable through an INSTEAD OF trigger';
comment on materialized view daily_summary is 'Daily minimum, maximum and average per station';
comment on operator geo_distance is 'Great-circle distance in kilometres';
comment on indextype geo_indextype is 'Answers GEO_DISTANCE range predicates';
comment on mining model flow_model is 'Predicts the flow from the level and the river length';

alter table rivers annotations (add display 'Rivers');

-- Grants ----------------------------------------------------------------------

begin
    for o in (
        select column_value as name from table(sys.odcivarchar2list(
            'RIVERS', 'STATIONS', 'ALERT_LEVELS', 'MEASUREMENTS', 'ALERTS', 'MAINTENANCE_WINDOWS',
            'STATION_AUDIT', 'ACTIVITY_LOG', 'STATION_LINKS', 'GAUGE_DATUMS', 'RATING_CURVES',
            'LEVEL_FORECAST', 'CALIBRATION_LEDGER', 'FIELD_NOTES', 'GAUGE_DATUMS_EXT',
            'LATEST_LEVELS', 'OPEN_ALERTS', 'ACTIVE_STATIONS', 'STATION_DIRECTORY',
            'DAILY_SUMMARY', 'STATION_DV', 'RIVER_LEVELS_AV'))
    ) loop
        execute immediate 'grant select on ' || o.name || ' to hydro_reader';
    end loop;
    for o in (
        select column_value as name from table(sys.odcivarchar2list(
            'GEO_POINT', 'COUNTRY_LIST', 'CREW_LIST', 'STATION_STATS_ROW', 'STATION_STATS_TAB',
            'LEVEL_STATUS', 'STATION_STATS', 'SPREAD', 'CM_TO_M', 'GEO_DISTANCE', 'GEO_DISTANCE_KM'))
    ) loop
        execute immediate 'grant execute on ' || o.name || ' to hydro_reader';
    end loop;
end;
/

grant select on property graph river_network to hydro_reader;
grant insert, update, delete on measurements to hydro_writer;
grant insert, update, delete on alerts to hydro_writer;
grant insert, update, delete on maintenance_windows to hydro_writer;
grant update on station_directory to hydro_writer;
grant execute on hydro_pkg to hydro_writer;
grant execute on hydro_ctx_pkg to hydro_writer;
grant execute on acknowledge_alerts to hydro_writer;

begin
    dbms_stats.gather_schema_stats(user);
end;
/

-- Logs DDL into ACTIVITY_LOG; dynamic SQL so that dropping the table does not
-- leave an invalid DDL trigger behind.
create or replace trigger schema_ddl_activity
after ddl on schema
begin
    execute immediate 'insert into activity_log (event, object_name) values (:1, :2)'
        using ora_sysevent || ' ' || ora_dict_obj_type, ora_dict_obj_name;
exception
    when others then
        null;
end;
/

comment on table activity_log is 'Bulk loads into MEASUREMENTS and DDL in schema HYDRO';

declare
    bad varchar2(4000);
begin
    dbms_utility.compile_schema(user, compile_all => false);
    select listagg(object_type || ' ' || object_name, ', ') within group (order by object_name) into bad
    from user_objects
    where status <> 'VALID';
    if bad is not null then
        raise_application_error(-20002, 'Invalid objects: ' || bad);
    end if;
end;
/

-- Database-level objects that point into HYDRO --------------------------------

connect system/"&&admin_password"@//localhost/FREEPDB1

create or replace public synonym hydro_stations for hydro.stations;
create or replace public synonym hydro_latest_levels for hydro.latest_levels;

begin
    for o in (
        select column_value as name from table(sys.odcivarchar2list(
            'RIVERS', 'STATIONS', 'MEASUREMENTS', 'ALERTS', 'MAINTENANCE_WINDOWS',
            'LATEST_LEVELS', 'OPEN_ALERTS', 'DAILY_SUMMARY'))
    ) loop
        execute immediate 'create or replace synonym wds.' || o.name || ' for hydro.' || o.name;
    end loop;
end;
/

create audit policy hydro_changes
    actions delete on hydro.alerts, update on hydro.stations, delete on hydro.stations;
audit policy hydro_changes;

set feedback off heading on
column object_type format a24
select object_type, count(*) as objects
from dba_objects
where owner = 'HYDRO'
group by object_type
order by object_type;

select 'measurements' as tbl, count(*) as row_count from hydro.measurements
union all select 'alerts', count(*) from hydro.alerts
union all select 'stations', count(*) from hydro.stations;

exit success
