-- Water Data Studio sample database for SQLite: river gauging stations with
-- generated hourly measurements. load-sample.sh builds waterdata.db from it.
--
-- Object types:
--   tables (rowid, INTEGER PRIMARY KEY AUTOINCREMENT, STRICT, WITHOUT ROWID);
--   views; indexes (unique, composite, descending, partial, expression, on a
--   generated column); constraints (primary key, foreign key with cascade,
--   unique, check, not null, default, collate); generated columns (virtual,
--   stored); triggers (before/after insert, update, delete, INSTEAD OF on a
--   view, RAISE); virtual tables (FTS5, R*Tree); AUTOINCREMENT sequence
--   (sqlite_sequence); statistics (ANALYZE); user_version.
--
-- The data is the same on every run, relative to the current hour (UTC).

pragma foreign_keys = on;
pragma user_version = 1;

-- Tables and constraints ------------------------------------------------------

create table rivers (
    river_id integer primary key autoincrement,
    name text not null collate nocase,
    length_km real not null,
    countries text not null,
    constraint rivers_name_uq unique (name),
    constraint rivers_length_ck check (length_km > 0),
    constraint rivers_countries_ck check (json_valid(countries) and json_type(countries) = 'array')
) strict;

create table stations (
    station_id integer primary key autoincrement,
    code text not null,
    name text not null,
    river_id integer not null references rivers (river_id),
    lat real not null check (lat between -90 and 90),
    lon real not null check (lon between -180 and 180),
    status text not null default 'active',
    warning_level_cm real not null,
    alarm_level_cm real not null,
    installed_on text not null check (date(installed_on) = installed_on),
    constraint stations_code_uq unique (code),
    constraint stations_code_ck check (code glob '[A-Z][A-Z][0-9][0-9][0-9]'),
    constraint stations_status_ck check (status in ('active', 'maintenance', 'retired')),
    constraint alarm_above_warning check (alarm_level_cm > warning_level_cm)
) strict;

create table measurements (
    measurement_id integer primary key,
    station_id integer not null references stations (station_id) on delete cascade,
    measured_at text not null,
    level real not null check (level between -500 and 2000),
    flow_m3s real check (flow_m3s >= 0),
    water_temp_c real,
    level_m real generated always as (round(level / 100.0, 3)) virtual,
    water_temp_f real generated always as (round(water_temp_c * 9 / 5 + 32, 1)) virtual,
    day text generated always as (substr(measured_at, 1, 10)) stored,
    constraint one_reading_per_hour unique (station_id, measured_at)
);

create table alerts (
    alert_no integer primary key autoincrement,
    station_id integer not null references stations (station_id) on delete cascade,
    raised_at text not null,
    level text not null check (level in ('green', 'yellow', 'orange', 'red')),
    water_level real not null,
    acknowledged integer not null default 0 check (acknowledged in (0, 1))
);

-- Alert numbers start at 1000, as the other samples' alert sequence.
insert into sqlite_sequence (name, seq) values ('alerts', 999);

create table maintenance_windows (
    window_id integer primary key autoincrement,
    station_id integer not null references stations (station_id),
    starts_at text not null,
    ends_at text not null,
    note text,
    crew text check (crew is null or json_valid(crew)),
    constraint maintenance_period_ck check (ends_at > starts_at)
) strict;

create table station_audit (
    audit_id integer primary key autoincrement,
    station_id integer not null,
    changed_at text not null default current_timestamp,
    old_row text check (old_row is null or json_valid(old_row)),
    new_row text check (new_row is null or json_valid(new_row))
);

create table daily_summary (
    station_id integer not null references stations (station_id) on delete cascade,
    day text not null,
    min_level real,
    max_level real,
    avg_level real,
    avg_flow_m3s real,
    readings integer not null,
    primary key (station_id, day)
) strict, without rowid;

create table level_thresholds (
    level text primary key,
    rank integer not null unique,
    description text not null
) without rowid;

-- Virtual tables ----------------------------------------------------------------

create virtual table station_search using fts5 (code, name, river, note);

create virtual table station_area using rtree (station_id, min_lat, max_lat, min_lon, max_lon);

-- Indexes ---------------------------------------------------------------------

create index measurements_time on measurements (measured_at);
create index measurements_day on measurements (station_id, day);
create index alerts_open on alerts (station_id) where acknowledged = 0;
create index alerts_raised on alerts (raised_at desc);
create index stations_name on stations (lower(name));
create unique index maintenance_station_start on maintenance_windows (station_id, starts_at);

-- Triggers --------------------------------------------------------------------

create trigger measurement_alert
after insert on measurements
for each row
begin
    insert into alerts (station_id, raised_at, level, water_level)
    select new.station_id, new.measured_at,
           case
               when new.level >= s.alarm_level_cm + 50 then 'red'
               when new.level >= s.alarm_level_cm then 'orange'
               else 'yellow'
           end,
           new.level
      from stations s
     where s.station_id = new.station_id and new.level >= s.warning_level_cm;
end;

create trigger station_audit_update
after update on stations
for each row
begin
    insert into station_audit (station_id, old_row, new_row)
    values (new.station_id,
            json_object('code', old.code, 'name', old.name, 'status', old.status,
                        'warning_level_cm', old.warning_level_cm, 'alarm_level_cm', old.alarm_level_cm),
            json_object('code', new.code, 'name', new.name, 'status', new.status,
                        'warning_level_cm', new.warning_level_cm, 'alarm_level_cm', new.alarm_level_cm));
end;

create trigger station_audit_delete
after delete on stations
for each row
begin
    insert into station_audit (station_id, old_row)
    values (old.station_id,
            json_object('code', old.code, 'name', old.name, 'status', old.status,
                        'warning_level_cm', old.warning_level_cm, 'alarm_level_cm', old.alarm_level_cm));
end;

-- Retired stations keep their history: deleting one does nothing.
create trigger keep_retired_stations
before delete on stations
for each row when old.status = 'retired'
begin
    select raise(ignore);
end;

create trigger no_overlapping_maintenance
before insert on maintenance_windows
for each row
begin
    select raise(abort, 'Overlapping maintenance window')
     where exists (select 1 from maintenance_windows m
                    where m.station_id = new.station_id
                      and m.starts_at < new.ends_at and m.ends_at > new.starts_at);
end;

-- Views -----------------------------------------------------------------------

create view latest_levels as
select s.code,
       s.name as station,
       r.name as river,
       m.measured_at,
       m.level,
       m.flow_m3s,
       case
           when m.level >= s.alarm_level_cm + 50 then 'red'
           when m.level >= s.alarm_level_cm then 'orange'
           when m.level >= s.warning_level_cm then 'yellow'
           else 'green'
       end as status
  from stations s
  join rivers r using (river_id)
  join measurements m on m.station_id = s.station_id
 where m.measured_at = (select max(m2.measured_at) from measurements m2 where m2.station_id = s.station_id);

create view open_alerts as
select a.alert_no, s.code, s.name as station, a.raised_at, a.level, a.water_level
  from alerts a
  join stations s using (station_id)
 where a.acknowledged = 0;

create view station_stats as
select s.code,
       count(*) as readings,
       min(m.level) as min_level,
       max(m.level) as max_level,
       round(avg(m.level), 1) as avg_level,
       round(max(m.level) - min(m.level), 1) as level_spread
  from stations s
  join measurements m using (station_id)
 group by s.code;

-- Deleting from the view acknowledges the alert.
create trigger open_alerts_acknowledge
instead of delete on open_alerts
for each row
begin
    update alerts set acknowledged = 1 where alert_no = old.alert_no;
end;

-- Data ------------------------------------------------------------------------

insert into level_thresholds (level, rank, description) values
    ('green', 0, 'Below the warning level'),
    ('yellow', 1, 'At or above the warning level'),
    ('orange', 2, 'At or above the alarm level'),
    ('red', 3, 'At least 50 cm above the alarm level');

insert into rivers (name, length_km, countries) values
    ('Duna', 2850, '["DE","AT","SK","HU","HR","RS","RO","BG","MD","UA"]'),
    ('Tisza', 966, '["UA","RO","HU","SK","RS"]'),
    ('Dráva', 749, '["IT","AT","SI","HR","HU"]'),
    ('Rába', 311, '["AT","HU"]'),
    ('Maros', 761, '["RO","HU"]'),
    ('Szamos', 418, '["RO","HU"]'),
    ('Körös', 91, '["HU"]'),
    ('Zagyva', 179, '["HU"]');

insert into stations (code, name, river_id, lat, lon, status, warning_level_cm, alarm_level_cm, installed_on) values
    ('DU001', 'Budapest', (select river_id from rivers where name = 'Duna'), 47.4979, 19.0402, 'active', 650.0, 750.0, '1960-04-01'),
    ('DU002', 'Mohács', (select river_id from rivers where name = 'Duna'), 45.9928, 18.6830, 'active', 700.0, 800.0, '1965-06-01'),
    ('DU003', 'Esztergom', (select river_id from rivers where name = 'Duna'), 47.7928, 18.7400, 'active', 600.0, 700.0, '1972-03-15'),
    ('DU004', 'Paks', (select river_id from rivers where name = 'Duna'), 46.6230, 18.8570, 'active', 650.0, 750.0, '1981-09-01'),
    ('TI001', 'Szeged', (select river_id from rivers where name = 'Tisza'), 46.2530, 20.1414, 'active', 700.0, 800.0, '1958-05-20'),
    ('TI002', 'Szolnok', (select river_id from rivers where name = 'Tisza'), 47.1621, 20.1825, 'active', 650.0, 750.0, '1961-07-01'),
    ('TI003', 'Tokaj', (select river_id from rivers where name = 'Tisza'), 48.1196, 21.4106, 'active', 600.0, 700.0, '1970-10-10'),
    ('TI004', 'Vásárosnamény', (select river_id from rivers where name = 'Tisza'), 48.1259, 22.3128, 'retired', 550.0, 650.0, '1955-01-01'),
    ('DR001', 'Barcs', (select river_id from rivers where name = 'Dráva'), 45.9600, 17.4580, 'active', 350.0, 450.0, '1975-04-01'),
    ('DR002', 'Drávaszabolcs', (select river_id from rivers where name = 'Dráva'), 45.8040, 18.2080, 'active', 400.0, 500.0, '1978-08-01'),
    ('RA001', 'Győr', (select river_id from rivers where name = 'Rába'), 47.6875, 17.6504, 'active', 300.0, 400.0, '1968-02-01'),
    ('RA002', 'Szentgotthárd', (select river_id from rivers where name = 'Rába'), 46.9525, 16.2735, 'active', 250.0, 350.0, '1990-05-05'),
    ('MA001', 'Makó', (select river_id from rivers where name = 'Maros'), 46.2190, 20.4800, 'active', 400.0, 500.0, '1966-03-01'),
    ('SZ001', 'Csenger', (select river_id from rivers where name = 'Szamos'), 47.8350, 22.6800, 'active', 450.0, 550.0, '1973-11-11'),
    ('KO001', 'Gyula', (select river_id from rivers where name = 'Körös'), 46.6460, 21.2810, 'active', 500.0, 600.0, '1969-07-07'),
    ('ZA001', 'Jásztelek', (select river_id from rivers where name = 'Zagyva'), 47.4840, 20.0010, 'active', 350.0, 450.0, '1985-09-09');

-- Hourly readings for 90 days: a slow seasonal swing, deterministic noise and
-- a flood wave 20 days ago (6 hours apart per station) that crosses the
-- warning and alarm levels. Paks stops reporting 10 days ago.
insert into measurements (station_id, measured_at, level, flow_m3s, water_temp_c)
with recursive
    hours (i) as (select 0 union all select i + 1 from hours where i < 2160),
    readings as (
        select s.station_id, r.length_km, h.i,
               datetime(strftime('%Y-%m-%d %H:00:00', 'now'), '-90 days', '+' || h.i || ' hours') as measured_at,
               ((h.i * h.i * 7 + h.i * 13 + s.station_id * 101) % 1009) / 1009.0 - 0.5 as noise,
               (h.i - 1680 - 6 * s.station_id) / 36.0 as x,
               s.warning_level_cm as warn,
               s.alarm_level_cm as alarm
          from stations s
          join rivers r using (river_id)
         cross join hours h
         where s.status <> 'retired'
           and not (s.code = 'DU004' and h.i > 1920)
    ),
    levels as (
        select *,
               round(warn * 0.55
                     + warn * 0.2 * sin(i / 24.0 / 45 * 2 * 3.14159265358979 + station_id)
                     + alarm * 0.6 * exp(-min(x * x, 50))
                     + noise * 15, 1) as level
          from readings
    )
select station_id, measured_at, level,
       round(pow(max(level, 0) / 100.0, 1.6) * length_km / 10, 2),
       round(11 + 7 * sin(i / 24.0 / 365 * 2 * 3.14159265358979 + 1) + noise * 2, 1)
  from levels
 order by station_id, i;

insert into maintenance_windows (station_id, starts_at, ends_at, note, crew)
select station_id,
       datetime(strftime('%Y-%m-%d %H:00:00', 'now'), '-10 days'),
       datetime(strftime('%Y-%m-%d %H:00:00', 'now'), '+5 days'),
       'Sensor replacement', '["Kovács Anna","Nagy Péter"]'
  from stations where code = 'DU004'
union all
select station_id,
       datetime(strftime('%Y-%m-%d %H:00:00', 'now'), '-60 days'),
       datetime(strftime('%Y-%m-%d %H:00:00', 'now'), '-58 days'),
       'Gauge calibration', '["Szabó Éva"]'
  from stations where code = 'TI001';

insert into station_search (code, name, river, note)
select s.code, s.name, r.name,
       'Gauge ' || s.code || ' on the ' || r.name || ' river, in service since ' || substr(s.installed_on, 1, 4) || '.'
  from stations s
  join rivers r using (river_id);

insert into station_area (station_id, min_lat, max_lat, min_lon, max_lon)
select station_id, lat - 0.05, lat + 0.05, lon - 0.05, lon + 0.05 from stations;

-- Leaves a row in the audit table through the trigger.
update stations set status = 'maintenance' where code = 'DU004';

-- Szeged's alerts were handled.
update alerts set acknowledged = 1
 where acknowledged = 0 and station_id = (select station_id from stations where code = 'TI001');

insert into daily_summary (station_id, day, min_level, max_level, avg_level, avg_flow_m3s, readings)
select station_id, day, min(level), max(level), round(avg(level), 1), round(avg(flow_m3s), 2), count(*)
  from measurements
 group by station_id, day;

analyze;
