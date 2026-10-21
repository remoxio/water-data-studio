#!/usr/bin/env bash
# Loads the waterdata sample into the MariaDB service of the test VM, then
# copies it into waterdata2 and changes that, then the test users (MySQL's
# script).
set -euo pipefail
HOST=${WDS_TESTENV_HOST:-192.168.122.60}
here="$(dirname "$0")"
start=$(date +%s)
# Runs standard input with the shell of the MariaDB container, as root.
in_mariadb() {
    ssh -o BatchMode=yes "wds@$HOST" 'cd testenv && docker compose exec -T mariadb sh -e'
}
sql() {
    ssh -o BatchMode=yes "wds@$HOST" \
        'cd testenv && docker compose exec -T mariadb sh -c "MYSQL_PWD=\"\$MARIADB_ROOT_PASSWORD\" exec mariadb -uroot --default-character-set=utf8mb4 --silent"'
}
sql < "$here/waterdata.sql"
in_mariadb <<'EOF'
export MYSQL_PWD="$MARIADB_ROOT_PASSWORD"
mariadb -uroot -e 'drop database if exists waterdata2; create database waterdata2 character set utf8mb4 collate utf8mb4_uca1400_hungarian_ai_ci'
mariadb-dump -uroot --routines --triggers --events --single-transaction --skip-add-locks waterdata \
    | mariadb -uroot --default-character-set=utf8mb4 waterdata2
EOF
sql < "$here/waterdata2.sql"
sql < "$here/../mysql/users.sql"
echo "waterdata and waterdata2 loaded into MariaDB on $HOST in $(($(date +%s) - start)) s"
