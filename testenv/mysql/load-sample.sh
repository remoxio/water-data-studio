#!/usr/bin/env bash
# Loads the waterdata sample into the MySQL service of the test VM.
set -euo pipefail
HOST=${WDS_TESTENV_HOST:-192.168.122.60}
script="$(dirname "$0")/waterdata.sql"
start=$(date +%s)
ssh -o BatchMode=yes "wds@$HOST" \
    'cd testenv && docker compose exec -T mysql sh -c "MYSQL_PWD=\"\$MYSQL_ROOT_PASSWORD\" exec mysql -uroot --default-character-set=utf8mb4 --silent"' \
    < "$script"
echo "waterdata loaded into MySQL on $HOST in $(($(date +%s) - start)) s"
