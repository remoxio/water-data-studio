"""Writes data.cql and measurements.csv for the waterdata keyspace into the
directory given as the first argument. The values come from formulas (no
randomness); the time axis ends at the current hour."""

import csv
import math
import os
import sys
from collections import defaultdict
from datetime import datetime, timedelta, timezone
from decimal import Decimal

out = sys.argv[1]

RIVERS = [
    (1, "Duna", 2850, ["DE", "AT", "SK", "HU", "HR", "RS", "RO", "BG", "MD", "UA"]),
    (2, "Tisza", 966, ["UA", "RO", "HU", "SK", "RS"]),
    (3, "Dráva", 749, ["IT", "AT", "SI", "HR", "HU"]),
    (4, "Rába", 311, ["AT", "HU"]),
    (5, "Maros", 761, ["RO", "HU"]),
    (6, "Szamos", 418, ["RO", "HU"]),
    (7, "Körös", 91, ["HU"]),
    (8, "Zagyva", 179, ["HU"]),
]

STATIONS = [
    (1, "DU001", "Budapest", 1, 47.4979, 19.0402, "active", 650, 750, "1960-04-01"),
    (2, "DU002", "Mohács", 1, 45.9928, 18.6830, "active", 700, 800, "1965-06-01"),
    (3, "DU003", "Esztergom", 1, 47.7928, 18.7400, "active", 600, 700, "1972-03-15"),
    (4, "DU004", "Paks", 1, 46.6230, 18.8570, "active", 650, 750, "1981-09-01"),
    (5, "TI001", "Szeged", 2, 46.2530, 20.1414, "active", 700, 800, "1958-05-20"),
    (6, "TI002", "Szolnok", 2, 47.1621, 20.1825, "active", 650, 750, "1961-07-01"),
    (7, "TI003", "Tokaj", 2, 48.1196, 21.4106, "active", 600, 700, "1970-10-10"),
    (8, "TI004", "Vásárosnamény", 2, 48.1259, 22.3128, "retired", 550, 650, "1955-01-01"),
    (9, "DR001", "Barcs", 3, 45.9600, 17.4580, "active", 350, 450, "1975-04-01"),
    (10, "DR002", "Drávaszabolcs", 3, 45.8040, 18.2080, "active", 400, 500, "1978-08-01"),
    (11, "RA001", "Győr", 4, 47.6875, 17.6504, "active", 300, 400, "1968-02-01"),
    (12, "RA002", "Szentgotthárd", 4, 46.9525, 16.2735, "active", 250, 350, "1990-05-05"),
    (13, "MA001", "Makó", 5, 46.2190, 20.4800, "active", 400, 500, "1966-03-01"),
    (14, "SZ001", "Csenger", 6, 47.8350, 22.6800, "active", 450, 550, "1973-11-11"),
    (15, "KO001", "Gyula", 7, 46.6460, 21.2810, "active", 500, 600, "1969-07-07"),
    (16, "ZA001", "Jásztelek", 8, 47.4840, 20.0010, "active", 350, 450, "1985-09-09"),
]
BORDER = {"DU002", "TI004", "DR001", "DR002", "RA002", "MA001", "SZ001", "KO001"}

HOURS = 90 * 24
now = datetime.now(timezone.utc).replace(minute=0, second=0, microsecond=0)
start = now - timedelta(hours=HOURS)
river_by_id = {r[0]: r for r in RIVERS}


def q(text):
    return "'" + text.replace("'", "''") + "'"


def ts(t):
    return t.strftime("%Y-%m-%d %H:%M:%S+0000")


def reading(sid, warn, alarm, length_km, h):
    days = h / 24
    level = (warn * 0.55
             + warn * 0.2 * math.sin(days / 45 * 2 * math.pi + sid)
             + alarm * 0.6 * math.exp(-min(((h - (HOURS - 480 + sid * 6)) / 24 / 1.5) ** 2, 50))
             + 7.5 * math.sin(h * 12.9898 + sid * 78.233))
    level = Decimal(f"{level:.1f}")
    flow = Decimal(f"{(max(float(level), 0) / 100) ** 1.6 * length_km / 10:.2f}")
    temp = Decimal(f"{11 + 7 * math.sin((days + 200) / 365 * 2 * math.pi) + math.sin(h * 7.31 + sid):.1f}")
    return level, flow, temp


cql = ["USE waterdata;"]
for rid, name, length, countries in RIVERS:
    cql.append(f"INSERT INTO rivers (river_id, name, length_km, countries) VALUES "
               f"({rid}, {q(name)}, {length}, [{', '.join(q(c) for c in countries)}]);")

for sid, code, name, rid, lat, lon, status, warn, alarm, installed in STATIONS:
    river = river_by_id[rid][1]
    tags = [river.lower(), "automatic"] + (["border"] if code in BORDER else [])
    cql.append(
        "INSERT INTO stations (station_id, code, name, river_id, river_name, location, status, "
        "warning_level_cm, alarm_level_cm, thresholds, installed_on, tags, attributes) VALUES "
        f"({sid}, {q(code)}, {q(name)}, {rid}, {q(river)}, {{lat: {lat}, lon: {lon}}}, {q(status)}, "
        f"{warn}, {alarm}, {{warning_cm: {warn}, alarm_cm: {alarm}}}, {q(installed)}, "
        f"{{{', '.join(q(t) for t in tags)}}}, "
        f"{{'telemetry': {q('gsm' if sid % 3 else 'satellite')}, 'gauge_zero_m': {q(f'{80 + sid * 3.7:.2f}')}}});")

rows = 0
daily = defaultdict(list)
acknowledged = []
with open(os.path.join(out, "measurements.csv"), "w", newline="") as f:
    writer = csv.writer(f)
    for sid, code, name, rid, lat, lon, status, warn, alarm, installed in STATIONS:
        if status == "retired":
            continue
        for h in range(HOURS + 1):
            if code == "DU004" and h > HOURS - 240:
                break
            t = start + timedelta(hours=h)
            level, flow, temp = reading(sid, warn, alarm, river_by_id[rid][2], h)
            writer.writerow([sid, ts(t), code, level, flow, temp])
            rows += 1
            daily[(sid, t.date())].append((level, flow))
            if code == "TI001" and level >= warn:
                acknowledged.append(t)

cql.append("COPY measurements (station_id, measured_at, station_code, level_cm, flow_m3s, water_temp_c) "
           f"FROM {q(os.path.join(out, 'measurements.csv'))} WITH HEADER = false;")

for t in acknowledged:
    cql.append(f"UPDATE alerts SET acknowledged = true WHERE station_id = 5 AND raised_at = {q(ts(t))} IF EXISTS;")

for (sid, day), values in sorted(daily.items()):
    levels = [v[0] for v in values]
    flows = [v[1] for v in values]
    lo, hi = min(levels), max(levels)
    avg = (sum(levels) / len(levels)).quantize(Decimal("0.1"))
    avg_flow = (sum(flows) / len(flows)).quantize(Decimal("0.01"))
    profile = ", ".join(f"{float(v) / 100:.4f}" for v in (lo, hi, avg, avg_flow))
    cql.append("INSERT INTO daily_summary (station_id, day, min_level_cm, max_level_cm, avg_level_cm, "
               "avg_flow_m3s, readings, level_range, profile) VALUES "
               f"({sid}, {q(day.isoformat())}, {lo}, {hi}, {avg}, {avg_flow}, {len(values)}, "
               f"({lo}, {hi}), [{profile}]);")
    cql.append(f"UPDATE reading_counters SET readings = readings + {len(values)} "
               f"WHERE station_id = {sid} AND day = {q(day.isoformat())};")

cql.append("INSERT INTO maintenance_windows (station_id, starts_at, ends_at, note) VALUES "
           f"(4, {q(ts(now - timedelta(days=10)))}, {q(ts(now + timedelta(days=5)))}, 'Sensor replacement');")
cql.append("INSERT INTO maintenance_windows (station_id, starts_at, ends_at, note) VALUES "
           f"(5, {q(ts(now - timedelta(days=60)))}, {q(ts(now - timedelta(days=58)))}, 'Gauge calibration');")

for s in STATIONS:
    if s[6] != "active" or s[1] == "DU004":
        continue
    for k in range(24):
        cql.append(f"INSERT INTO station_heartbeats (station_id, seen_at, battery_v) VALUES "
                   f"({s[0]}, {q(ts(now - timedelta(hours=k)))}, {12.4 + 0.3 * math.sin(s[0] + k / 4):.2f});")

cql.append("UPDATE stations SET status = 'maintenance' WHERE station_id = 4;")

with open(os.path.join(out, "data.cql"), "w") as f:
    f.write("\n".join(cql) + "\n")
with open(os.path.join(out, "expected"), "w") as f:
    f.write(f"{rows}\n")
