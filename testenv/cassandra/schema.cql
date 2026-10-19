-- Water Data Studio sample keyspace for Cassandra 5.0: river gauging stations
-- with generated hourly measurements. Re-created by load-sample.sh.
--
-- Object types: keyspace, user-defined types, tables (partition and
-- clustering keys, static column, list/set/map/tuple/frozen UDT/vector
-- columns, a counter table, a table with a default TTL), secondary indexes
-- (legacy, SAI on columns, collection values and map keys, SAI vector index,
-- SASI), materialized views, Java user-defined functions, a user-defined
-- aggregate and Java triggers.

DROP KEYSPACE IF EXISTS waterdata;
CREATE KEYSPACE waterdata
    WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1}
    AND durable_writes = true;
USE waterdata;

-- Types -----------------------------------------------------------------------

CREATE TYPE geo_point (lat double, lon double);
CREATE TYPE level_thresholds (warning_cm decimal, alarm_cm decimal);

-- Tables ----------------------------------------------------------------------

CREATE TABLE rivers (
    river_id int PRIMARY KEY,
    name text,
    length_km decimal,
    countries list<text>
) WITH comment = 'Rivers and the countries they flow through';

CREATE TABLE stations (
    station_id int PRIMARY KEY,
    code text,
    name text,
    river_id int,
    river_name text,
    location frozen<geo_point>,
    status text,
    warning_level_cm decimal,
    alarm_level_cm decimal,
    thresholds frozen<level_thresholds>,
    installed_on date,
    tags set<text>,
    attributes map<text, text>
) WITH comment = 'River gauging stations';

CREATE TABLE measurements (
    station_id int,
    measured_at timestamp,
    station_code text static,
    level_cm decimal,
    flow_m3s decimal,
    water_temp_c decimal,
    PRIMARY KEY ((station_id), measured_at)
) WITH CLUSTERING ORDER BY (measured_at DESC)
    AND comment = 'Hourly readings of every station'
    AND compaction = {'class': 'TimeWindowCompactionStrategy', 'compaction_window_unit': 'DAYS', 'compaction_window_size': 7};

CREATE TABLE alerts (
    station_id int,
    raised_at timestamp,
    alert_id timeuuid,
    level text,
    water_level_cm decimal,
    acknowledged boolean,
    PRIMARY KEY ((station_id), raised_at)
) WITH CLUSTERING ORDER BY (raised_at DESC)
    AND comment = 'Raised by the measurement_alert trigger';

CREATE TABLE maintenance_windows (
    station_id int,
    starts_at timestamp,
    ends_at timestamp,
    note text,
    PRIMARY KEY ((station_id), starts_at)
);

CREATE TABLE station_audit (
    station_id int,
    audit_id timeuuid,
    changed_at timestamp,
    operation text,
    new_values map<text, text>,
    PRIMARY KEY ((station_id), audit_id)
) WITH CLUSTERING ORDER BY (audit_id DESC)
    AND comment = 'Written by the station_audit trigger';

CREATE TABLE daily_summary (
    station_id int,
    day date,
    min_level_cm decimal,
    max_level_cm decimal,
    avg_level_cm decimal,
    avg_flow_m3s decimal,
    readings int,
    level_range tuple<decimal, decimal>,
    profile vector<float, 4>,
    PRIMARY KEY ((station_id), day)
) WITH CLUSTERING ORDER BY (day DESC)
    AND comment = 'Per-day statistics; profile = min, max, avg level and flow, scaled';

CREATE TABLE reading_counters (
    station_id int,
    day date,
    readings counter,
    PRIMARY KEY ((station_id), day)
);

CREATE TABLE station_heartbeats (
    station_id int,
    seen_at timestamp,
    battery_v float,
    PRIMARY KEY ((station_id), seen_at)
) WITH CLUSTERING ORDER BY (seen_at DESC)
    AND default_time_to_live = 31536000
    AND comment = 'Rows expire a year after they are written';

-- Indexes ---------------------------------------------------------------------

CREATE INDEX stations_river ON stations (river_id);
CREATE INDEX stations_status ON stations (status) USING 'sai';
CREATE INDEX stations_tags ON stations (values(tags)) USING 'sai';
CREATE INDEX stations_attribute_keys ON stations (keys(attributes)) USING 'sai';
CREATE CUSTOM INDEX stations_name ON stations (name)
    USING 'org.apache.cassandra.index.sasi.SASIIndex'
    WITH OPTIONS = {'mode': 'CONTAINS',
                    'analyzer_class': 'org.apache.cassandra.index.sasi.analyzer.NonTokenizingAnalyzer',
                    'case_sensitive': 'false'};
CREATE INDEX measurements_level ON measurements (level_cm) USING 'sai';
CREATE INDEX alerts_open ON alerts (acknowledged) USING 'sai';
CREATE INDEX daily_summary_profile ON daily_summary (profile) USING 'sai'
    WITH OPTIONS = {'similarity_function': 'euclidean'};

-- Materialized views ----------------------------------------------------------

CREATE MATERIALIZED VIEW stations_by_river AS
    SELECT river_id, station_id, code, name, status
    FROM stations
    WHERE river_id IS NOT NULL AND station_id IS NOT NULL
    PRIMARY KEY ((river_id), station_id);

CREATE MATERIALIZED VIEW alerts_by_level AS
    SELECT level, station_id, raised_at, water_level_cm, acknowledged
    FROM alerts
    WHERE level IS NOT NULL AND station_id IS NOT NULL AND raised_at IS NOT NULL
    PRIMARY KEY ((level), raised_at, station_id)
    WITH CLUSTERING ORDER BY (raised_at DESC, station_id ASC);

-- Functions and aggregates ----------------------------------------------------

CREATE FUNCTION level_status(level decimal, warning decimal, alarm decimal)
    RETURNS NULL ON NULL INPUT
    RETURNS text
    LANGUAGE java
    AS $$
        if (level.compareTo(alarm.add(java.math.BigDecimal.valueOf(50))) >= 0) return "red";
        if (level.compareTo(alarm) >= 0) return "orange";
        if (level.compareTo(warning) >= 0) return "yellow";
        return "green";
    $$;

CREATE FUNCTION cm_to_m(cm decimal)
    RETURNS NULL ON NULL INPUT
    RETURNS decimal
    LANGUAGE java
    AS $$ return cm.movePointLeft(2); $$;

CREATE FUNCTION geo_distance_km(a geo_point, b geo_point)
    RETURNS NULL ON NULL INPUT
    RETURNS double
    LANGUAGE java
    AS $$
        double lat1 = Math.toRadians(a.getDouble("lat")), lat2 = Math.toRadians(b.getDouble("lat"));
        double dLat = lat2 - lat1, dLon = Math.toRadians(b.getDouble("lon") - a.getDouble("lon"));
        double h = Math.pow(Math.sin(dLat / 2), 2) + Math.cos(lat1) * Math.cos(lat2) * Math.pow(Math.sin(dLon / 2), 2);
        return 2 * 6371 * Math.asin(Math.sqrt(h));
    $$;

CREATE FUNCTION spread_step(state tuple<decimal, decimal>, value decimal)
    CALLED ON NULL INPUT
    RETURNS tuple<decimal, decimal>
    LANGUAGE java
    AS $$
        if (value == null) return state;
        java.math.BigDecimal lo = state.getDecimal(0), hi = state.getDecimal(1);
        if (lo == null || value.compareTo(lo) < 0) state.setDecimal(0, value);
        if (hi == null || value.compareTo(hi) > 0) state.setDecimal(1, value);
        return state;
    $$;

CREATE FUNCTION spread_final(state tuple<decimal, decimal>)
    CALLED ON NULL INPUT
    RETURNS decimal
    LANGUAGE java
    AS $$
        if (state.getDecimal(0) == null) return null;
        return state.getDecimal(1).subtract(state.getDecimal(0));
    $$;

CREATE AGGREGATE spread(decimal)
    SFUNC spread_step
    STYPE tuple<decimal, decimal>
    FINALFUNC spread_final
    INITCOND (null, null);

-- Triggers (classes compiled from triggers/*.java by load.sh) -----------------

CREATE TRIGGER measurement_alert ON measurements USING 'hu.wds.waterdata.AlertTrigger';
CREATE TRIGGER station_audit ON stations USING 'hu.wds.waterdata.StationAuditTrigger';
