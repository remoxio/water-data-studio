-- Water Data Studio sample database: river gauging stations with generated
-- hourly measurements, and at least one object of each kind the server tree
-- shows. Re-creates the `waterdata` database each time it runs:
--
--   psql -U postgres -v ON_ERROR_STOP=1 -f waterdata.sql
--
-- The data is the same on every run (fixed random seed), relative to now.

\set ON_ERROR_STOP on
set client_encoding = 'UTF8';

drop database if exists waterdata with (force);
-- template0 accepts no connections, so a browser open on template1 cannot block the copy.
create database waterdata template template0;

-- Roles belong to the server, so they can exist from an earlier run.
do $$
begin
    if not exists (select from pg_roles where rolname = 'hydro_readers') then
        create role hydro_readers nologin;
    end if;
    if not exists (select from pg_roles where rolname = 'hydro_writers') then
        create role hydro_writers nologin in role hydro_readers;
    end if;
    if not exists (select from pg_roles where rolname = 'analyst') then
        create role analyst login password 'Wds_Test_2026' in role hydro_readers;
    end if;
end
$$;

\connect waterdata
set client_encoding = 'UTF8';

create schema hydro;
comment on schema hydro is 'River gauging: stations, water levels, flows and alerts';
alter database waterdata set search_path = hydro, public;

-- Equality in the GiST exclusion constraint below needs btree_gist; it lives
-- in its own schema to keep hydro and public uncluttered.
create schema ext;
create extension btree_gist schema ext;

-- Domains ---------------------------------------------------------------------

create domain hydro.station_code as text
    check (value ~ '^[A-Z]{2}[0-9]{3}$');
comment on domain hydro.station_code is 'Two letters for the river, three digits';

create domain hydro.level_cm as numeric(7, 1)
    check (value between -500 and 2000);
comment on domain hydro.level_cm is 'Water level in centimetres above the gauge zero';

-- Datatypes -------------------------------------------------------------------

create type hydro.station_status as enum ('active', 'maintenance', 'retired');
create type hydro.alert_level as enum ('green', 'yellow', 'orange', 'red');
create type hydro.geo_point as (lat double precision, lon double precision);
create type hydro.level_range as range (subtype = numeric);

-- Operators -------------------------------------------------------------------

create function hydro.geo_distance_km(a hydro.geo_point, b hydro.geo_point)
returns double precision
language sql immutable strict
as $$
    select 2 * 6371 * asin(sqrt(
        power(sin(radians(b.lat - a.lat) / 2), 2)
        + cos(radians(a.lat)) * cos(radians(b.lat))
          * power(sin(radians(b.lon - a.lon) / 2), 2)))
$$;
comment on function hydro.geo_distance_km is 'Great-circle distance in kilometres';

create operator hydro.<-> (
    leftarg = hydro.geo_point,
    rightarg = hydro.geo_point,
    function = hydro.geo_distance_km,
    commutator = operator(hydro.<->)
);

-- Aggregates ------------------------------------------------------------------

create function hydro.spread_step(state numeric[], value numeric)
returns numeric[]
language sql immutable
as $$
    select case
        when value is null then state
        when state is null then array[value, value]
        else array[least(state[1], value), greatest(state[2], value)]
    end
$$;

create function hydro.spread_final(state numeric[])
returns numeric
language sql immutable
as $$ select state[2] - state[1] $$;

create aggregate hydro.spread(numeric) (
    sfunc = hydro.spread_step,
    stype = numeric[],
    finalfunc = hydro.spread_final
);
comment on aggregate hydro.spread(numeric) is 'Maximum minus minimum';

-- Tables, sequences and constraints -------------------------------------------

create table hydro.rivers (
    river_id integer generated always as identity primary key,
    name text not null unique,
    length_km numeric(6, 1) not null check (length_km > 0),
    countries text[] not null
);

create table hydro.stations (
    station_id integer generated always as identity primary key,
    code hydro.station_code not null unique,
    name text not null,
    river_id integer not null references hydro.rivers,
    location hydro.geo_point not null,
    status hydro.station_status not null default 'active',
    warning_level_cm hydro.level_cm not null,
    alarm_level_cm hydro.level_cm not null,
    installed_on date not null,
    constraint alarm_above_warning check (alarm_level_cm > warning_level_cm)
);

create table hydro.measurements (
    measurement_id bigint generated always as identity primary key,
    station_id integer not null references hydro.stations on delete cascade,
    measured_at timestamptz not null,
    level hydro.level_cm not null,
    flow_m3s numeric(9, 2) check (flow_m3s >= 0),
    water_temp_c numeric(4, 1),
    constraint one_reading_per_hour unique (station_id, measured_at)
);
comment on table hydro.measurements is 'Hourly readings of every station';

create sequence hydro.alert_number_seq start 1000;

create table hydro.alerts (
    alert_no integer primary key default nextval('hydro.alert_number_seq'),
    station_id integer not null references hydro.stations on delete cascade,
    raised_at timestamptz not null,
    level hydro.alert_level not null,
    water_level hydro.level_cm not null,
    acknowledged boolean not null default false
);
alter sequence hydro.alert_number_seq owned by hydro.alerts.alert_no;

create table hydro.maintenance_windows (
    window_id integer generated always as identity primary key,
    station_id integer not null references hydro.stations,
    during tstzrange not null,
    note text,
    constraint no_overlapping_maintenance
        exclude using gist (station_id with =, during with &&)
);

create table hydro.station_audit (
    audit_id bigint generated always as identity primary key,
    station_id integer not null,
    changed_at timestamptz not null default now(),
    changed_by text not null default current_user,
    old_row jsonb,
    new_row jsonb
);

-- Indexes ---------------------------------------------------------------------

create index measurements_time on hydro.measurements using brin (measured_at);
create index alerts_open on hydro.alerts (station_id) where not acknowledged;
create index stations_name on hydro.stations (lower(name));

-- Functions -------------------------------------------------------------------

create function hydro.level_status(p_station_id integer, p_level numeric)
returns hydro.alert_level
language sql stable
as $$
    select case
        when p_level >= s.alarm_level_cm + 50 then 'red'
        when p_level >= s.alarm_level_cm then 'orange'
        when p_level >= s.warning_level_cm then 'yellow'
        else 'green'
    end::hydro.alert_level
    from hydro.stations s
    where s.station_id = p_station_id
$$;
comment on function hydro.level_status is 'Alert level of a reading at a station';

create function hydro.station_stats(p_code text, p_from timestamptz, p_to timestamptz)
returns table (
    readings bigint,
    min_level numeric,
    max_level numeric,
    avg_level numeric,
    level_spread numeric
)
language sql stable
as $$
    select count(*), min(m.level), max(m.level), round(avg(m.level), 1), hydro.spread(m.level)
    from hydro.measurements m
    join hydro.stations s using (station_id)
    where s.code = p_code and m.measured_at >= p_from and m.measured_at < p_to
$$;

create function hydro.cm_to_m(cm numeric)
returns numeric
language sql immutable strict
as $$ select cm / 100 $$;

-- Triggers --------------------------------------------------------------------

create function hydro.raise_alert()
returns trigger
language plpgsql
as $$
declare
    status hydro.alert_level := hydro.level_status(new.station_id, new.level);
begin
    if status <> 'green' then
        insert into hydro.alerts (station_id, raised_at, level, water_level)
        values (new.station_id, new.measured_at, status, new.level);
    end if;
    return new;
end
$$;

create trigger measurement_alert
    after insert on hydro.measurements
    for each row execute function hydro.raise_alert();

create function hydro.audit_station()
returns trigger
language plpgsql
as $$
begin
    insert into hydro.station_audit (station_id, old_row, new_row)
    values (coalesce(new.station_id, old.station_id), to_jsonb(old), to_jsonb(new));
    return coalesce(new, old);
end
$$;

create trigger station_audit
    after update or delete on hydro.stations
    for each row execute function hydro.audit_station();

-- Rules -----------------------------------------------------------------------

-- Retired stations keep their history: deleting one does nothing.
create rule keep_retired_stations as
    on delete to hydro.stations
    where old.status = 'retired'
    do instead nothing;

-- Views -----------------------------------------------------------------------

create view hydro.latest_levels as
select distinct on (s.station_id)
    s.code,
    s.name as station,
    r.name as river,
    m.measured_at,
    m.level,
    m.flow_m3s,
    hydro.level_status(s.station_id, m.level) as status
from hydro.stations s
join hydro.rivers r using (river_id)
join hydro.measurements m using (station_id)
order by s.station_id, m.measured_at desc;

create view hydro.open_alerts as
select a.alert_no, s.code, s.name as station, a.raised_at, a.level, a.water_level
from hydro.alerts a
join hydro.stations s using (station_id)
where not a.acknowledged;

-- Materialized views ----------------------------------------------------------

create materialized view hydro.daily_summary as
select
    station_id,
    measured_at::date as day,
    min(level) as min_level,
    max(level) as max_level,
    round(avg(level), 1) as avg_level,
    round(avg(flow_m3s), 2) as avg_flow_m3s,
    count(*) as readings
from hydro.measurements
group by station_id, measured_at::date
with no data;

create unique index daily_summary_key on hydro.daily_summary (station_id, day);

-- Procedures ------------------------------------------------------------------

create procedure hydro.refresh_daily_summary()
language plpgsql
as $$
begin
    refresh materialized view hydro.daily_summary;
end
$$;

create procedure hydro.acknowledge_alerts(p_code text)
language sql
as $$
    update hydro.alerts a
    set acknowledged = true
    from hydro.stations s
    where s.station_id = a.station_id and s.code = p_code and not a.acknowledged
$$;

-- Data ------------------------------------------------------------------------


insert into hydro.rivers (name, length_km, countries) values
    ('Duna', 2850, '{DE,AT,SK,HU,HR,RS,RO,BG,MD,UA}'),
    ('Tisza', 966, '{UA,RO,HU,SK,RS}'),
    ('Dráva', 749, '{IT,AT,SI,HR,HU}'),
    ('Rába', 311, '{AT,HU}'),
    ('Maros', 761, '{RO,HU}'),
    ('Szamos', 418, '{RO,HU}'),
    ('Körös', 91, '{HU}'),
    ('Zagyva', 179, '{HU}');

insert into hydro.stations
    (code, name, river_id, location, status, warning_level_cm, alarm_level_cm, installed_on)
select v.code, v.name, r.river_id, row(v.lat, v.lon)::hydro.geo_point,
       v.status::hydro.station_status, v.warn, v.alarm, v.installed::date
from (values
    ('DU001', 'Budapest', 'Duna', 47.4979, 19.0402, 'active', 650, 750, '1960-04-01'),
    ('DU002', 'Mohács', 'Duna', 45.9928, 18.6830, 'active', 700, 800, '1965-06-01'),
    ('DU003', 'Esztergom', 'Duna', 47.7928, 18.7400, 'active', 600, 700, '1972-03-15'),
    ('DU004', 'Paks', 'Duna', 46.6230, 18.8570, 'active', 650, 750, '1981-09-01'),
    ('TI001', 'Szeged', 'Tisza', 46.2530, 20.1414, 'active', 700, 800, '1958-05-20'),
    ('TI002', 'Szolnok', 'Tisza', 47.1621, 20.1825, 'active', 650, 750, '1961-07-01'),
    ('TI003', 'Tokaj', 'Tisza', 48.1196, 21.4106, 'active', 600, 700, '1970-10-10'),
    ('TI004', 'Vásárosnamény', 'Tisza', 48.1259, 22.3128, 'retired', 550, 650, '1955-01-01'),
    ('DR001', 'Barcs', 'Dráva', 45.9600, 17.4580, 'active', 350, 450, '1975-04-01'),
    ('DR002', 'Drávaszabolcs', 'Dráva', 45.8040, 18.2080, 'active', 400, 500, '1978-08-01'),
    ('RA001', 'Győr', 'Rába', 47.6875, 17.6504, 'active', 300, 400, '1968-02-01'),
    ('RA002', 'Szentgotthárd', 'Rába', 46.9525, 16.2735, 'active', 250, 350, '1990-05-05'),
    ('MA001', 'Makó', 'Maros', 46.2190, 20.4800, 'active', 400, 500, '1966-03-01'),
    ('SZ001', 'Csenger', 'Szamos', 47.8350, 22.6800, 'active', 450, 550, '1973-11-11'),
    ('KO001', 'Gyula', 'Körös', 46.6460, 21.2810, 'active', 500, 600, '1969-07-07'),
    ('ZA001', 'Jásztelek', 'Zagyva', 47.4840, 20.0010, 'active', 350, 450, '1985-09-09')
) as v (code, name, river, lat, lon, status, warn, alarm, installed)
join hydro.rivers r on r.name = v.river;

-- Hourly readings for 90 days: a slow swing, noise, and a flood wave about
-- 20 days ago (a few hours apart per station) that crosses the warning and
-- alarm levels, so the alert trigger has work to do. Paks stops reporting
-- 10 days ago, when its maintenance starts. Values depend only on the hour
-- (h) within the 90 days, so every load gives the same data.
insert into hydro.measurements (station_id, measured_at, level, flow_m3s, water_temp_c)
select
    g.station_id,
    g.t,
    g.level,
    round((power(greatest(g.level, 0) / 100.0, 1.6) * g.length_km / 10)::numeric, 2),
    round((11 + 7 * sin(g.h / 24.0 / 365 * 2 * pi()) + g.noise * 2)::numeric, 1)
from (
    select
        s.station_id,
        r.length_km,
        t.t,
        t.h,
        n.noise,
        round((
            s.warning_level_cm * 0.55
            + s.warning_level_cm * 0.2 * sin(t.h / 24.0 / 45 * 2 * pi() + s.station_id)
            -- Capped exponent: far from the peak, exp() would underflow.
            + s.alarm_level_cm * 0.6 * exp(-least(power(
                extract(epoch from t.t - (date_trunc('hour', now()) - interval '20 days'
                                          + s.station_id * interval '6 hours'))::float8
                / 86400 / 1.5, 2), 50))
            + n.noise * 15
        )::numeric, 1) as level
    from hydro.stations s
    join hydro.rivers r using (river_id)
    cross join lateral (
        select date_trunc('hour', now()) - interval '90 days' + h * interval '1 hour', h
        from generate_series(0, 90 * 24) as h
    ) as t (t, h)
    -- Pseudo-random in [-0.5, 0.5).
    cross join lateral (
        select ((t.h * 7919 + s.station_id * 104729) % 1000) / 1000.0 - 0.5
    ) as n (noise)
    where s.status <> 'retired'
      and not (s.code = 'DU004' and t.t > now() - interval '10 days')
) as g;

insert into hydro.maintenance_windows (station_id, during, note)
select station_id, tstzrange(now() - interval '10 days', now() + interval '5 days'), 'Sensor replacement'
from hydro.stations where code = 'DU004'
union all
select station_id, tstzrange(now() - interval '60 days', now() - interval '58 days'), 'Gauge calibration'
from hydro.stations where code = 'TI001';

-- Leaves a row in the audit table through the trigger.
update hydro.stations set status = 'maintenance' where code = 'DU004';

-- Szeged's alerts were handled.
call hydro.acknowledge_alerts('TI001');
call hydro.refresh_daily_summary();

-- Groups and users ------------------------------------------------------------

grant usage on schema hydro to hydro_readers;
grant select on all tables in schema hydro to hydro_readers;
grant insert, update, delete on hydro.measurements, hydro.alerts to hydro_writers;
grant connect on database waterdata to hydro_readers;

analyze;
