-- Water Data Studio sample for IBM Db2: river gauging on Hungarian rivers in
-- schema HYDRO of database WDS. Re-creates the schema and its server-level
-- objects on every run (statement terminator @). load-sample.sh runs it as:
--
--   export DB2CODEPAGE=1208; db2 connect to WDS && db2 -td@ -s -f waterdata.sql
--
-- Object types:
--   schema; tables: regular, range-partitioned, system-period temporal with
--   history table, application-period temporal, MDC, insert-time clustered,
--   column-organized, typed table hierarchy, created global temporary,
--   LBAC-protected; materialized query tables (deferred and immediate);
--   views (incl. WITH CHECK OPTION); aliases (table, sequence, module,
--   public); nickname (federated loopback); identity and generated columns;
--   hidden column; indexes (unique with INCLUDE, expression-based,
--   partitioned, XML); constraints (PK, FK, unique, check, informational FK,
--   functional dependency, business-time WITHOUT OVERLAPS); triggers (BEFORE,
--   AFTER row and statement, multi-event, INSTEAD OF); SQL PL procedures;
--   functions (inline scalar, compiled scalar, table, sourced aggregate);
--   distinct, structured (with method), array, associative array, row and
--   cursor types; sequence; module with published type, variable, function,
--   procedure and condition; global variable; XSR object; usage list;
--   row permission and column mask; security label component, policy,
--   labels and exemption; roles with grants; trusted context; audit policy;
--   event monitor; service class, workload and threshold; storage group,
--   buffer pool and table spaces; wrapper, server and user mapping;
--   administrative task; comments; packages (from the SQL routines).

-- Clean up --------------------------------------------------------------------

BEGIN
    DECLARE v_ignored INTEGER DEFAULT 0;
    DECLARE CONTINUE HANDLER FOR SQLEXCEPTION SET v_ignored = 1;
    CALL SYSPROC.ADMIN_TASK_REMOVE('HYDRO daily summary', NULL);
    EXECUTE IMMEDIATE 'SET EVENT MONITOR HYDRO_LOCKS STATE 0';
    EXECUTE IMMEDIATE 'DROP EVENT MONITOR HYDRO_LOCKS';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP THRESHOLD HYDRO_LONG_ACTIVITIES';
    COMMIT;
    EXECUTE IMMEDIATE 'ALTER WORKLOAD HYDRO_LOADER DISABLE';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP WORKLOAD HYDRO_LOADER';
    COMMIT;
    EXECUTE IMMEDIATE 'ALTER SERVICE CLASS HYDRO_BATCH DISABLE';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP SERVICE CLASS HYDRO_BATCH';
    COMMIT;
    EXECUTE IMMEDIATE 'ALTER WORKLOAD HYDRO_JDBC DISABLE';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP WORKLOAD HYDRO_JDBC';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP TRUSTED CONTEXT HYDRO_ANALYST_CTX';
    COMMIT;
END@

BEGIN
    DECLARE v_ignored INTEGER DEFAULT 0;
    DECLARE v_pass INTEGER DEFAULT 0;
    DECLARE CONTINUE HANDLER FOR SQLEXCEPTION SET v_ignored = 1;
    WHILE v_pass < 6 DO
        FOR o AS
            SELECT stmt FROM (
                SELECT 1 AS ord, 'ALTER TABLE "HYDRO"."' || tabname || '" DROP VERSIONING' AS stmt
                FROM syscat.tables WHERE tabschema = 'HYDRO' AND type = 'T' AND temporaltype IN ('S', 'B')
                UNION ALL
                SELECT 2, CASE controltype WHEN 'C' THEN 'DROP MASK "' ELSE 'DROP PERMISSION "' END
                          || controlschema || '"."' || controlname || '"'
                FROM syscat.controls WHERE controlschema = 'HYDRO'
                UNION ALL
                SELECT 2, 'DROP TRIGGER "HYDRO"."' || trigname || '"'
                FROM syscat.triggers WHERE trigschema = 'HYDRO'
                UNION ALL
                SELECT 3, CASE type WHEN 'V' THEN 'DROP VIEW "' WHEN 'W' THEN 'DROP VIEW "'
                                    WHEN 'A' THEN 'DROP ALIAS "' WHEN 'N' THEN 'DROP NICKNAME "'
                                    ELSE 'DROP TABLE "' END
                          || tabschema || '"."' || tabname || '"'
                FROM syscat.tables WHERE tabschema = 'HYDRO' AND type <> 'H'
                UNION ALL
                SELECT 4, CASE seqtype WHEN 'A' THEN 'DROP ALIAS "' ELSE 'DROP SEQUENCE "' END
                          || seqschema || '"."' || seqname || '"'
                          || CASE seqtype WHEN 'A' THEN ' FOR SEQUENCE' ELSE '' END
                FROM syscat.sequences WHERE seqschema = 'HYDRO' AND seqtype IN ('S', 'A')
                UNION ALL
                SELECT 5, 'DROP SPECIFIC ' || CASE routinetype WHEN 'P' THEN 'PROCEDURE' WHEN 'M' THEN 'METHOD' ELSE 'FUNCTION' END
                          || ' "' || routineschema || '"."' || specificname || '"'
                FROM syscat.routines
                WHERE routineschema = 'HYDRO' AND routinemodulename IS NULL AND origin NOT IN ('S', 'T')
                UNION ALL
                SELECT 6, CASE moduletype WHEN 'A' THEN 'DROP ALIAS "' ELSE 'DROP MODULE "' END
                          || moduleschema || '"."' || modulename || '"'
                          || CASE moduletype WHEN 'A' THEN ' FOR MODULE' ELSE '' END
                FROM syscat.modules WHERE moduleschema = 'HYDRO'
                UNION ALL
                SELECT 6, 'DROP VARIABLE "' || varschema || '"."' || varname || '"'
                FROM syscat.variables WHERE varschema = 'HYDRO' AND varmodulename IS NULL
                UNION ALL
                SELECT 6, 'DROP USAGE LIST "' || usagelistschema || '"."' || usagelistname || '"'
                FROM syscat.usagelists WHERE usagelistschema = 'HYDRO'
                UNION ALL
                SELECT 6, 'DROP XSROBJECT "' || objectschema || '"."' || objectname || '"'
                FROM syscat.xsrobjects WHERE objectschema = 'HYDRO'
                UNION ALL
                SELECT 7, 'DROP TYPE "' || typeschema || '"."' || typename || '"'
                FROM syscat.datatypes WHERE typeschema = 'HYDRO' AND typemodulename IS NULL
                UNION ALL
                SELECT 8, 'DROP PACKAGE "' || pkgschema || '"."' || pkgname || '"'
                FROM syscat.packages WHERE pkgschema = 'HYDRO'
            ) AS t
            ORDER BY ord
        DO
            EXECUTE IMMEDIATE o.stmt;
        END FOR;
        COMMIT;
        SET v_pass = v_pass + 1;
    END WHILE;
    EXECUTE IMMEDIATE 'DROP SCHEMA HYDRO RESTRICT';
    COMMIT;
END@

BEGIN
    DECLARE v_ignored INTEGER DEFAULT 0;
    DECLARE CONTINUE HANDLER FOR SQLEXCEPTION SET v_ignored = 1;
    EXECUTE IMMEDIATE 'DROP PUBLIC ALIAS WATERDATA_STATIONS';
    EXECUTE IMMEDIATE 'DROP USER MAPPING FOR DB2INST1 SERVER HYDRO_LOOP';
    EXECUTE IMMEDIATE 'DROP SERVER HYDRO_LOOP';
    EXECUTE IMMEDIATE 'DROP WRAPPER HYDRO_DRDA';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP AUDIT POLICY HYDRO_AUDIT';
    COMMIT;
    EXECUTE IMMEDIATE 'REVOKE SECURITY LABEL HYDRO_POLICY.CONFIDENTIAL FROM GROUP DB2IADM1';
    EXECUTE IMMEDIATE 'REVOKE SECURITY LABEL HYDRO_POLICY.PUBLIC FROM ROLE HYDRO_READERS';
    EXECUTE IMMEDIATE 'REVOKE EXEMPTION ON RULE DB2LBACWRITEARRAY WRITEDOWN FOR HYDRO_POLICY FROM GROUP DB2IADM1';
    EXECUTE IMMEDIATE 'DROP SECURITY LABEL HYDRO_POLICY.CONFIDENTIAL';
    EXECUTE IMMEDIATE 'DROP SECURITY LABEL HYDRO_POLICY.PUBLIC';
    EXECUTE IMMEDIATE 'DROP SECURITY POLICY HYDRO_POLICY';
    EXECUTE IMMEDIATE 'DROP SECURITY LABEL COMPONENT HYDRO_SENSITIVITY';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP ROLE HYDRO_WRITERS';
    EXECUTE IMMEDIATE 'DROP ROLE HYDRO_READERS';
    COMMIT;
END@

BEGIN
    DECLARE v_ignored INTEGER DEFAULT 0;
    DECLARE CONTINUE HANDLER FOR SQLEXCEPTION SET v_ignored = 1;
    EXECUTE IMMEDIATE 'DROP TABLESPACE HYDRO_DATA, HYDRO_USERTEMP';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP BUFFERPOOL HYDRO_BP';
    COMMIT;
    EXECUTE IMMEDIATE 'DROP STOGROUP HYDRO_SG';
    COMMIT;
END@

-- Column-organized tables need intra-partition parallelism: on for this
-- session, and for JDBC clients through a workload (kept if a client is
-- connected through it while this script runs).
CALL SYSPROC.ADMIN_SET_INTRA_PARALLEL('YES')@

BEGIN
    DECLARE v_ignored INTEGER DEFAULT 0;
    DECLARE CONTINUE HANDLER FOR SQLEXCEPTION SET v_ignored = 1;
    EXECUTE IMMEDIATE 'CREATE WORKLOAD HYDRO_JDBC APPLNAME (''db2jcc_application'') MAXIMUM DEGREE 4';
    COMMIT;
    EXECUTE IMMEDIATE 'ALTER WORKLOAD HYDRO_JDBC ENABLE';
    COMMIT;
    EXECUTE IMMEDIATE 'GRANT USAGE ON WORKLOAD HYDRO_JDBC TO PUBLIC';
    COMMIT;
END@
COMMENT ON WORKLOAD hydro_jdbc IS 'Intra-partition parallelism for JDBC clients, needed by HYDRO.MONTHLY_LEVELS'@

-- Storage ---------------------------------------------------------------------

-- The path is created by load-sample.sh.
CREATE STOGROUP HYDRO_SG ON '/database/data/hydro_sg'@
CREATE BUFFERPOOL HYDRO_BP IMMEDIATE SIZE 2000 PAGESIZE 8K@
CREATE TABLESPACE HYDRO_DATA PAGESIZE 8K MANAGED BY AUTOMATIC STORAGE USING STOGROUP HYDRO_SG BUFFERPOOL HYDRO_BP@
CREATE USER TEMPORARY TABLESPACE HYDRO_USERTEMP MANAGED BY AUTOMATIC STORAGE@
COMMENT ON TABLESPACE HYDRO_DATA IS 'Hourly measurements'@

-- Roles -----------------------------------------------------------------------

CREATE ROLE HYDRO_READERS@
CREATE ROLE HYDRO_WRITERS@
COMMENT ON ROLE HYDRO_READERS IS 'Read access to the river gauging sample'@

-- Schema, variables, types ----------------------------------------------------

CREATE SCHEMA HYDRO@
COMMENT ON SCHEMA HYDRO IS 'River gauging: stations, water levels, flows and alerts'@
SET SCHEMA HYDRO@
SET PATH = SYSTEM PATH, HYDRO@

CREATE VARIABLE hydro.red_margin_cm DECIMAL(5, 1) DEFAULT 50@
COMMENT ON VARIABLE hydro.red_margin_cm IS 'Red alert starts this far above the alarm level'@

CREATE TYPE hydro.level_cm AS DECIMAL(7, 1) WITH COMPARISONS@
COMMENT ON TYPE hydro.level_cm IS 'Water level in centimetres above the gauge zero'@

CREATE TYPE hydro.geo_point AS (lat DOUBLE, lon DOUBLE)
    INSTANTIABLE NOT FINAL MODE DB2SQL WITH FUNCTION ACCESS
    METHOD distance_km (other hydro.geo_point) RETURNS DOUBLE
        LANGUAGE SQL DETERMINISTIC NO EXTERNAL ACTION CONTAINS SQL@

CREATE TYPE hydro.level_list AS DECIMAL(7, 1) ARRAY[2200]@
CREATE TYPE hydro.level_by_station AS DECIMAL(7, 1) ARRAY[VARCHAR(5)]@
CREATE TYPE hydro.reading AS ROW (station_id INTEGER, measured_at TIMESTAMP(0), level DECIMAL(7, 1))@
CREATE TYPE hydro.reading_cursor AS hydro.reading CURSOR@

CREATE TYPE hydro.equipment_t AS (serial_no VARCHAR(20), station_id INTEGER, installed_on DATE)
    REF USING INTEGER MODE DB2SQL@
CREATE TYPE hydro.sensor_t UNDER hydro.equipment_t AS (measures VARCHAR(20), accuracy_cm DECIMAL(4, 1))
    MODE DB2SQL@

-- Functions used by tables ----------------------------------------------------

CREATE FUNCTION hydro.geo_distance_km(lat1 DOUBLE, lon1 DOUBLE, lat2 DOUBLE, lon2 DOUBLE)
RETURNS DOUBLE
LANGUAGE SQL DETERMINISTIC NO EXTERNAL ACTION CONTAINS SQL
RETURN 2 * 6371 * ASIN(SQRT(
    POWER(SIN(RADIANS(lat2 - lat1) / 2), 2)
    + COS(RADIANS(lat1)) * COS(RADIANS(lat2)) * POWER(SIN(RADIANS(lon2 - lon1) / 2), 2)))@
COMMENT ON FUNCTION hydro.geo_distance_km IS 'Great-circle distance in kilometres'@

CREATE METHOD distance_km (other hydro.geo_point) FOR hydro.geo_point
RETURN hydro.geo_distance_km(SELF..lat, SELF..lon, other..lat, other..lon)@

CREATE FUNCTION hydro.make_point(p_lat DOUBLE, p_lon DOUBLE)
RETURNS hydro.geo_point
LANGUAGE SQL DETERMINISTIC NO EXTERNAL ACTION CONTAINS SQL
RETURN hydro.geo_point()..lat(p_lat)..lon(p_lon)@

CREATE FUNCTION hydro.cm_to_m(cm DECIMAL(7, 1))
RETURNS DECIMAL(8, 3)
LANGUAGE SQL DETERMINISTIC NO EXTERNAL ACTION CONTAINS SQL
RETURN cm / 100@

CREATE FUNCTION hydro.max(hydro.level_cm)
RETURNS hydro.level_cm
SOURCE SYSIBM.MAX(DECIMAL())@
COMMENT ON FUNCTION hydro.max IS 'MAX for the LEVEL_CM distinct type (sourced aggregate)'@

-- Tables ----------------------------------------------------------------------

CREATE TABLE hydro.rivers (
    river_id INTEGER NOT NULL GENERATED ALWAYS AS IDENTITY,
    name VARCHAR(40) NOT NULL,
    length_km DECIMAL(6, 1) NOT NULL,
    length_mi DECIMAL(6, 1) GENERATED ALWAYS AS (DECIMAL(length_km * 0.621371, 6, 1)),
    countries VARCHAR(60) NOT NULL,
    CONSTRAINT rivers_pk PRIMARY KEY (river_id),
    CONSTRAINT rivers_name_uq UNIQUE (name),
    CONSTRAINT rivers_length_ck CHECK (length_km > 0)
)@
COMMENT ON TABLE hydro.rivers IS 'Rivers with gauging stations'@
COMMENT ON COLUMN hydro.rivers.countries IS 'ISO country codes along the river, comma separated'@

CREATE TABLE hydro.stations (
    station_id INTEGER NOT NULL GENERATED ALWAYS AS IDENTITY,
    code CHAR(5) NOT NULL,
    name VARCHAR(40) NOT NULL,
    river_id INTEGER NOT NULL,
    lat DOUBLE NOT NULL,
    lon DOUBLE NOT NULL,
    status VARCHAR(11) NOT NULL DEFAULT 'active',
    warning_level_cm DECIMAL(7, 1) NOT NULL,
    alarm_level_cm DECIMAL(7, 1) NOT NULL,
    installed_on DATE NOT NULL,
    sys_start TIMESTAMP(12) NOT NULL GENERATED ALWAYS AS ROW BEGIN,
    sys_end TIMESTAMP(12) NOT NULL GENERATED ALWAYS AS ROW END,
    trans_id TIMESTAMP(12) GENERATED ALWAYS AS TRANSACTION START ID IMPLICITLY HIDDEN,
    PERIOD SYSTEM_TIME (sys_start, sys_end),
    CONSTRAINT stations_pk PRIMARY KEY (station_id),
    CONSTRAINT stations_code_uq UNIQUE (code),
    CONSTRAINT stations_river_fk FOREIGN KEY (river_id) REFERENCES hydro.rivers,
    CONSTRAINT station_code_format CHECK (REGEXP_LIKE(code, '^[A-Z]{2}[0-9]{3}$')),
    CONSTRAINT station_status_ck CHECK (status IN ('active', 'maintenance', 'retired')),
    CONSTRAINT alarm_above_warning CHECK (alarm_level_cm > warning_level_cm),
    CONSTRAINT name_by_code CHECK (name DETERMINED BY code) NOT ENFORCED ENABLE QUERY OPTIMIZATION
)@
CREATE TABLE hydro.stations_history LIKE hydro.stations@
ALTER TABLE hydro.stations ADD VERSIONING USE HISTORY TABLE hydro.stations_history@
COMMENT ON TABLE hydro.stations IS 'Gauging stations (system-period temporal)'@
COMMENT ON COLUMN hydro.stations.code IS 'Two letters for the river, three digits'@

CREATE TABLE hydro.measurements (
    measurement_id BIGINT NOT NULL GENERATED ALWAYS AS IDENTITY (CACHE 1000),
    station_id INTEGER NOT NULL,
    measured_at TIMESTAMP(0) NOT NULL,
    level DECIMAL(7, 1) NOT NULL,
    flow_m3s DECIMAL(9, 2),
    water_temp_c DECIMAL(4, 1),
    CONSTRAINT measurements_pk PRIMARY KEY (measurement_id),
    CONSTRAINT measurements_station_fk FOREIGN KEY (station_id) REFERENCES hydro.stations ON DELETE CASCADE,
    CONSTRAINT one_reading_per_hour UNIQUE (station_id, measured_at),
    CONSTRAINT level_range CHECK (level BETWEEN -500 AND 2000),
    CONSTRAINT flow_not_negative CHECK (flow_m3s >= 0)
)
IN hydro_data
PARTITION BY RANGE (measured_at) (
    PARTITION p_older STARTING MINVALUE ENDING '2026-01-01-00.00.00' EXCLUSIVE,
    PARTITION p2026q1 STARTING '2026-01-01-00.00.00' ENDING '2026-04-01-00.00.00' EXCLUSIVE,
    PARTITION p2026q2 STARTING '2026-04-01-00.00.00' ENDING '2026-07-01-00.00.00' EXCLUSIVE,
    PARTITION p2026q3 STARTING '2026-07-01-00.00.00' ENDING '2026-10-01-00.00.00' EXCLUSIVE,
    PARTITION p2026q4 STARTING '2026-10-01-00.00.00' ENDING '2027-01-01-00.00.00' EXCLUSIVE,
    PARTITION p2027q1 STARTING '2027-01-01-00.00.00' ENDING '2027-04-01-00.00.00' EXCLUSIVE,
    PARTITION p2027q2 STARTING '2027-04-01-00.00.00' ENDING '2027-07-01-00.00.00' EXCLUSIVE,
    PARTITION p2027q3 STARTING '2027-07-01-00.00.00' ENDING '2027-10-01-00.00.00' EXCLUSIVE,
    PARTITION p2027q4 STARTING '2027-10-01-00.00.00' ENDING '2028-01-01-00.00.00' EXCLUSIVE,
    PARTITION p_newer STARTING '2028-01-01-00.00.00' ENDING MAXVALUE
)@
COMMENT ON TABLE hydro.measurements IS 'Hourly readings of every station, partitioned by quarter'@

CREATE SEQUENCE hydro.alert_number_seq AS INTEGER START WITH 1000 CACHE 50@

CREATE TABLE hydro.alerts (
    alert_no INTEGER NOT NULL DEFAULT 0,
    station_id INTEGER NOT NULL,
    raised_at TIMESTAMP(0) NOT NULL,
    level VARCHAR(6) NOT NULL,
    water_level hydro.level_cm NOT NULL,
    acknowledged BOOLEAN NOT NULL DEFAULT FALSE,
    CONSTRAINT alerts_pk PRIMARY KEY (alert_no),
    CONSTRAINT alerts_station_fk FOREIGN KEY (station_id) REFERENCES hydro.stations ON DELETE CASCADE,
    CONSTRAINT alert_level_ck CHECK (level IN ('green', 'yellow', 'orange', 'red'))
)
ORGANIZE BY DIMENSIONS (level)@
COMMENT ON TABLE hydro.alerts IS 'Alerts raised from the warning and alarm levels (MDC by level)'@

CREATE TABLE hydro.maintenance_windows (
    window_id INTEGER NOT NULL GENERATED ALWAYS AS IDENTITY,
    station_id INTEGER NOT NULL,
    starts_at TIMESTAMP(0) NOT NULL,
    ends_at TIMESTAMP(0) NOT NULL,
    note VARCHAR(200),
    PERIOD BUSINESS_TIME (starts_at, ends_at),
    CONSTRAINT maintenance_windows_pk PRIMARY KEY (window_id),
    CONSTRAINT maintenance_station_fk FOREIGN KEY (station_id) REFERENCES hydro.stations,
    CONSTRAINT no_overlapping_maintenance UNIQUE (station_id, BUSINESS_TIME WITHOUT OVERLAPS)
)@
COMMENT ON TABLE hydro.maintenance_windows IS 'Planned maintenance (application-period temporal)'@

CREATE TABLE hydro.station_audit (
    audit_id BIGINT NOT NULL GENERATED ALWAYS AS IDENTITY,
    station_id INTEGER NOT NULL,
    changed_at TIMESTAMP NOT NULL DEFAULT CURRENT TIMESTAMP,
    changed_by VARCHAR(128) NOT NULL DEFAULT SESSION_USER,
    old_row XML,
    new_row XML,
    CONSTRAINT station_audit_pk PRIMARY KEY (audit_id),
    CONSTRAINT audit_station_fk FOREIGN KEY (station_id) REFERENCES hydro.stations NOT ENFORCED ENABLE QUERY OPTIMIZATION
)
ORGANIZE BY INSERT TIME@
COMMENT ON TABLE hydro.station_audit IS 'Changes to stations, as XML rows'@

CREATE TABLE hydro.monthly_levels (
    station_id INTEGER NOT NULL,
    month DATE NOT NULL,
    min_level DECIMAL(7, 1),
    max_level DECIMAL(7, 1),
    avg_level DECIMAL(7, 1),
    readings INTEGER NOT NULL
)
ORGANIZE BY COLUMN@
COMMENT ON TABLE hydro.monthly_levels IS 'Monthly aggregates (column-organized)'@

CREATE TABLE hydro.equipment OF hydro.equipment_t (REF IS equipment_oid USER GENERATED)@
CREATE TABLE hydro.sensors OF hydro.sensor_t UNDER hydro.equipment INHERIT SELECT PRIVILEGES@
COMMENT ON TABLE hydro.equipment IS 'Station equipment (typed table hierarchy root)'@

CREATE GLOBAL TEMPORARY TABLE hydro.recent_readings (
    station_id INTEGER NOT NULL,
    measured_at TIMESTAMP(0) NOT NULL,
    level DECIMAL(7, 1) NOT NULL
) ON COMMIT PRESERVE ROWS NOT LOGGED IN hydro_usertemp@
COMMENT ON TABLE hydro.recent_readings IS 'Session scratch table (created global temporary)'@

-- Label-based access control ------------------------------------------------

CREATE SECURITY LABEL COMPONENT hydro_sensitivity ARRAY ['CONFIDENTIAL', 'INTERNAL', 'PUBLIC']@
CREATE SECURITY POLICY hydro_policy COMPONENTS hydro_sensitivity WITH DB2LBACRULES@
ALTER SECURITY POLICY hydro_policy USE GROUP AUTHORIZATIONS USE ROLE AUTHORIZATIONS@
CREATE SECURITY LABEL hydro_policy.confidential COMPONENT hydro_sensitivity 'CONFIDENTIAL'@
CREATE SECURITY LABEL hydro_policy.public COMPONENT hydro_sensitivity 'PUBLIC'@
-- To the instance owner's group: an ID cannot grant to itself.
GRANT SECURITY LABEL hydro_policy.confidential TO GROUP db2iadm1 FOR ALL ACCESS@
GRANT SECURITY LABEL hydro_policy.public TO ROLE hydro_readers FOR READ ACCESS@
GRANT EXEMPTION ON RULE DB2LBACWRITEARRAY WRITEDOWN FOR hydro_policy TO GROUP db2iadm1@

CREATE TABLE hydro.station_contacts (
    contact_id INTEGER NOT NULL GENERATED ALWAYS AS IDENTITY,
    station_id INTEGER NOT NULL,
    contact_name VARCHAR(60) NOT NULL,
    phone VARCHAR(20),
    visibility DB2SECURITYLABEL NOT NULL,
    CONSTRAINT station_contacts_pk PRIMARY KEY (contact_id),
    CONSTRAINT contacts_station_fk FOREIGN KEY (station_id) REFERENCES hydro.stations
)
SECURITY POLICY hydro_policy@
COMMENT ON TABLE hydro.station_contacts IS 'Station contacts, rows protected by security labels'@

-- Indexes ---------------------------------------------------------------------

CREATE INDEX hydro.measurements_time ON hydro.measurements (measured_at) PARTITIONED@
CREATE INDEX hydro.alerts_open ON hydro.alerts (station_id, acknowledged)@
CREATE INDEX hydro.stations_name ON hydro.stations (LOWER(name))@
CREATE UNIQUE INDEX hydro.rivers_name_inc ON hydro.rivers (name) INCLUDE (length_km)@
CREATE INDEX hydro.audit_new_status ON hydro.station_audit (new_row)
    GENERATE KEY USING XMLPATTERN '/station/@status' AS SQL VARCHAR(20)@
CREATE UNIQUE INDEX hydro.equipment_serial ON hydro.equipment (serial_no)@

-- Functions -------------------------------------------------------------------

CREATE FUNCTION hydro.level_status(p_station_id INTEGER, p_level DECIMAL(7, 1))
RETURNS VARCHAR(6)
LANGUAGE SQL NOT DETERMINISTIC NO EXTERNAL ACTION READS SQL DATA
RETURN (
    SELECT CASE
        WHEN p_level >= s.alarm_level_cm + hydro.red_margin_cm THEN 'red'
        WHEN p_level >= s.alarm_level_cm THEN 'orange'
        WHEN p_level >= s.warning_level_cm THEN 'yellow'
        ELSE 'green'
    END
    FROM hydro.stations s
    WHERE s.station_id = p_station_id
)@
COMMENT ON FUNCTION hydro.level_status IS 'Alert level of a reading at a station'@

CREATE FUNCTION hydro.station_stats(p_code VARCHAR(5), p_from TIMESTAMP, p_to TIMESTAMP)
RETURNS TABLE (
    readings INTEGER,
    min_level DECIMAL(7, 1),
    max_level DECIMAL(7, 1),
    avg_level DECIMAL(7, 1),
    level_spread DECIMAL(7, 1)
)
LANGUAGE SQL NOT DETERMINISTIC NO EXTERNAL ACTION READS SQL DATA
RETURN
    SELECT COUNT(*), MIN(m.level), MAX(m.level), DECIMAL(ROUND(AVG(m.level), 1), 7, 1),
           MAX(m.level) - MIN(m.level)
    FROM hydro.measurements m
    JOIN hydro.stations s ON s.station_id = m.station_id
    WHERE s.code = p_code AND m.measured_at >= p_from AND m.measured_at < p_to@

CREATE FUNCTION hydro.hours_above_warning(p_station_id INTEGER)
RETURNS INTEGER
LANGUAGE SQL NOT DETERMINISTIC NO EXTERNAL ACTION READS SQL DATA
BEGIN
    DECLARE v_warning DECIMAL(7, 1);
    DECLARE v_hours INTEGER DEFAULT 0;
    SELECT warning_level_cm INTO v_warning FROM hydro.stations WHERE station_id = p_station_id;
    SELECT COUNT(*) INTO v_hours FROM hydro.measurements
    WHERE station_id = p_station_id AND level >= v_warning;
    RETURN v_hours;
END@
COMMENT ON FUNCTION hydro.hours_above_warning IS 'Readings at or above the warning level (compiled SQL PL)'@

-- Triggers --------------------------------------------------------------------

CREATE TRIGGER hydro.alert_number
NO CASCADE BEFORE INSERT ON hydro.alerts
REFERENCING NEW AS n
FOR EACH ROW
SET n.alert_no = NEXT VALUE FOR hydro.alert_number_seq@

CREATE TRIGGER hydro.measurement_alert
AFTER INSERT ON hydro.measurements
REFERENCING NEW TABLE AS new_rows
FOR EACH STATEMENT
INSERT INTO hydro.alerts (station_id, raised_at, level, water_level)
SELECT station_id, measured_at, status, hydro.level_cm(level)
FROM (
    SELECT n.station_id, n.measured_at, n.level, hydro.level_status(n.station_id, n.level) AS status
    FROM new_rows n
) AS r
WHERE status <> 'green'@

CREATE TRIGGER hydro.station_audit
AFTER UPDATE OR DELETE ON hydro.stations
REFERENCING OLD AS o NEW AS n
FOR EACH ROW
BEGIN
    IF UPDATING THEN
        INSERT INTO hydro.station_audit (station_id, old_row, new_row)
        VALUES (o.station_id,
                XMLDOCUMENT(XMLELEMENT(NAME "station",
                    XMLATTRIBUTES(o.code AS "code", o.status AS "status"),
                    XMLELEMENT(NAME "name", o.name),
                    XMLELEMENT(NAME "warning", o.warning_level_cm),
                    XMLELEMENT(NAME "alarm", o.alarm_level_cm))),
                XMLDOCUMENT(XMLELEMENT(NAME "station",
                    XMLATTRIBUTES(n.code AS "code", n.status AS "status"),
                    XMLELEMENT(NAME "name", n.name),
                    XMLELEMENT(NAME "warning", n.warning_level_cm),
                    XMLELEMENT(NAME "alarm", n.alarm_level_cm))));
    ELSE
        INSERT INTO hydro.station_audit (station_id, old_row)
        VALUES (o.station_id,
                XMLDOCUMENT(XMLELEMENT(NAME "station",
                    XMLATTRIBUTES(o.code AS "code", o.status AS "status"),
                    XMLELEMENT(NAME "name", o.name),
                    XMLELEMENT(NAME "warning", o.warning_level_cm),
                    XMLELEMENT(NAME "alarm", o.alarm_level_cm))));
    END IF;
END@

-- Retired stations keep their history: deleting one fails.
CREATE TRIGGER hydro.keep_retired_stations
NO CASCADE BEFORE DELETE ON hydro.stations
REFERENCING OLD AS o
FOR EACH ROW
WHEN (o.status = 'retired')
SIGNAL SQLSTATE '75001' ('Retired stations keep their history')@

-- Views -----------------------------------------------------------------------

CREATE VIEW hydro.latest_levels AS
SELECT code, station, river, measured_at, level, flow_m3s, hydro.level_status(station_id, level) AS status
FROM (
    SELECT s.station_id, s.code, s.name AS station, r.name AS river, m.measured_at, m.level, m.flow_m3s,
           ROW_NUMBER() OVER (PARTITION BY s.station_id ORDER BY m.measured_at DESC) AS rn
    FROM hydro.stations s
    JOIN hydro.rivers r ON r.river_id = s.river_id
    JOIN hydro.measurements m ON m.station_id = s.station_id
) AS t
WHERE rn = 1@

CREATE VIEW hydro.open_alerts AS
SELECT a.alert_no, s.code, s.name AS station, a.raised_at, a.level, a.water_level
FROM hydro.alerts a
JOIN hydro.stations s ON s.station_id = a.station_id
WHERE NOT a.acknowledged@

CREATE VIEW hydro.active_stations AS
SELECT station_id, code, name, river_id, status, warning_level_cm, alarm_level_cm
FROM hydro.stations
WHERE status = 'active'
WITH CHECK OPTION@

CREATE VIEW hydro.station_overview AS
SELECT s.code, s.name AS station, r.name AS river, s.status, s.warning_level_cm, s.alarm_level_cm
FROM hydro.stations s
JOIN hydro.rivers r ON r.river_id = s.river_id@

CREATE VIEW hydro.station_distances AS
SELECT a.code AS from_code, b.code AS to_code, r.name AS river,
       DECIMAL(hydro.make_point(a.lat, a.lon)..distance_km(hydro.make_point(b.lat, b.lon)), 7, 1) AS distance_km
FROM hydro.stations a
JOIN hydro.stations b ON b.river_id = a.river_id AND b.code > a.code
JOIN hydro.rivers r ON r.river_id = a.river_id@

CREATE VIEW hydro.station_peaks AS
SELECT station_id, hydro.max(water_level) AS peak_level, COUNT(*) AS alerts
FROM hydro.alerts
GROUP BY station_id@

CREATE TRIGGER hydro.station_overview_update
INSTEAD OF UPDATE ON hydro.station_overview
REFERENCING OLD AS o NEW AS n
FOR EACH ROW
UPDATE hydro.stations
SET status = n.status, warning_level_cm = n.warning_level_cm, alarm_level_cm = n.alarm_level_cm
WHERE code = o.code@

-- Materialized query tables ---------------------------------------------------

CREATE TABLE hydro.daily_summary AS (
    SELECT station_id,
           DATE(measured_at) AS day,
           MIN(level) AS min_level,
           MAX(level) AS max_level,
           DECIMAL(ROUND(AVG(level), 1), 7, 1) AS avg_level,
           DECIMAL(ROUND(AVG(flow_m3s), 2), 9, 2) AS avg_flow_m3s,
           COUNT(*) AS readings
    FROM hydro.measurements
    GROUP BY station_id, DATE(measured_at)
)
DATA INITIALLY DEFERRED REFRESH DEFERRED MAINTAINED BY SYSTEM@
COMMENT ON TABLE hydro.daily_summary IS 'Daily statistics per station (REFRESH DEFERRED)'@

CREATE TABLE hydro.alert_counts AS (
    SELECT station_id, level, COUNT(*) AS alerts
    FROM hydro.alerts
    GROUP BY station_id, level
)
DATA INITIALLY DEFERRED REFRESH IMMEDIATE@
SET INTEGRITY FOR hydro.alert_counts IMMEDIATE CHECKED@
COMMENT ON TABLE hydro.alert_counts IS 'Alerts per station and level (REFRESH IMMEDIATE)'@

-- Procedures ------------------------------------------------------------------

CREATE PROCEDURE hydro.refresh_daily_summary()
LANGUAGE SQL MODIFIES SQL DATA
BEGIN
    EXECUTE IMMEDIATE 'REFRESH TABLE hydro.daily_summary';
END@

CREATE PROCEDURE hydro.acknowledge_alerts(IN p_code VARCHAR(5), OUT p_count INTEGER)
LANGUAGE SQL MODIFIES SQL DATA
BEGIN
    UPDATE hydro.alerts
    SET acknowledged = TRUE
    WHERE NOT acknowledged
      AND station_id IN (SELECT station_id FROM hydro.stations WHERE code = p_code);
    GET DIAGNOSTICS p_count = ROW_COUNT;
END@
COMMENT ON PROCEDURE hydro.acknowledge_alerts IS 'Marks the open alerts of a station as handled'@

CREATE PROCEDURE hydro.station_report(IN p_code VARCHAR(5))
LANGUAGE SQL READS SQL DATA
DYNAMIC RESULT SETS 1
BEGIN
    DECLARE c CURSOR WITH RETURN TO CALLER FOR
        SELECT d.day, d.min_level, d.max_level, d.avg_level, d.avg_flow_m3s, d.readings
        FROM hydro.daily_summary d
        JOIN hydro.stations s ON s.station_id = d.station_id
        WHERE s.code = p_code
        ORDER BY d.day;
    OPEN c;
END@

CREATE PROCEDURE hydro.highest_reading(OUT p_station_id INTEGER, OUT p_measured_at TIMESTAMP(0), OUT p_level DECIMAL(7, 1))
LANGUAGE SQL READS SQL DATA
BEGIN
    DECLARE v_cursor hydro.reading_cursor;
    DECLARE v_row hydro.reading;
    SET v_cursor = CURSOR FOR
        SELECT station_id, measured_at, level FROM hydro.measurements
        ORDER BY level DESC, measured_at FETCH FIRST 1 ROW ONLY;
    OPEN v_cursor;
    FETCH v_cursor INTO v_row;
    CLOSE v_cursor;
    SET p_station_id = v_row.station_id;
    SET p_measured_at = v_row.measured_at;
    SET p_level = v_row.level;
END@

-- Module ----------------------------------------------------------------------

CREATE MODULE hydro.flood_tools@
ALTER MODULE hydro.flood_tools PUBLISH TYPE level_array AS DECIMAL(7, 1) ARRAY[]@
ALTER MODULE hydro.flood_tools ADD VARIABLE window_hours INTEGER DEFAULT 24@
ALTER MODULE hydro.flood_tools PUBLISH CONDITION station_unknown FOR SQLSTATE '75002'@
ALTER MODULE hydro.flood_tools PUBLISH FUNCTION peak_level(p_code VARCHAR(5))
RETURNS DECIMAL(7, 1)
LANGUAGE SQL NOT DETERMINISTIC NO EXTERNAL ACTION READS SQL DATA
BEGIN
    DECLARE v_levels level_array;
    DECLARE v_peak DECIMAL(7, 1);
    DECLARE i INTEGER DEFAULT 1;
    SELECT ARRAY_AGG(m.level ORDER BY m.measured_at DESC) INTO v_levels
    FROM hydro.measurements m
    JOIN hydro.stations s ON s.station_id = m.station_id
    WHERE s.code = p_code
      AND m.measured_at > (SELECT MAX(measured_at) FROM hydro.measurements) - window_hours HOURS;
    WHILE i <= CARDINALITY(v_levels) DO
        IF v_peak IS NULL OR v_levels[i] > v_peak THEN
            SET v_peak = v_levels[i];
        END IF;
        SET i = i + 1;
    END WHILE;
    RETURN v_peak;
END@
ALTER MODULE hydro.flood_tools PUBLISH PROCEDURE check_station(IN p_code VARCHAR(5))
LANGUAGE SQL READS SQL DATA
BEGIN
    IF NOT EXISTS (SELECT 1 FROM hydro.stations WHERE code = p_code) THEN
        SIGNAL station_unknown SET MESSAGE_TEXT = 'Unknown station';
    END IF;
END@
COMMENT ON MODULE hydro.flood_tools IS 'Flood analysis helpers'@

-- Aliases, usage list, XML schema ---------------------------------------------

CREATE ALIAS hydro.gauges FOR TABLE hydro.stations@
CREATE ALIAS hydro.next_alert_no FOR SEQUENCE hydro.alert_number_seq@
CREATE ALIAS hydro.flood FOR MODULE hydro.flood_tools@
CREATE PUBLIC ALIAS waterdata_stations FOR TABLE hydro.stations@

CREATE USAGE LIST hydro.measurements_usage FOR TABLE hydro.measurements@

CALL SYSPROC.XSR_REGISTER('HYDRO', 'STATION_XSD', 'urn:wds:station',
    BLOB('<?xml version="1.0"?>
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="station">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="name" type="xs:string"/>
        <xs:element name="warning" type="xs:decimal"/>
        <xs:element name="alarm" type="xs:decimal"/>
      </xs:sequence>
      <xs:attribute name="code" type="xs:string"/>
      <xs:attribute name="status" type="xs:string"/>
    </xs:complexType>
  </xs:element>
</xs:schema>'), NULL)@
CALL SYSPROC.XSR_COMPLETE('HYDRO', 'STATION_XSD', NULL, 0)@

-- Federation: a nickname over this same database ------------------------------

CREATE WRAPPER hydro_drda LIBRARY 'libdb2drda.so'@
CREATE SERVER hydro_loop TYPE DB2/UDB VERSION '12.1' WRAPPER hydro_drda
    AUTHORIZATION "db2inst1" PASSWORD "Wds_Test_2026" OPTIONS (DBNAME 'WDS')@
CREATE USER MAPPING FOR db2inst1 SERVER hydro_loop
    OPTIONS (REMOTE_AUTHID 'db2inst1', REMOTE_PASSWORD 'Wds_Test_2026')@

-- Data ------------------------------------------------------------------------

INSERT INTO hydro.rivers (name, length_km, countries) VALUES
    ('Duna', 2850, 'DE,AT,SK,HU,HR,RS,RO,BG,MD,UA'),
    ('Tisza', 966, 'UA,RO,HU,SK,RS'),
    ('Dráva', 749, 'IT,AT,SI,HR,HU'),
    ('Rába', 311, 'AT,HU'),
    ('Maros', 761, 'RO,HU'),
    ('Szamos', 418, 'RO,HU'),
    ('Körös', 91, 'HU'),
    ('Zagyva', 179, 'HU')@

INSERT INTO hydro.stations (code, name, river_id, lat, lon, status, warning_level_cm, alarm_level_cm, installed_on)
SELECT v.code, v.name, r.river_id, v.lat, v.lon, v.status, v.warn, v.alarm, DATE(v.installed)
FROM (VALUES
    (1, 'DU001', 'Budapest', 'Duna', 47.4979, 19.0402, 'active', 650, 750, '1960-04-01'),
    (2, 'DU002', 'Mohács', 'Duna', 45.9928, 18.6830, 'active', 700, 800, '1965-06-01'),
    (3, 'DU003', 'Esztergom', 'Duna', 47.7928, 18.7400, 'active', 600, 700, '1972-03-15'),
    (4, 'DU004', 'Paks', 'Duna', 46.6230, 18.8570, 'active', 650, 750, '1981-09-01'),
    (5, 'TI001', 'Szeged', 'Tisza', 46.2530, 20.1414, 'active', 700, 800, '1958-05-20'),
    (6, 'TI002', 'Szolnok', 'Tisza', 47.1621, 20.1825, 'active', 650, 750, '1961-07-01'),
    (7, 'TI003', 'Tokaj', 'Tisza', 48.1196, 21.4106, 'active', 600, 700, '1970-10-10'),
    (8, 'TI004', 'Vásárosnamény', 'Tisza', 48.1259, 22.3128, 'retired', 550, 650, '1955-01-01'),
    (9, 'DR001', 'Barcs', 'Dráva', 45.9600, 17.4580, 'active', 350, 450, '1975-04-01'),
    (10, 'DR002', 'Drávaszabolcs', 'Dráva', 45.8040, 18.2080, 'active', 400, 500, '1978-08-01'),
    (11, 'RA001', 'Győr', 'Rába', 47.6875, 17.6504, 'active', 300, 400, '1968-02-01'),
    (12, 'RA002', 'Szentgotthárd', 'Rába', 46.9525, 16.2735, 'active', 250, 350, '1990-05-05'),
    (13, 'MA001', 'Makó', 'Maros', 46.2190, 20.4800, 'active', 400, 500, '1966-03-01'),
    (14, 'SZ001', 'Csenger', 'Szamos', 47.8350, 22.6800, 'active', 450, 550, '1973-11-11'),
    (15, 'KO001', 'Gyula', 'Körös', 46.6460, 21.2810, 'active', 500, 600, '1969-07-07'),
    (16, 'ZA001', 'Jásztelek', 'Zagyva', 47.4840, 20.0010, 'active', 350, 450, '1985-09-09')
) AS v (seq, code, name, river, lat, lon, status, warn, alarm, installed)
JOIN hydro.rivers r ON r.name = v.river
ORDER BY v.seq@

-- Hourly readings for 90 days (2161 hours, h = 0 .. 2160 ending at the current
-- hour): a slow swing, a deterministic ripple, and a flood wave peaking about
-- 20 days ago (6 hours apart per station) that crosses the warning and alarm
-- levels, so the alert trigger has work to do. Paks stops reporting 10 days
-- ago, when its maintenance starts; the retired station has no readings.
INSERT INTO hydro.measurements (station_id, measured_at, level, flow_m3s, water_temp_c)
WITH hours (h) AS (
    SELECT 0 FROM sysibm.sysdummy1
    UNION ALL
    SELECT h + 1 FROM hours WHERE h < 2160
),
readings (station_id, length_km, h, measured_at, level) AS (
    SELECT s.station_id, r.length_km, hrs.h,
           TRUNC_TIMESTAMP(CURRENT TIMESTAMP, 'HH') - (2160 - hrs.h) HOURS,
           DECIMAL(ROUND(
                 s.warning_level_cm * 0.55
               + s.warning_level_cm * 0.2 * SIN(hrs.h * 6.283185307179586E0 / 1080 + s.station_id)
               + s.alarm_level_cm * 0.6 * EXP(-LEAST(POWER((hrs.h - 1680 - 6 * s.station_id) / 36E0, 2), 50))
               + 7.5 * SIN(hrs.h * 0.7 + s.station_id * 1.3) * COS(hrs.h * 0.31)
           , 1), 7, 1)
    FROM hydro.stations s
    JOIN hydro.rivers r ON r.river_id = s.river_id
    CROSS JOIN hours hrs
    WHERE s.status <> 'retired'
      AND NOT (s.code = 'DU004' AND hrs.h > 1920)
)
SELECT station_id, measured_at, level,
       DECIMAL(ROUND(POWER(GREATEST(level, 0) / 100E0, 1.6) * length_km / 10, 2), 9, 2),
       DECIMAL(ROUND(11 + 7 * SIN((h / 24E0 + 200) * 6.283185307179586E0 / 365) + SIN(h * 0.9 + station_id), 1), 4, 1)
FROM readings
ORDER BY station_id, h@

INSERT INTO hydro.maintenance_windows (station_id, starts_at, ends_at, note)
SELECT station_id, TRUNC_TIMESTAMP(CURRENT TIMESTAMP, 'HH') - 10 DAYS, TRUNC_TIMESTAMP(CURRENT TIMESTAMP, 'HH') + 5 DAYS,
       'Sensor replacement'
FROM hydro.stations WHERE code = 'DU004'
UNION ALL
SELECT station_id, TRUNC_TIMESTAMP(CURRENT TIMESTAMP, 'HH') - 60 DAYS, TRUNC_TIMESTAMP(CURRENT TIMESTAMP, 'HH') - 58 DAYS,
       'Gauge calibration'
FROM hydro.stations WHERE code = 'TI001'@

INSERT INTO hydro.equipment (equipment_oid, serial_no, station_id, installed_on)
SELECT hydro.equipment_t(station_id), 'LOG-' || code, station_id, installed_on
FROM hydro.stations@

INSERT INTO hydro.sensors (equipment_oid, serial_no, station_id, installed_on, measures, accuracy_cm)
SELECT hydro.sensor_t(100 + station_id), 'RAD-' || code, station_id, DATE('2020-01-01') + station_id MONTHS, 'water level', 0.5
FROM hydro.stations WHERE status <> 'retired'
UNION ALL
SELECT hydro.sensor_t(200 + station_id), 'TMP-' || code, station_id, DATE('2020-01-01') + station_id MONTHS, 'water temperature', NULL
FROM hydro.stations WHERE status <> 'retired'@

INSERT INTO hydro.station_contacts (station_id, contact_name, phone, visibility)
SELECT station_id, 'Duty officer ' || code, '+36 1 555 ' || DIGITS(SMALLINT(station_id * 37)),
       SECLABEL_BY_NAME('HYDRO_POLICY', 'PUBLIC')
FROM hydro.stations
UNION ALL
SELECT station_id, 'Gauge keeper ' || code, '+36 30 555 ' || DIGITS(SMALLINT(station_id * 53)),
       SECLABEL_BY_NAME('HYDRO_POLICY', 'CONFIDENTIAL')
FROM hydro.stations@

-- Leaves a row in the audit table through the trigger, and one in the history table.
UPDATE hydro.stations SET status = 'maintenance' WHERE code = 'DU004'@

-- Szeged's alerts were handled.
CALL hydro.acknowledge_alerts('TI001', ?)@
CALL hydro.refresh_daily_summary()@
INSERT INTO hydro.monthly_levels (station_id, month, min_level, max_level, avg_level, readings)
SELECT station_id, DATE(TRUNC_TIMESTAMP(measured_at, 'MM')), MIN(level), MAX(level),
       DECIMAL(ROUND(AVG(level), 1), 7, 1), COUNT(*)
FROM hydro.measurements
GROUP BY station_id, DATE(TRUNC_TIMESTAMP(measured_at, 'MM'))@

-- Objects that need the data or the full schema -------------------------------

CREATE INDEX hydro.daily_summary_key ON hydro.daily_summary (station_id, day)@

CREATE NICKNAME hydro.remote_rivers FOR hydro_loop."HYDRO"."RIVERS"@
COMMENT ON TABLE hydro.remote_rivers IS 'HYDRO.RIVERS read back through the federated loopback server'@

CREATE MASK hydro.audit_changed_by_mask ON hydro.station_audit
FOR COLUMN changed_by RETURN
    CASE WHEN SESSION_USER = 'DB2INST1' OR VERIFY_ROLE_FOR_USER(SESSION_USER, 'HYDRO_WRITERS') = 1
         THEN changed_by ELSE '(hidden)' END
ENABLE@
CREATE PERMISSION hydro.audit_rows ON hydro.station_audit
FOR ROWS WHERE SESSION_USER = 'DB2INST1' OR VERIFY_ROLE_FOR_USER(SESSION_USER, 'HYDRO_READERS') = 1
ENFORCED FOR ALL ACCESS
ENABLE@
ALTER TABLE hydro.station_audit ACTIVATE ROW ACCESS CONTROL ACTIVATE COLUMN ACCESS CONTROL@

-- Server-level objects ---------------------------------------------------------

CREATE TRUSTED CONTEXT hydro_analyst_ctx
BASED UPON CONNECTION USING SYSTEM AUTHID analyst
ATTRIBUTES (ADDRESS '192.168.122.1')
DEFAULT ROLE hydro_readers
DISABLE@

CREATE AUDIT POLICY hydro_audit CATEGORIES EXECUTE STATUS BOTH, CHECKING STATUS FAILURE ERROR TYPE NORMAL@
AUDIT TABLE hydro.stations USING POLICY hydro_audit@

CREATE EVENT MONITOR hydro_locks FOR LOCKING
WRITE TO UNFORMATTED EVENT TABLE (TABLE hydro.lock_events IN hydro_data)
MANUALSTART@

CREATE SERVICE CLASS hydro_batch@
CREATE WORKLOAD hydro_loader APPLNAME ('hydro_loader') SERVICE CLASS hydro_batch@
CREATE THRESHOLD hydro_long_activities
FOR SERVICE CLASS hydro_batch ACTIVITIES
ENFORCEMENT DATABASE
WHEN ACTIVITYTOTALTIME > 30 MINUTES
COLLECT ACTIVITY DATA WITHOUT DETAILS
CONTINUE@

CALL SYSPROC.ADMIN_TASK_ADD('HYDRO daily summary', NULL, NULL, NULL, '0 1 * * *',
    'HYDRO', 'REFRESH_DAILY_SUMMARY', NULL, NULL, 'Refreshes HYDRO.DAILY_SUMMARY every night')@

-- Grants ----------------------------------------------------------------------

GRANT ROLE hydro_readers TO ROLE hydro_writers@
GRANT ROLE hydro_readers TO USER analyst@
GRANT CONNECT ON DATABASE TO ROLE hydro_readers@
GRANT SELECTIN, EXECUTEIN ON SCHEMA hydro TO ROLE hydro_readers@
GRANT INSERT, UPDATE, DELETE ON TABLE hydro.measurements TO ROLE hydro_writers@
GRANT INSERT, UPDATE, DELETE ON TABLE hydro.alerts TO ROLE hydro_writers@
GRANT USAGE ON SEQUENCE hydro.alert_number_seq TO ROLE hydro_writers@
GRANT EXECUTE ON PROCEDURE hydro.acknowledge_alerts TO ROLE hydro_writers@
GRANT EXECUTE ON MODULE hydro.flood_tools TO ROLE hydro_readers@
GRANT READ ON VARIABLE hydro.red_margin_cm TO ROLE hydro_readers@
GRANT USE OF TABLESPACE hydro_data TO ROLE hydro_writers@
GRANT USAGE ON WORKLOAD hydro_loader TO ROLE hydro_writers@

-- Statistics ------------------------------------------------------------------

CALL SYSPROC.ADMIN_CMD('RUNSTATS ON TABLE hydro.measurements WITH DISTRIBUTION AND INDEXES ALL')@
CALL SYSPROC.ADMIN_CMD('RUNSTATS ON TABLE hydro.alerts AND INDEXES ALL')@
CALL SYSPROC.ADMIN_CMD('RUNSTATS ON TABLE hydro.stations AND INDEXES ALL')@
