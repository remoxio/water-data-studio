#!/usr/bin/env bash
# Builds the SQLite `waterdata` sample, testenv/sqlite/waterdata.db, from
# waterdata.sql. Run from the repo root.
#
# Uses python3's sqlite3 module: the script needs FTS5, R*Tree and the math
# functions, which not every sqlite3 command-line build has.
set -euo pipefail

DIR=$(cd "$(dirname "$0")" && pwd)
DB="$DIR/waterdata.db"
TMP="$DB.tmp"

rm -f "$TMP" "$TMP-journal"
trap 'rm -f "$TMP" "$TMP-journal"' EXIT

python3 -I - "$TMP" "$DIR/waterdata.sql" <<'PY'
import sqlite3, sys
db, script = sys.argv[1:]
con = sqlite3.connect(db)
with open(script, encoding="utf-8") as f:
    con.executescript(f.read())
problems = con.execute("pragma foreign_key_check").fetchall() + [
    r for r in con.execute("pragma integrity_check") if r[0] != "ok"]
if problems:
    sys.exit(f"waterdata.db failed its checks: {problems[:5]}")
for table in ("rivers", "stations", "measurements", "alerts", "maintenance_windows", "station_photos",
              "station_audit", "daily_summary", "station_search", "station_area"):
    print(f"{table:<20} {con.execute(f'select count(*) from {table}').fetchone()[0]:>6}")
con.close()
PY

rm -f "$DB" "$DB-journal" "$DB-wal" "$DB-shm"
mv "$TMP" "$DB"
