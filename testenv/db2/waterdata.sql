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

CREATE TABLE hydro.station_photos (
    station_id INTEGER NOT NULL,
    taken_on DATE NOT NULL,
    photo BLOB(1M) NOT NULL,
    caption VARCHAR(100),
    CONSTRAINT station_photos_pk PRIMARY KEY (station_id),
    CONSTRAINT station_photos_station_fk FOREIGN KEY (station_id) REFERENCES hydro.stations ON DELETE CASCADE
)@
COMMENT ON TABLE hydro.station_photos IS 'Photos of the stations'' staff gauges, as PNG'@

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

-- Photos of the staff gauges, PNG in a binary column.
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2025-09-18'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001414944415478DAED98C16D833014863F4796B8C20215F20ADDA0EA0A5D212B70AD7A638B8E901132096203726C5A0972410E2676C0AF55A422FB601E967FFBF97F7EEF17A867E46D470247356DAD865D29DDB981BE15827BDB09C0EDA47F28DBBDF3D8FA25E90018C6D74EB2B3721E0FBDDBF90920BF37750F7C7FFAC06AD9EBAF77F8F0BB5D80CAC529592C4DCD2AEA1078B19DEB5400A3C05955B109B6B514683CE07245F5B5CAA2E7A38690746415B52B49DA75645CC4BBC2B96626677AEE4A60051326CC048F6716D88E56D62BD8FCCBBBAD5ED721DFACF5738806032F2D3C1DFF2E31E2D876E39EAAA7AC0C7558910C9A25F3B9FA462223CC142A49A8869325F18E59DE8C6A0075653FCA4CA112846A4D4A794D2D4E298A9455F1A15A975223CB43371DD5517934B155B181BF15ABB4B997821BFF27B028A540A9FD2FCE7C014FF055D8250072A90000000049454E44AE426082'),
       'Staff gauge at Budapest'
FROM hydro.stations WHERE code = 'DU001'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2025-10-02'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001334944415478DAED58CB0DC2300C7DA92271250BA02A2BB00162055660855EE1D81BA330029354D9A01CA9900A074493D01462231510C921B1ACBED8B1FDF2A99883DF322430A949DAE7AD81E65A6E0D5071C1A6EBE8E0D6E9C78DB6F186DF2D929A8EB9D41CCB536F18AFB6D7009A1D2038E0D306D8BA5E33DC562CB727054AA1986B6ECAB40192C093A2E057D837455B72813A00CE4D84B779C87296DF666CCD506D5BE003D81E42597086A6848FEDC0BEB63F831E0E981E5C9E7E11EDBED1E854E94FD5B658C621579D74DE93C1001606981DBE8418B468FB794FBB276F1BAA0188E973F1CE1FAB95BD739320A6547152753976417C22E63DAD0400E79A421253AA18A98AA15450946C4A412556D153154729659F54562B493C7264A1FEE16F45A6DD273F115C859FC02C4A0142ACDF58F31519235413428707EE0000000049454E44AE426082'),
       'Staff gauge at Mohács'
FROM hydro.stations WHERE code = 'DU002'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2026-03-11'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A63010000013D4944415478DAED584B0E8230107D439AB0850B98A657F006C62B7805AFC0D6B8E3161EC1237812C20D70E9270117225268B11D1317D82EDAE9E74DA76F3A9D002DC12F1102D8AB88C9D90291E4EE5C0075C904D75DC50097BDFAA76CD75A33A74B5259A79AB6AD383B93D6FCF46E276700485EDD2D80DBC1154CBAD5971DB077373B0528618764DAEFC419721FB056AE797800BDC0719661166C0B2E5019C0B274B0569A768EE453A3394DC419723DFD08DD90568951C335C7207589A129160DCA4E98B21E4F7D607B328B4EBB4AFDDFDDA6B5DBBA4D27DD8FDE6000AB12589CBE605BF77B783D79CF50852E215A4589E15A314A871E627015C755CDB923714294A3510100F466DF4B0CAE62B8CA25A48CA2608714D21055FEAE720BA996E5A6EA8F0AAF38EAC994CEF46FC52837D75C7061FE0466851440B4FDE2CC0F3EB055D8422A829F0000000049454E44AE426082'),
       'Staff gauge at Esztergom'
FROM hydro.stations WHERE code = 'DU003'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2026-04-27'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E86096486192D13465A4C828283C3C3C1E325A1E4A6301000001404944415478DAED58C18D8330109C8D56E20B0D44C82D5C07A7B4702DA405BED1FDE8E24A4809A904D101795E7212E4831CEC6087DD3B453A643FECC1F2D8CBAC7757406FD0B70D1259D4D87D6CB029B5273740DF2AC9BDED14E476D2BF54EDDE19567C49BA3B1EC6B1D39C4CCEF0D2BB9D9F01200F2CDD03B87E05C914B5FAFB007C46CC2E00CAD5215944966615EA2839D62E754A80227256555885DAAC259A1972B920F1DAA2C2FEAC41A86A64156AB71AB16BC8B8C9EC0E971A5E2563DF94C00E262C9809BE9E79A2B6A4A87A64F32FEF36ED96313F2CFA398AC900DE5B607BFABBC090A9EDFA3D654F5D1AEA60EB631096F0D7F2437514C0E42A8DAB86B3153102CB87590600BAAB2F82C9550A572D09A959C8EA904291A24AEEAA652135AA3C74D35916C5D10453B196BF15CF6A73AF2537F39FC0AA900288F6BF78E71B10A355D8EC3394E60000000049454E44AE426082'),
       'Staff gauge at Paks'
FROM hydro.stations WHERE code = 'DU004'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2025-11-05'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C40000012A4944415478DAED57CD0DC22014FEB0C433AEA00B34C1013CB8822B7400A7F0E8B95338400F1DC1090C0B18BD5A6BF5A0A96D410BCFA4FE415278217CBCE67DEF7B0093A0B71E3CD8A971EB9585C290EAB950C0860A5665E70E2E2A7DB7D156B5E1CB9364E7B4FCBCA37816B5A1CBDC664004E0B8220943EC0F4B604EFB6D265EA18AF5A388AC6764B12F804EE09F8936A702A5011CAEDB714168F21C84D71D4F6B73B411DF810DF0FD8E101877C862D4B125B83EABEF201F07ECE1C524902DD1D69D5A5325DF95DB6C66879C96569E3A6758028C04B0551F220CFB68EF35DE7DF5A495A104009F3C37C768AE650B7BAAC4F5F354BD46559E96727F628EB5594F55D754D948CA687AAABAA5CA4E52B723364FAAB3FF4815777B84322A78A03FB5A6544901DC812ABD5D00327F5E9B0DF37D9C0000000049454E44AE426082'),
       'Staff gauge at Szeged'
FROM hydro.stations WHERE code = 'TI001'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2026-02-20'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001364944415478DAED57C10D8230147D15E2B9AEA00B90D4013CB8822B30805378F4CC140EC0811198C07401835715D183A6026DA1AD8644ED4F687F7E78FDE4BFFF4A4B18DC6D040FB6B2B0E6571C53D7CC1507F6AE602E067B70551B87AD366F4C3FDD24452B702B5C32D3C634646F93DAA8B41580CB4E230C7AECFEEAD31658EB3E9B5060E22C49D20D1DC748F4E01E3B277E03B4028FE3183F51EDD015C814E028EFC705912A73103D56BCE6DADE16C016F8754608942B9C1334B102DC8CCA2B307DC1B4079380F5545B4E6A4C15FBCADE262B33E4527865669D3905661438F0CF09C3BCDA478977BF7BBA6D43298070D1EDCED17E976CCCA9A28FC753F51E55652614DBE1CEA5A8A76A68AA4C24A5743D55C3526526A9E75FB24CEBD17FA4CAE24C722BDA173E0BB07CEB224B574901A10555B2DD01339F6089106828180000000049454E44AE426082'),
       'Staff gauge at Szolnok'
FROM hydro.stations WHERE code = 'TI002'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2026-05-08'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E859A5AF609648C828283C3C3C2C78821E325A073EE4C4000001374944415478DAED57C1ADC2300C7DA115E774032416A81406E0C00AACD001988223E74EC1003D300213A02E80CA157E7FE14009B4096D6CA41E20961A5B695E1CF9C5AE2B14F83282079324EC5F72C068C2F57C00AA9C09AEF4C000E72FE3A0D1AE1AEA4B2E49D1FDFE5AEB82E35934D4A0775B9E0040025802F8DB92C0420FE70DB0221E3B028464A76454EB7182940C7EC825F50590041E2709BE22DA2117A82CE078DF8F0B629BE720BEEFF8BFB7471BE913D8023F7B84C0BAC3254513ABC1CD597307F53E606F1B9340F544DB74EA4C95FABDBB2D966EEB16DA2A77E46367C05402C79C19ED93C1BBAF9EBC32940108E7DDE60CEDB562ED4E95BC3F9EAACFA82A773AE93ACC9931EBA91A9A2A9794B29A9EAA61A9724BA9FA435766AFB3BF4815A127B916ED7F4A0238327B920537A5809040952937A0C45FA63CB4AF0B0000000049454E44AE426082'),
       'Staff gauge at Tokaj'
FROM hydro.stations WHERE code = 'TI003'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2025-08-30'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E855B9C3609648288C96C828283C3C3C1E325A6D919324000001404944415478DAED58518A8330107D8981FEEA0DC41308B99357F077E99FB7E8850A3D41F006DDCF7561B3FBA1B5D12435198A2C9201CD30CCCB849979499449D0852381A344386C0ABCA4465680EE89603DBF08E0DE78EF9A6DBD188ED924F795E1771AEF94C86C31ECDADBF92700E4B66B03E0FBF21ACC7CABFEFA00CE5BCB2E0096932959B85D4F2DBA6DB047862E6D8051E053DBE210D91654A07480EBDB362EAB5D91B37A9CF1E7E6EDED19B8023FEF08997386A1C3123B8397567B06E94F98F76292C98D6CDB41834B25536FEF488C22CA9D15FF23DBAC09A7EF28066142235F81B21F9FF76E430A785C38BD6A89B5EF04AE9ED345A8E9A0A3944AF773125FA8A5651500C08DECC7A8A95484528550CAA90A32A5502556C5972A8C525396B532AD228A4786CEAB43FDADF0C5A9D6DFE41160654726530AE0A1E7B353FE00C1E75AD7FC01DB340000000049454E44AE426082'),
       'Staff gauge at Barcs'
FROM hydro.stations WHERE code = 'DR001'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2026-01-15'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E873AA8C609648467D5FC828283C3C3C1E325AD770E679000001294944415478DAED58410E8320101C90A4D7FA03E30B4CF853BFE0B53D7AEBC79AF802E20F7AAD87D21EB48A8215B689495B36113684D99581010293A01B4704079908E9ACC0336A6605E88608D64341003746B929DB7A527DF522B9FAF67CF4F59592994DAA4DD77609A03DEF69E0DB1138B10FD8667B22785796F431B755DC00FF936D41054A07B8A8D77149E1CA9C145DC47BED661BD5089C81C73B42E28CD056986207F0B4D58E2097095BBC982472856D3BA9F754C9B8B63714461AB66FA73FC0363BF86BBF33436DBEBF7D01B2A6FBAC312BE075AF5C7433CCFBF6E07C0C17E0C6838E7262E86620F18D9B59AD0200B8C17E881BA78A30553E9272BA822C29E45155E153E527A99E65ADCC5611A423C3E7F93FBC56F07CF6641002567666B2A400EE7BC43AED099EC7599FE0B29F930000000049454E44AE426082'),
       'Staff gauge at Győr'
FROM hydro.stations WHERE code = 'RA001'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2026-06-03'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E8AA967D6096487D6950C828283C3C3C1E325A1EB04609000001404944415478DAED58416AC330101CC9825CDD1F18BFC0A03FE50BBE96DEFC8B7C28901718FD203D3681AA3DC8D8B22527AB0D98B4D182E54178B46277672D2434F82691C949A6DCCB1AD45CCFD6003D976CC6219D6C318DDB467BD8B0799522394FF8E7CCF15C3A5C6E5FDB02D3B86E7B00D743288CF293B0EBAF77E023B26D51026F6C490A0275D7A28B922976E972034C22EFDA16FF22DA8A4BD4117273BACF2B9A98E7A2712B7E9F566B7B242EC8D319A188AE70E930E78EE4F96CB8825E0FD8EAC1A4D077A21D3A25A74AE7DADE501869ED7ADEA21F8AB6D8D315E8CCAB796AAA8E4065DCF3446DA80720ABDBB0C2F2DB81EC9D5A1360FED1715265CD18C41BB00A661500482FFA2930A78A912A8AA4A250B125853AAB2A3D5534490D51B6BD3FAB9274E46159FFF5DB0A929F7A793590400EAF33145B5280A4FEDCA3F60BDBE55A36AD6A58B00000000049454E44AE426082'),
       'Staff gauge at Makó'
FROM hydro.stations WHERE code = 'MA001'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2025-12-09'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E88C9BAA6096485F6E7DC828283C3C3C1E325A51FBE4CF0000013C4944415478DAED58CB8D8330107D369672251D202A40724F69816BB437BAD886564A05C81D648F9B95D69B0388F807F1CC8103F2489891CDF3586FFCCCC842836F12054C32B53E640D5A6E646B80910B364B43075BA7DD976DE3BD8EB549EEDBE3FF774EE4DA7BEDB9B785D34E7601F0FB99278CFA3B58F5CF15F8C85CB6A881335B9222809E7A0CD9E0D01E43390049E053DFE3106C2B2E5027C0DDED3DAEEA5291AB6E9AF1EF96661BC30B18805F3542959CE131C0C72E60BF379E41AF13B65A9854FA0DDB71D0EC54E9B2B77714C699F4B97F1C8B4BBE882673B66D2EDB5F4063A6E728B5E7084036DB6E83F0DB19EC54A804B7FCE838A9B2662171C36DA25E0500D2619FE2965431529523A9A4ABD892425B54454F559EA46696EDE8F62A928E1C5FB647BCAD88E2B4E13500011C5F5D28B6A400995B1924ED09393959416CFB03970000000049454E44AE426082'),
       'Staff gauge at Csenger'
FROM hydro.stations WHERE code = 'SZ001'@
INSERT INTO hydro.station_photos (station_id, taken_on, photo, caption)
SELECT station_id, DATE('2026-03-24'),
       BLOB(X'89504E470D0A1A0A0000000D494844520000007800000050040300000020B5ACBA0000001E504C5445F5F5F5FAD65CB0D6F096C4E89BA0736096486E7346C828283C3C3C1E325A212CAC08000001324944415478DAED984B0E82301086FF96266EF506841390F44E5C81AD71C7293C91892720DC4097626275518422453BB3201ADB8476D2F4EB9479C0A44283DF24224C6A8A4CD4902957730D9886099BBE63C08DD32F6A6D331A7E35484EA4E5F76E3C71348BD1B0546C1700AEFB3300ACC9F0650BEC84736AFAB1378058D38FBD2A51599AF1CE6D153F8024785596FC08FB266B2B2EA83D707EFCCC25B94F7392DB1D6FC7D9D8EEC11778A81112EF0E6D8531DBC3E3D9E90E7ADE60B38549A23F587BAA34D8553AC6F672B028C2F3C03627F2420D7600D2C63EB1F6B445E1B3A49C1553BCAEEDE06CD88E20C61F1DC755A6E98DF8464C27B30A00A4637D8A185DC57055484A7945C54E296431ABE8AE0A4BA9CECAA6766715298F1C5966FF705B21B3E1B6800CD753CDEC9402646859E16D0FF46F58285A7AE0230000000049454E44AE426082'),
       'Staff gauge at Gyula'
FROM hydro.stations WHERE code = 'KO001'@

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
