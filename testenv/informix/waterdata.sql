-- Water Data Studio sample database for IBM Informix 14.10: river gauging
-- stations with generated hourly measurements. Re-creates `waterdata` on
-- every run (load-sample.sh runs it with DBACCNOIGN=1 dbaccess - waterdata.sql).
--
-- Object types:
--   database WITH LOG; tables (SERIAL, BIGSERIAL, fragmented by expression and
--   round robin, typed table hierarchy, RAW, EXTERNAL); views; indexes (unique,
--   composite, descending, cluster, functional); constraints (primary key,
--   foreign key with cascade, unique, check, not null, default); triggers
--   (insert, update, delete, INSTEAD OF on a view, trigger routine); SPL
--   procedures and functions (incl. an iterator); user-defined aggregate;
--   sequence; synonyms (public, private); distinct types; user-defined cast;
--   named row types (incl. inheritance); SET, LIST and MULTISET columns; JSON
--   and TEXT columns; roles and grants; LBAC security label component, policy
--   and labels; session-open procedure (sysdbopen); statistics.
--
-- The data is the same on every run, relative to the current hour.

drop database if exists waterdata;
create database waterdata in rootdbs with log;

-- Types -----------------------------------------------------------------------

create distinct type celsius as decimal(4, 1);
create distinct type fahrenheit as decimal(5, 1);

create row type geo_point_t (lat float, lon float);
create row type spread_state_t (lo decimal(9, 2), hi decimal(9, 2));

create row type instrument_t (
    instrument_id integer,
    station_id integer,
    serial_no varchar(20),
    installed_on date
);
create row type radar_gauge_t (range_m decimal(5, 1)) under instrument_t;
create row type pressure_probe_t (depth_m decimal(5, 2)) under instrument_t;

create function c_to_f(c celsius) returning fahrenheit with (not variant);
    return (c::decimal(4, 1) * 9 / 5 + 32)::decimal(5, 1)::fahrenheit;
end function;

create explicit cast (celsius as fahrenheit with c_to_f);

-- Tables, sequences and constraints -------------------------------------------

create table rivers (
    river_id serial not null,
    name varchar(40) not null,
    length_km decimal(6, 1) not null,
    countries set(char(2) not null) not null,
    primary key (river_id) constraint rivers_pk,
    unique (name) constraint rivers_name_uq,
    check (length_km > 0) constraint rivers_length_ck
);

create table stations (
    station_id serial not null,
    code char(5) not null,
    name varchar(40) not null,
    river_id integer not null,
    location geo_point_t not null,
    status varchar(12) default 'active' not null,
    warning_level_cm decimal(7, 1) not null,
    alarm_level_cm decimal(7, 1) not null,
    installed_on date not null,
    primary key (station_id) constraint stations_pk,
    unique (code) constraint stations_code_uq,
    foreign key (river_id) references rivers (river_id) constraint stations_river_fk,
    check (status in ('active', 'maintenance', 'retired')) constraint stations_status_ck,
    check (alarm_level_cm > warning_level_cm) constraint alarm_above_warning
);

create table measurements (
    measurement_id bigserial not null,
    station_id integer not null,
    measured_at datetime year to second not null,
    level decimal(7, 1) not null,
    flow_m3s decimal(9, 2),
    water_temp_c celsius,
    primary key (measurement_id) constraint measurements_pk,
    unique (station_id, measured_at) constraint one_reading_per_hour,
    foreign key (station_id) references stations (station_id) on delete cascade
        constraint measurements_station_fk,
    check (level between -500 and 2000) constraint measurements_level_ck,
    check (flow_m3s >= 0) constraint measurements_flow_ck
)
fragment by expression
    partition p_duna (station_id <= 4) in rootdbs,
    partition p_tisza (station_id between 5 and 8) in rootdbs,
    partition p_tributaries (station_id between 9 and 16) in rootdbs,
    partition p_other remainder in rootdbs;

create sequence alert_number_seq start with 1000;

create table alerts (
    alert_no integer not null,
    station_id integer not null,
    raised_at datetime year to second not null,
    level varchar(6) not null,
    water_level decimal(7, 1) not null,
    acknowledged boolean default 'f' not null,
    primary key (alert_no) constraint alerts_pk,
    foreign key (station_id) references stations (station_id) on delete cascade
        constraint alerts_station_fk,
    check (level in ('green', 'yellow', 'orange', 'red')) constraint alerts_level_ck
)
fragment by round robin
    partition alerts_p1 in rootdbs,
    partition alerts_p2 in rootdbs;

create table maintenance_windows (
    window_id serial not null,
    station_id integer not null,
    starts_at datetime year to second not null,
    ends_at datetime year to second not null,
    note lvarchar(200),
    crew list(varchar(30) not null),
    parts multiset(varchar(20) not null),
    primary key (window_id) constraint maintenance_windows_pk,
    foreign key (station_id) references stations (station_id) constraint maintenance_station_fk,
    check (ends_at > starts_at) constraint maintenance_period_ck
);

create table station_photos (
    station_id integer not null,
    taken_on date not null,
    photo byte in table,
    caption varchar(100),
    primary key (station_id) constraint station_photos_pk,
    foreign key (station_id) references stations (station_id) on delete cascade
        constraint station_photos_station_fk
);

create table station_audit (
    audit_id bigserial not null,
    station_id integer not null,
    changed_at datetime year to second default current year to second not null,
    changed_by varchar(32) default user not null,
    old_row json,
    new_row json,
    primary key (audit_id) constraint station_audit_pk
);

create table station_notes (
    station_id integer not null,
    note text in table,
    primary key (station_id) constraint station_notes_pk,
    foreign key (station_id) references stations (station_id) on delete cascade
        constraint station_notes_station_fk
);

create table daily_summary (
    station_id integer not null,
    day date not null,
    min_level decimal(7, 1),
    max_level decimal(7, 1),
    avg_level decimal(7, 1),
    avg_flow_m3s decimal(9, 2),
    readings integer
);

create table instruments of type instrument_t (
    primary key (instrument_id) constraint instruments_pk,
    foreign key (station_id) references stations (station_id) on delete cascade
        constraint instruments_station_fk
);
create table radar_gauges of type radar_gauge_t under instruments;
create table pressure_probes of type pressure_probe_t under instruments;

create raw table measurement_import (
    station_code char(5),
    measured_at datetime year to second,
    level decimal(7, 1)
);

create external table station_export (
    code char(5),
    name varchar(40),
    river varchar(40),
    lat float,
    lon float,
    status varchar(12)
)
using (datafiles ('DISK:/opt/ibm/data/waterdata_station_export.unl'), format 'delimited');

-- Indexes ---------------------------------------------------------------------

create function lower_name(s varchar(40)) returning varchar(40) with (not variant);
    return lower(s);
end function;

create index measurements_time on measurements (measured_at);
create index alerts_open on alerts (station_id, acknowledged);
create index alerts_raised on alerts (raised_at desc);
create index stations_name on stations (lower_name(name));
create unique cluster index daily_summary_key on daily_summary (station_id, day);

-- Functions -------------------------------------------------------------------

create function geo_distance_km(a geo_point_t, b geo_point_t)
    returning float with (not variant);
    define r float;
    let r = 3.14159265358979 / 180;
    return 2 * 6371 * asin(sqrt(
        pow(sin((b.lat - a.lat) * r / 2), 2)
        + cos(a.lat * r) * cos(b.lat * r) * pow(sin((b.lon - a.lon) * r / 2), 2)));
end function;

create function cm_to_m(cm decimal(7, 1)) returning decimal(8, 3) with (not variant);
    return cm / 100;
end function;

create function level_status(p_station_id integer, p_level decimal(7, 1)) returning varchar(6);
    define v_warning, v_alarm decimal(7, 1);
    select warning_level_cm, alarm_level_cm into v_warning, v_alarm
      from stations where station_id = p_station_id;
    if p_level >= v_alarm + 50 then
        return 'red';
    elif p_level >= v_alarm then
        return 'orange';
    elif p_level >= v_warning then
        return 'yellow';
    end if;
    return 'green';
end function;

-- Aggregates ------------------------------------------------------------------

create function spread_init(dummy decimal) returning spread_state_t with (not variant);
    return null::spread_state_t;
end function;

create function spread_iter(s spread_state_t, v decimal) returning spread_state_t with (not variant);
    if v is null then
        return s;
    end if;
    if s is null then
        return row(v, v)::spread_state_t;
    end if;
    return row(case when v < s.lo then v else s.lo end,
               case when v > s.hi then v else s.hi end)::spread_state_t;
end function;

create function spread_combine(a spread_state_t, b spread_state_t) returning spread_state_t with (not variant);
    if a is null then
        return b;
    end if;
    if b is null then
        return a;
    end if;
    return row(case when b.lo < a.lo then b.lo else a.lo end,
               case when b.hi > a.hi then b.hi else a.hi end)::spread_state_t;
end function;

create function spread_final(s spread_state_t) returning decimal(9, 2) with (not variant);
    if s is null then
        return null;
    end if;
    return s.hi - s.lo;
end function;

create aggregate spread with (
    init = spread_init,
    iter = spread_iter,
    combine = spread_combine,
    final = spread_final
);

create function station_stats(p_code char(5), p_from datetime year to second, p_to datetime year to second)
    returning bigint as readings, decimal(7, 1) as min_level, decimal(7, 1) as max_level,
              decimal(7, 1) as avg_level, decimal(9, 2) as level_spread;
    define v_readings bigint;
    define v_min, v_max, v_avg decimal(7, 1);
    define v_spread decimal(9, 2);
    select count(*), min(m.level), max(m.level), round(avg(m.level), 1), spread(m.level)
      into v_readings, v_min, v_max, v_avg, v_spread
      from measurements m, stations s
     where s.station_id = m.station_id and s.code = p_code
       and m.measured_at >= p_from and m.measured_at < p_to;
    return v_readings, v_min, v_max, v_avg, v_spread;
end function;

create function river_stations(p_river varchar(40))
    returning char(5) as code, varchar(40) as station, varchar(12) as status;
    define v_code char(5);
    define v_name varchar(40);
    define v_status varchar(12);
    foreach select s.code, s.name, s.status into v_code, v_name, v_status
              from stations s, rivers r
             where r.river_id = s.river_id and r.name = p_river
             order by s.code
        return v_code, v_name, v_status with resume;
    end foreach;
end function;

-- Triggers --------------------------------------------------------------------

create procedure raise_alert(p_station_id integer, p_at datetime year to second, p_level decimal(7, 1))
    define v_status varchar(6);
    let v_status = level_status(p_station_id, p_level);
    if v_status <> 'green' then
        insert into alerts (alert_no, station_id, raised_at, level, water_level)
        values (alert_number_seq.nextval, p_station_id, p_at, v_status, p_level);
    end if;
end procedure;

create trigger measurement_alert insert on measurements
    referencing new as n
    for each row (execute procedure raise_alert(n.station_id, n.measured_at, n.level));

create procedure audit_station()
    referencing old as o new as n for stations;
    define v_old, v_new lvarchar(400);
    let v_old = '{"code":"' || o.code || '","name":"' || o.name || '","status":"' || o.status
        || '","warning_level_cm":' || o.warning_level_cm || ',"alarm_level_cm":' || o.alarm_level_cm || '}';
    if deleting then
        insert into station_audit (station_id, old_row) values (o.station_id, v_old::json);
    else
        let v_new = '{"code":"' || n.code || '","name":"' || n.name || '","status":"' || n.status
            || '","warning_level_cm":' || n.warning_level_cm || ',"alarm_level_cm":' || n.alarm_level_cm || '}';
        insert into station_audit (station_id, old_row, new_row) values (n.station_id, v_old::json, v_new::json);
    end if;
end procedure;

create trigger station_audit_update update on stations
    for each row (execute procedure audit_station() with trigger references);

create trigger station_audit_delete delete on stations
    for each row (execute procedure audit_station() with trigger references);

create procedure refuse_retired_delete(p_code char(5))
    raise exception -746, 0, 'Station ' || p_code || ' is retired; its history is kept';
end procedure;

create trigger keep_retired_stations delete on stations
    referencing old as o
    for each row when (o.status = 'retired') (execute procedure refuse_retired_delete(o.code));

create procedure check_maintenance_overlap(p_window_id integer, p_station_id integer,
                                           p_from datetime year to second, p_to datetime year to second)
    define v_overlaps integer;
    select count(*) into v_overlaps from maintenance_windows
     where station_id = p_station_id and window_id <> p_window_id
       and starts_at < p_to and ends_at > p_from;
    if v_overlaps > 0 then
        raise exception -746, 0, 'Overlapping maintenance window';
    end if;
end procedure;

create trigger no_overlapping_maintenance insert on maintenance_windows
    referencing new as n
    for each row (execute procedure check_maintenance_overlap(n.window_id, n.station_id, n.starts_at, n.ends_at));

-- Views -----------------------------------------------------------------------

create view latest_levels (code, station, river, measured_at, level, flow_m3s, status) as
select s.code, s.name, r.name, m.measured_at, m.level, m.flow_m3s, level_status(s.station_id, m.level)
  from stations s, rivers r, measurements m
 where r.river_id = s.river_id
   and m.station_id = s.station_id
   and m.measured_at = (select max(m2.measured_at) from measurements m2 where m2.station_id = s.station_id);

create view open_alerts (alert_no, code, station, raised_at, level, water_level) as
select a.alert_no, s.code, s.name, a.raised_at, a.level, a.water_level
  from alerts a, stations s
 where s.station_id = a.station_id and a.acknowledged = 'f';

-- Deleting from the view acknowledges the alert.
create trigger open_alerts_acknowledge instead of delete on open_alerts
    referencing old as o
    for each row (update alerts set acknowledged = 't' where alert_no = o.alert_no);

-- Procedures ------------------------------------------------------------------

create procedure refresh_daily_summary()
    delete from daily_summary;
    insert into daily_summary (station_id, day, min_level, max_level, avg_level, avg_flow_m3s, readings)
    select station_id, date(measured_at), min(level), max(level), round(avg(level), 1),
           round(avg(flow_m3s), 2), count(*)
      from measurements
     group by 1, 2;
end procedure;

create procedure acknowledge_alerts(p_code char(5))
    update alerts set acknowledged = 't'
     where acknowledged = 'f'
       and station_id = (select station_id from stations where code = p_code);
end procedure;

-- Hourly readings for 90 days: a slow seasonal swing, deterministic noise and
-- a flood wave 20 days ago (6 hours apart per station) that crosses the
-- warning and alarm levels. Paks stops reporting 10 days ago.
create procedure generate_measurements()
    define v_sid, v_last, i integer;
    define v_code char(5);
    define v_status varchar(12);
    define v_warning, v_alarm, v_level decimal(7, 1);
    define v_length decimal(6, 1);
    define v_t0 datetime year to second;
    define v_days, v_noise, v_x, v_flood float;

    let v_t0 = extend(current year to hour, year to second) - 90 units day;
    for v_sid = 1 to 16
        select s.code, s.status, s.warning_level_cm, s.alarm_level_cm, r.length_km
          into v_code, v_status, v_warning, v_alarm, v_length
          from stations s, rivers r
         where r.river_id = s.river_id and s.station_id = v_sid;
        if v_status = 'retired' then
            continue for;
        end if;
        let v_last = 2160;
        if v_code = 'DU004' then
            let v_last = 1920;
        end if;
        begin work;
        for i = 0 to v_last
            let v_days = i / 24.0;
            let v_noise = mod(i * i * 7 + i * 13 + v_sid * 101, 1009) / 1009.0 - 0.5;
            let v_x = (i - 1680 - 6 * v_sid) / 36.0;
            let v_flood = 0;
            if v_x * v_x < 50 then
                let v_flood = exp(-(v_x * v_x));
            end if;
            let v_level = round(v_warning * 0.55
                + v_warning * 0.2 * sin(v_days / 45 * 2 * 3.14159265358979 + v_sid)
                + v_alarm * 0.6 * v_flood
                + v_noise * 15, 1);
            insert into measurements (station_id, measured_at, level, flow_m3s, water_temp_c)
            values (v_sid, v_t0 + i units hour, v_level,
                    round(case when v_level > 0 then pow(v_level / 100, 1.6) else 0 end * v_length / 10, 2),
                    round(11 + 7 * sin(v_days / 365 * 2 * 3.14159265358979 + 1) + v_noise * 2, 1)::decimal(4, 1)::celsius);
        end for;
        commit work;
    end for;
end procedure;

-- LBAC objects; creating them needs DBSECADM, which is taken back afterwards.
grant dbsecadm to informix;
create security label component sensitivity array ['restricted', 'internal', 'public'];
create security policy station_policy components sensitivity;
create security label station_policy.internal component sensitivity 'internal';
create security label station_policy.public component sensitivity 'public';
revoke dbsecadm from informix;

create procedure public.sysdbopen()
    set lock mode to wait 10;
end procedure;

-- Synonyms --------------------------------------------------------------------

create synonym gauges for stations;
create private synonym readings for measurements;

-- Data ------------------------------------------------------------------------

insert into rivers (name, length_km, countries) values ('Duna', 2850, set{'DE','AT','SK','HU','HR','RS','RO','BG','MD','UA'});
insert into rivers (name, length_km, countries) values ('Tisza', 966, set{'UA','RO','HU','SK','RS'});
insert into rivers (name, length_km, countries) values ('Dráva', 749, set{'IT','AT','SI','HR','HU'});
insert into rivers (name, length_km, countries) values ('Rába', 311, set{'AT','HU'});
insert into rivers (name, length_km, countries) values ('Maros', 761, set{'RO','HU'});
insert into rivers (name, length_km, countries) values ('Szamos', 418, set{'RO','HU'});
insert into rivers (name, length_km, countries) values ('Körös', 91, set{'HU'});
insert into rivers (name, length_km, countries) values ('Zagyva', 179, set{'HU'});

-- The database keeps the default ISO 8859-1 locale (JDBC connects without
-- DB_LOCALE), which cannot store the name Gyor with its accent; the Rába gauge
-- is at Árpás instead.
create procedure add_station(p_code char(5), p_name varchar(40), p_river varchar(40), p_lat float, p_lon float,
                             p_status varchar(12), p_warning decimal(7, 1), p_alarm decimal(7, 1), p_installed date)
    insert into stations (code, name, river_id, location, status, warning_level_cm, alarm_level_cm, installed_on)
    select p_code, p_name, river_id, row(p_lat, p_lon)::geo_point_t, p_status, p_warning, p_alarm, p_installed
      from rivers where name = p_river;
end procedure;

execute procedure add_station('DU001', 'Budapest', 'Duna', 47.4979, 19.0402, 'active', 650, 750, mdy(4, 1, 1960));
execute procedure add_station('DU002', 'Mohács', 'Duna', 45.9928, 18.6830, 'active', 700, 800, mdy(6, 1, 1965));
execute procedure add_station('DU003', 'Esztergom', 'Duna', 47.7928, 18.7400, 'active', 600, 700, mdy(3, 15, 1972));
execute procedure add_station('DU004', 'Paks', 'Duna', 46.6230, 18.8570, 'active', 650, 750, mdy(9, 1, 1981));
execute procedure add_station('TI001', 'Szeged', 'Tisza', 46.2530, 20.1414, 'active', 700, 800, mdy(5, 20, 1958));
execute procedure add_station('TI002', 'Szolnok', 'Tisza', 47.1621, 20.1825, 'active', 650, 750, mdy(7, 1, 1961));
execute procedure add_station('TI003', 'Tokaj', 'Tisza', 48.1196, 21.4106, 'active', 600, 700, mdy(10, 10, 1970));
execute procedure add_station('TI004', 'Vásárosnamény', 'Tisza', 48.1259, 22.3128, 'retired', 550, 650, mdy(1, 1, 1955));
execute procedure add_station('DR001', 'Barcs', 'Dráva', 45.9600, 17.4580, 'active', 350, 450, mdy(4, 1, 1975));
execute procedure add_station('DR002', 'Drávaszabolcs', 'Dráva', 45.8040, 18.2080, 'active', 400, 500, mdy(8, 1, 1978));
execute procedure add_station('RA001', 'Árpás', 'Rába', 47.5150, 17.3950, 'active', 300, 400, mdy(2, 1, 1968));
execute procedure add_station('RA002', 'Szentgotthárd', 'Rába', 46.9525, 16.2735, 'active', 250, 350, mdy(5, 5, 1990));
execute procedure add_station('MA001', 'Makó', 'Maros', 46.2190, 20.4800, 'active', 400, 500, mdy(3, 1, 1966));
execute procedure add_station('SZ001', 'Csenger', 'Szamos', 47.8350, 22.6800, 'active', 450, 550, mdy(11, 11, 1973));
execute procedure add_station('KO001', 'Gyula', 'Körös', 46.6460, 21.2810, 'active', 500, 600, mdy(7, 7, 1969));
execute procedure add_station('ZA001', 'Jásztelek', 'Zagyva', 47.4840, 20.0010, 'active', 350, 450, mdy(9, 9, 1985));

drop procedure add_station;

execute procedure generate_measurements();

insert into maintenance_windows (station_id, starts_at, ends_at, note, crew, parts)
select station_id, extend(current year to hour, year to second) - 10 units day,
       extend(current year to hour, year to second) + 5 units day, 'Sensor replacement',
       list{'Kovács Anna', 'Nagy Péter'}, multiset{'radar sensor', 'cable', 'cable'}
  from stations where code = 'DU004';
insert into maintenance_windows (station_id, starts_at, ends_at, note, crew, parts)
select station_id, extend(current year to hour, year to second) - 60 units day,
       extend(current year to hour, year to second) - 58 units day, 'Gauge calibration',
       list{'Szabó Éva'}, multiset{'staff gauge'}
  from stations where code = 'TI001';

insert into radar_gauges (instrument_id, station_id, serial_no, installed_on, range_m)
select station_id, station_id, 'RG-' || code, mdy(1, 1, 2015) + station_id * 37, 10 + mod(station_id, 4) * 5
  from stations where status <> 'retired';
insert into pressure_probes (instrument_id, station_id, serial_no, installed_on, depth_m)
select 100 + station_id, station_id, 'PP-' || code, mdy(6, 1, 2010) + station_id * 53, 2.5 + mod(station_id, 3) * 0.75
  from stations where code[1, 2] in ('DU', 'TI');

insert into measurement_import (station_code, measured_at, level)
select s.code, m.measured_at, m.level
  from measurements m, stations s
 where s.station_id = m.station_id and m.measured_at = extend(current year to hour, year to second);

unload to '/tmp/waterdata_station_notes.unl'
select station_id, 'Gauge ' || code || ' on the ' || (select r.name from rivers r where r.river_id = s.river_id)
       || ' river, in service since ' || year(installed_on) || '.'
  from stations s;
load from '/tmp/waterdata_station_notes.unl' insert into station_notes;

insert into station_export (code, name, river, lat, lon, status)
select s.code, s.name, r.name, s.location.lat, s.location.lon, s.status
  from stations s, rivers r
 where r.river_id = s.river_id;

-- Photos of the staff gauges: PNG in a BYTE column, loaded from hex.
load from '/tmp/waterdata_station_photos.unl' insert into station_photos;

-- Leaves a row in the audit table through the trigger.
update stations set status = 'maintenance' where code = 'DU004';

-- Szeged's alerts were handled.
execute procedure acknowledge_alerts('TI001');
execute procedure refresh_daily_summary();

-- Roles and users -------------------------------------------------------------

create role hydro_readers;
create role hydro_writers;
grant hydro_readers to hydro_writers;

grant select on rivers to hydro_readers;
grant select on stations to hydro_readers;
grant select on measurements to hydro_readers;
grant select on alerts to hydro_readers;
grant select on maintenance_windows to hydro_readers;
grant select on station_audit to hydro_readers;
grant select on station_notes to hydro_readers;
grant select on daily_summary to hydro_readers;
grant select on instruments to hydro_readers;
grant select on latest_levels to hydro_readers;
grant select on open_alerts to hydro_readers;
grant execute on function station_stats to hydro_readers;
grant execute on function river_stations to hydro_readers;
grant insert, update, delete on measurements to hydro_writers;
grant insert, update, delete on alerts to hydro_writers;
grant delete on open_alerts to hydro_writers;
grant execute on procedure acknowledge_alerts to hydro_writers;

grant connect to analyst;
grant hydro_readers to analyst;
grant default role hydro_readers to analyst;

update statistics medium;
update statistics for procedure;
