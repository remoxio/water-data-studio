-- Water Data Studio sample database for Apache Hive 4: river gauging stations
-- with generated hourly measurements. Re-creates the `waterdata` database;
-- load-sample.sh runs it after cleanup.hql and before procedures.hql:
--
--   beeline -u jdbc:hive2://localhost:10000/ -n hive \
--       --hivevar now_epoch=$(( $(date +%s) / 3600 * 3600 )) -f waterdata.hql
--
-- Object types: database, managed ACID ORC tables, an insert-only
-- transactional table, a partitioned and bucketed table, an external table,
-- an Iceberg table, views, a materialized view, constraints (primary key,
-- foreign key, unique, not null, default, check), table and column comments,
-- permanent functions (UDF, UDAF, UDTF), roles with grants, a scheduled
-- query, a data connector and a resource plan. HPL/SQL stored procedures are
-- in procedures.hql.

SET hive.strict.checks.cartesian.product=false;
SET hive.exec.dynamic.partition.mode=nonstrict;

DROP DATABASE IF EXISTS waterdata CASCADE;
CREATE DATABASE waterdata
    COMMENT 'River gauging: stations, water levels, flows and alerts'
    WITH DBPROPERTIES ('sample' = 'waterdata');
USE waterdata;

-- Tables and constraints ------------------------------------------------------

CREATE TABLE rivers (
    river_id INT NOT NULL,
    name STRING NOT NULL,
    length_km DECIMAL(6,1) CHECK (length_km > 0),
    countries ARRAY<STRING> COMMENT 'ISO country codes, upstream first',
    CONSTRAINT rivers_pk PRIMARY KEY (river_id) DISABLE NOVALIDATE RELY,
    CONSTRAINT rivers_name_uq UNIQUE (name) DISABLE NOVALIDATE
)
COMMENT 'Rivers and the countries they flow through'
STORED AS ORC
TBLPROPERTIES ('transactional' = 'true');

CREATE TABLE stations (
    station_id INT NOT NULL,
    code STRING NOT NULL COMMENT 'Two letters for the river, three digits',
    name STRING NOT NULL,
    river_id INT NOT NULL,
    location STRUCT<lat:DOUBLE, lon:DOUBLE>,
    status STRING DEFAULT 'active',
    warning_level_cm DECIMAL(7,1) NOT NULL COMMENT 'Centimetres above the gauge zero',
    alarm_level_cm DECIMAL(7,1) NOT NULL,
    installed_on DATE,
    attributes MAP<STRING, STRING>,
    CONSTRAINT stations_pk PRIMARY KEY (station_id) DISABLE NOVALIDATE RELY,
    CONSTRAINT stations_code_uq UNIQUE (code) DISABLE NOVALIDATE,
    CONSTRAINT stations_river_fk FOREIGN KEY (river_id) REFERENCES rivers (river_id) DISABLE NOVALIDATE RELY,
    CONSTRAINT stations_status_ck CHECK (status IN ('active', 'maintenance', 'retired')),
    CONSTRAINT alarm_above_warning CHECK (alarm_level_cm > warning_level_cm)
)
COMMENT 'River gauging stations'
STORED AS ORC
TBLPROPERTIES ('transactional' = 'true');

CREATE TABLE measurements (
    station_id INT NOT NULL,
    measured_at TIMESTAMP NOT NULL,
    level_cm DECIMAL(7,1) NOT NULL,
    flow_m3s DECIMAL(9,2) CHECK (flow_m3s >= 0),
    water_temp_c DECIMAL(4,1),
    CONSTRAINT measurements_station_fk FOREIGN KEY (station_id) REFERENCES stations (station_id) DISABLE NOVALIDATE RELY
)
COMMENT 'Hourly readings of every station'
PARTITIONED BY (measured_month STRING COMMENT 'yyyy-MM')
CLUSTERED BY (station_id) INTO 4 BUCKETS
STORED AS ORC
TBLPROPERTIES ('transactional' = 'true');

CREATE TABLE alerts (
    alert_no INT NOT NULL,
    station_id INT NOT NULL,
    raised_at TIMESTAMP NOT NULL,
    level STRING NOT NULL,
    water_level_cm DECIMAL(7,1) NOT NULL,
    acknowledged BOOLEAN DEFAULT false,
    CONSTRAINT alerts_pk PRIMARY KEY (alert_no) DISABLE NOVALIDATE RELY,
    CONSTRAINT alerts_station_fk FOREIGN KEY (station_id) REFERENCES stations (station_id) DISABLE NOVALIDATE RELY,
    CONSTRAINT alerts_level_ck CHECK (level IN ('yellow', 'orange', 'red'))
)
COMMENT 'Readings at or above the warning level'
STORED AS ORC
TBLPROPERTIES ('transactional' = 'true');

CREATE TABLE maintenance_windows (
    window_id INT,
    station_id INT,
    starts_at TIMESTAMP,
    ends_at TIMESTAMP,
    note STRING
)
COMMENT 'Iceberg table'
STORED BY ICEBERG
TBLPROPERTIES ('format-version' = '2');

CREATE TABLE station_audit (
    audit_id BIGINT,
    station_id INT,
    changed_at TIMESTAMP,
    changed_by STRING,
    old_row STRING COMMENT 'JSON',
    new_row STRING COMMENT 'JSON'
)
COMMENT 'Insert-only transactional table'
STORED AS TEXTFILE
TBLPROPERTIES ('transactional' = 'true', 'transactional_properties' = 'insert_only');

CREATE EXTERNAL TABLE station_export (
    code STRING,
    name STRING,
    river STRING,
    lat DOUBLE,
    lon DOUBLE,
    status STRING
)
COMMENT 'CSV export of the stations, outside the warehouse'
ROW FORMAT DELIMITED FIELDS TERMINATED BY ','
STORED AS TEXTFILE
LOCATION '/opt/hive/external/waterdata/station_export'
TBLPROPERTIES ('external.table.purge' = 'true');

-- Functions -------------------------------------------------------------------

CREATE FUNCTION waterdata.normalize_code AS 'org.apache.hadoop.hive.ql.udf.generic.GenericUDFUpper';
CREATE FUNCTION waterdata.level_stddev AS 'org.apache.hadoop.hive.ql.udf.generic.GenericUDAFStd';
CREATE FUNCTION waterdata.explode_countries AS 'org.apache.hadoop.hive.ql.udf.generic.GenericUDTFExplode';

-- Data ------------------------------------------------------------------------

INSERT INTO rivers
SELECT river_id, name, CAST(length_km AS DECIMAL(6,1)), split(countries, ',')
FROM (
    SELECT stack(8,
        1, 'Duna', 2850, 'DE,AT,SK,HU,HR,RS,RO,BG,MD,UA',
        2, 'Tisza', 966, 'UA,RO,HU,SK,RS',
        3, 'Dráva', 749, 'IT,AT,SI,HR,HU',
        4, 'Rába', 311, 'AT,HU',
        5, 'Maros', 761, 'RO,HU',
        6, 'Szamos', 418, 'RO,HU',
        7, 'Körös', 91, 'HU',
        8, 'Zagyva', 179, 'HU'
    ) AS (river_id, name, length_km, countries)
) v;

INSERT INTO stations
SELECT station_id, code, name, river_id, named_struct('lat', lat, 'lon', lon), status,
       CAST(warn AS DECIMAL(7,1)), CAST(alarm AS DECIMAL(7,1)), CAST(installed AS DATE),
       map('telemetry', IF(station_id % 3 = 0, 'satellite', 'gsm'),
           'gauge_zero_m', CAST(round(80 + station_id * 3.7, 2) AS STRING))
FROM (
    SELECT stack(16,
        1, 'DU001', 'Budapest', 1, 47.4979D, 19.0402D, 'active', 650, 750, '1960-04-01',
        2, 'DU002', 'Mohács', 1, 45.9928D, 18.6830D, 'active', 700, 800, '1965-06-01',
        3, 'DU003', 'Esztergom', 1, 47.7928D, 18.7400D, 'active', 600, 700, '1972-03-15',
        4, 'DU004', 'Paks', 1, 46.6230D, 18.8570D, 'active', 650, 750, '1981-09-01',
        5, 'TI001', 'Szeged', 2, 46.2530D, 20.1414D, 'active', 700, 800, '1958-05-20',
        6, 'TI002', 'Szolnok', 2, 47.1621D, 20.1825D, 'active', 650, 750, '1961-07-01',
        7, 'TI003', 'Tokaj', 2, 48.1196D, 21.4106D, 'active', 600, 700, '1970-10-10',
        8, 'TI004', 'Vásárosnamény', 2, 48.1259D, 22.3128D, 'retired', 550, 650, '1955-01-01',
        9, 'DR001', 'Barcs', 3, 45.9600D, 17.4580D, 'active', 350, 450, '1975-04-01',
        10, 'DR002', 'Drávaszabolcs', 3, 45.8040D, 18.2080D, 'active', 400, 500, '1978-08-01',
        11, 'RA001', 'Győr', 4, 47.6875D, 17.6504D, 'active', 300, 400, '1968-02-01',
        12, 'RA002', 'Szentgotthárd', 4, 46.9525D, 16.2735D, 'active', 250, 350, '1990-05-05',
        13, 'MA001', 'Makó', 5, 46.2190D, 20.4800D, 'active', 400, 500, '1966-03-01',
        14, 'SZ001', 'Csenger', 6, 47.8350D, 22.6800D, 'active', 450, 550, '1973-11-11',
        15, 'KO001', 'Gyula', 7, 46.6460D, 21.2810D, 'active', 500, 600, '1969-07-07',
        16, 'ZA001', 'Jásztelek', 8, 47.4840D, 20.0010D, 'active', 350, 450, '1985-09-09'
    ) AS (station_id, code, name, river_id, lat, lon, status, warn, alarm, installed)
) v;

-- Hourly readings for 90 days (hour 0 to 2160, ending at the current hour): a
-- slow swing, a deterministic ripple and a flood wave 20 days ago (6 hours
-- later at each next station) that crosses the warning and alarm levels.
-- Paks stops reporting 10 days ago.
INSERT INTO measurements PARTITION (measured_month)
SELECT station_id,
       measured_at,
       level_cm,
       CAST(round(pow(greatest(level_cm, 0) / 100, 1.6) * length_km / 10, 2) AS DECIMAL(9,2)),
       CAST(round(11 + 7 * sin((h / 24.0 + 200) / 365 * 2 * pi()) + sin(h * 7.31 + station_id), 1) AS DECIMAL(4,1)),
       date_format(measured_at, 'yyyy-MM')
FROM (
    SELECT s.station_id,
           r.length_km,
           t.h,
           CAST(from_unixtime(${hivevar:now_epoch} - (2160 - t.h) * 3600) AS TIMESTAMP) AS measured_at,
           CAST(round(
               s.warning_level_cm * 0.55
               + s.warning_level_cm * 0.2 * sin(t.h / 24.0 / 45 * 2 * pi() + s.station_id)
               + s.alarm_level_cm * 0.6 * exp(-least(pow((t.h - (2160 - 480 + s.station_id * 6)) / 24.0 / 1.5, 2), 50))
               + 7.5 * sin(t.h * 12.9898 + s.station_id * 78.233), 1) AS DECIMAL(7,1)) AS level_cm
    FROM stations s
    JOIN rivers r ON r.river_id = s.river_id
    CROSS JOIN (SELECT posexplode(split(space(2160), ' ')) AS (h, unused)) t
    WHERE s.status <> 'retired'
      AND NOT (s.code = 'DU004' AND t.h > 2160 - 240)
) g;

INSERT INTO alerts
SELECT CAST(999 + row_number() OVER (ORDER BY measured_at, station_id) AS INT),
       station_id, measured_at, level, level_cm, false
FROM (
    SELECT m.station_id, m.measured_at, m.level_cm,
           CASE
               WHEN m.level_cm >= s.alarm_level_cm + 50 THEN 'red'
               WHEN m.level_cm >= s.alarm_level_cm THEN 'orange'
               WHEN m.level_cm >= s.warning_level_cm THEN 'yellow'
           END AS level
    FROM measurements m
    JOIN stations s ON s.station_id = m.station_id
) a
WHERE level IS NOT NULL;

INSERT INTO maintenance_windows
SELECT 1, station_id, CAST(from_unixtime(${hivevar:now_epoch} - 10 * 86400) AS TIMESTAMP),
       CAST(from_unixtime(${hivevar:now_epoch} + 5 * 86400) AS TIMESTAMP), 'Sensor replacement'
FROM stations WHERE code = 'DU004'
UNION ALL
SELECT 2, station_id, CAST(from_unixtime(${hivevar:now_epoch} - 60 * 86400) AS TIMESTAMP),
       CAST(from_unixtime(${hivevar:now_epoch} - 58 * 86400) AS TIMESTAMP), 'Gauge calibration'
FROM stations WHERE code = 'TI001';

-- Hive has no triggers: the audit row is written next to the update.
INSERT INTO station_audit
SELECT 1, station_id, current_timestamp(), current_user(),
       concat('{"code":"', code, '","status":"', status, '"}'),
       concat('{"code":"', code, '","status":"maintenance"}')
FROM stations WHERE code = 'DU004';
UPDATE stations SET status = 'maintenance' WHERE code = 'DU004';

INSERT OVERWRITE TABLE station_export
SELECT s.code, s.name, r.name, s.location.lat, s.location.lon, s.status
FROM stations s JOIN rivers r ON r.river_id = s.river_id;

-- Views -----------------------------------------------------------------------

CREATE VIEW latest_levels
COMMENT 'Most recent reading of every station'
AS
SELECT code, station, river, measured_at, level_cm, flow_m3s,
       CASE
           WHEN level_cm >= alarm_level_cm + 50 THEN 'red'
           WHEN level_cm >= alarm_level_cm THEN 'orange'
           WHEN level_cm >= warning_level_cm THEN 'yellow'
           ELSE 'green'
       END AS status
FROM (
    SELECT s.code, s.name AS station, r.name AS river, m.measured_at, m.level_cm, m.flow_m3s,
           s.warning_level_cm, s.alarm_level_cm,
           row_number() OVER (PARTITION BY s.station_id ORDER BY m.measured_at DESC) AS rn
    FROM stations s
    JOIN rivers r ON r.river_id = s.river_id
    JOIN measurements m ON m.station_id = s.station_id
) x
WHERE rn = 1;

CREATE VIEW open_alerts AS
SELECT a.alert_no, s.code, s.name AS station, a.raised_at, a.level, a.water_level_cm
FROM alerts a
JOIN stations s ON s.station_id = a.station_id
WHERE NOT a.acknowledged;

CREATE VIEW river_countries AS
SELECT r.name AS river, c.country
FROM rivers r
LATERAL VIEW waterdata.explode_countries(r.countries) c AS country;

-- Materialized views ----------------------------------------------------------

CREATE MATERIALIZED VIEW daily_summary
COMMENT 'Per-day statistics; rebuilt by the scheduled query waterdata_daily_summary'
STORED AS ORC
AS
SELECT station_id,
       to_date(measured_at) AS day,
       min(level_cm) AS min_level_cm,
       max(level_cm) AS max_level_cm,
       round(avg(level_cm), 1) AS avg_level_cm,
       round(avg(flow_m3s), 2) AS avg_flow_m3s,
       count(*) AS readings
FROM measurements
GROUP BY station_id, to_date(measured_at);

-- Roles -----------------------------------------------------------------------

SET ROLE ADMIN;
CREATE ROLE hydro_readers;
CREATE ROLE hydro_writers;
GRANT ROLE hydro_readers TO ROLE hydro_writers;
GRANT SELECT ON DATABASE waterdata TO ROLE hydro_readers;
GRANT SELECT ON TABLE waterdata.measurements TO ROLE hydro_readers;
GRANT SELECT ON TABLE waterdata.alerts TO ROLE hydro_readers;
GRANT INSERT, UPDATE, DELETE ON TABLE waterdata.measurements TO ROLE hydro_writers;
GRANT INSERT, UPDATE, DELETE ON TABLE waterdata.alerts TO ROLE hydro_writers;

-- Scheduled query, data connector, resource plan ------------------------------

CREATE SCHEDULED QUERY waterdata_daily_summary
    CRON '0 0 3 * * ? *'
    AS ALTER MATERIALIZED VIEW waterdata.daily_summary REBUILD;

CREATE CONNECTOR waterdata_postgres
    TYPE 'postgres'
    URL 'jdbc:postgresql://postgres:5432/waterdata'
    COMMENT 'The PostgreSQL waterdata sample in the same test stack'
    WITH DCPROPERTIES ('hive.sql.dbcp.username' = 'postgres', 'hive.sql.dbcp.password' = 'Wds_Test_2026');

CREATE RESOURCE PLAN waterdata_plan WITH QUERY_PARALLELISM = 4;
CREATE POOL waterdata_plan.ingest WITH ALLOC_FRACTION = 0.6, QUERY_PARALLELISM = 2, SCHEDULING_POLICY = 'fair';
CREATE POOL waterdata_plan.reports WITH ALLOC_FRACTION = 0.4, QUERY_PARALLELISM = 2, SCHEDULING_POLICY = 'fifo';
