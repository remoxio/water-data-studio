-- HPL/SQL stored procedures of the waterdata sample (kept in the metastore).
-- Run after waterdata.hql in HPL/SQL mode:
--   beeline -u 'jdbc:hive2://localhost:10000/waterdata;mode=hplsql' -n hive -f procedures.hql

CREATE OR REPLACE PROCEDURE acknowledge_alerts(p_code STRING)
BEGIN
  DECLARE v_station INT;
  SELECT station_id INTO v_station FROM waterdata.stations WHERE code = p_code;
  UPDATE waterdata.alerts SET acknowledged = true
  WHERE station_id = v_station AND acknowledged = false;
END;

CREATE OR REPLACE PROCEDURE station_stats(p_code STRING)
BEGIN
  SELECT s.code, count(*) AS readings, min(m.measured_at) AS first_reading, max(m.measured_at) AS last_reading
  FROM waterdata.measurements m
  JOIN waterdata.stations s ON s.station_id = m.station_id
  WHERE s.code = p_code
  GROUP BY s.code;
END;

CREATE OR REPLACE PROCEDURE river_stations(p_river STRING)
BEGIN
  SELECT s.code, s.name, s.status
  FROM waterdata.stations s
  JOIN waterdata.rivers r ON r.river_id = s.river_id
  WHERE r.name = p_river
  ORDER BY s.code;
END;

CALL acknowledge_alerts('TI001');
CALL station_stats('DU001');
CALL river_stations('Tisza');
