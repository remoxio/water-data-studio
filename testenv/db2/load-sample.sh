#!/usr/bin/env bash
# Loads the waterdata sample into schema HYDRO of the Db2 database WDS in the
# test VM (re-creates it). Run from the repo root: testenv/db2/load-sample.sh
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
SSH=(ssh -o BatchMode=yes "wds@$HOST")

"${SSH[@]}" "cd testenv && docker compose exec -T db2 sh -c 'cat > /tmp/hydro_waterdata.sql && chmod 644 /tmp/hydro_waterdata.sql'" \
    < "$DIR/waterdata.sql"

"${SSH[@]}" "cd testenv && docker compose exec -T db2 su - db2inst1" <<'EOF'
mkdir -p /database/data/hydro_sg
export DB2CODEPAGE=1208
db2 connect to WDS > /dev/null || exit 1
db2 -td@ -v -s -f /tmp/hydro_waterdata.sql > /tmp/hydro_waterdata.log 2>&1
rc=$?
db2 terminate > /dev/null
# CLP return code bits: 1 no rows, 2 warning, 4 SQL error, 8 system error.
if [ $(( rc & 12 )) -ne 0 ]; then
    tail -n 60 /tmp/hydro_waterdata.log
    echo "waterdata.sql failed (CLP return code $rc), full log in the db2 container: /tmp/hydro_waterdata.log" >&2
    exit 1
fi
echo "Db2 sample loaded into WDS.HYDRO"
EOF
