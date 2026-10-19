#!/usr/bin/env bash
# Re-creates the waterdata database on both MongoDB servers in the test VM
# (Community and Enterprise), then rebuilds the SQL schema the JDBC driver needs.
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
here=$(cd "$(dirname "$0")" && pwd)

for svc in mongo mongo-enterprise; do
  echo "$svc"
  ssh -o BatchMode=yes "wds@$HOST" "cd testenv && docker compose exec -T $svc sh -c 'cat > /tmp/waterdata.js' && docker compose exec -T $svc mongosh --quiet -u wds -p Wds_Test_2026 --authenticationDatabase admin /tmp/waterdata.js" \
    < "$here/waterdata.js"
done
ssh -o BatchMode=yes "wds@$HOST" 'cd testenv && docker compose run --rm -T mongo-schema'
