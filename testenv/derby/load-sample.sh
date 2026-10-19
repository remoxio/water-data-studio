#!/usr/bin/env bash
# Loads the waterdata sample into the Derby database `waterdata` in the test VM
# (deletes and re-creates that database). Run from the repo root:
# testenv/derby/load-sample.sh
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
SSH=(ssh -o BatchMode=yes "wds@$HOST")

"${SSH[@]}" "cd testenv && docker compose exec -T derby sh -c 'cat > /tmp/waterdata.sql'" < "$DIR/waterdata.sql"

"${SSH[@]}" "cd testenv && docker compose exec -T derby sh" <<'EOF'
set -eu
ij() { java -cp '/opt/derby/lib/*' org.apache.derby.tools.ij "$@"; }
echo "connect 'jdbc:derby://localhost:1527/waterdata;user=wds;shutdown=true';" > /tmp/waterdata-shutdown.sql
ij /tmp/waterdata-shutdown.sql > /dev/null 2>&1 || true
rm -rf /data/waterdata
ij /tmp/waterdata.sql > /tmp/waterdata.log 2>&1
# ij does not stop on errors; the shutdown that enables SQL authorization reports 08006.
if grep -E '^(ERROR|WARNING)' /tmp/waterdata.log | grep -v '^ERROR 08006'; then
    tail -n 40 /tmp/waterdata.log
    echo "waterdata.sql failed, full log in the derby container: /tmp/waterdata.log" >&2
    exit 1
fi
echo "Derby sample loaded into database waterdata"
EOF
