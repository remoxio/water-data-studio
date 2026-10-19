#!/usr/bin/env bash
# Loads the waterdata sample into the MariaDB service of the test VM.
set -euo pipefail
HOST=${WDS_TESTENV_HOST:-192.168.122.60}
script="$(dirname "$0")/waterdata.sql"
start=$(date +%s)
ssh -o BatchMode=yes "wds@$HOST" \
    'cd testenv && docker compose exec -T mariadb sh -c "MYSQL_PWD=\"\$MARIADB_ROOT_PASSWORD\" exec mariadb -uroot --default-character-set=utf8mb4 --silent"' \
    < "$script"
echo "waterdata loaded into MariaDB on $HOST in $(($(date +%s) - start)) s"
