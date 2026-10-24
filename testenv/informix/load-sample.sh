#!/usr/bin/env bash
# Loads the Informix `waterdata` sample into the test VM. Run from the repo root.
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
DIR=$(cd "$(dirname "$0")" && pwd)

in_container() {
    ssh -o BatchMode=yes "wds@$HOST" "cd testenv && docker compose exec -T -u informix informix $*"
}

in_container "sh -c 'cat > /tmp/waterdata.sql'" < "$DIR/waterdata.sql"
in_container "sh -c 'cat > /tmp/waterdata_station_photos.unl'" < "$DIR/waterdata_station_photos.unl"

in_container "bash -l -s" <<'EOF'
set -euo pipefail
export DB_LOCALE=en_US.819 CLIENT_LOCALE=en_US.utf8

# Like DROP DATABASE ... WITH (FORCE): close sessions that have the database open.
sessions=$(echo "output to pipe 'cat' without headings
    select odb_sessionid from sysopendb
     where odb_dbname = 'waterdata' and odb_sessionid <> dbinfo('sessionid');" \
    | dbaccess sysmaster - 2>/dev/null | awk '$1 ~ /^[0-9]+$/ {print $1}')
for sid in $sessions; do
    onmode -z "$sid" || true
done
[ -z "$sessions" ] || sleep 2

if ! DBACCNOIGN=1 dbaccess - /tmp/waterdata.sql > /tmp/waterdata.log 2>&1; then
    cat /tmp/waterdata.log
    exit 1
fi
rm -f /tmp/waterdata.sql /tmp/waterdata.log /tmp/waterdata_station_notes.unl /tmp/waterdata_station_photos.unl

echo "output to pipe 'cat' without headings
    select 'rivers', count(*) from rivers union all
    select 'stations', count(*) from stations union all
    select 'measurements', count(*) from measurements union all
    select 'alerts', count(*) from alerts union all
    select 'maintenance_windows', count(*) from maintenance_windows union all
    select 'station_photos', count(*) from station_photos union all
    select 'station_audit', count(*) from station_audit union all
    select 'daily_summary', count(*) from daily_summary union all
    select 'instruments', count(*) from instruments;" | dbaccess waterdata - 2>/dev/null | awk 'NF == 2'
EOF
