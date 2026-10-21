#!/usr/bin/env bash
# Loads the waterdata sample into the MySQL service of the test VM, then
# copies it into waterdata2 and changes that, then the test users.
set -euo pipefail
HOST=${WDS_TESTENV_HOST:-192.168.122.60}
here="$(dirname "$0")"
start=$(date +%s)
# Runs standard input with the shell of the MySQL container, as root.
in_mysql() {
    ssh -o BatchMode=yes "wds@$HOST" 'cd testenv && docker compose exec -T mysql sh -e'
}
sql() {
    ssh -o BatchMode=yes "wds@$HOST" \
        'cd testenv && docker compose exec -T mysql sh -c "MYSQL_PWD=\"\$MYSQL_ROOT_PASSWORD\" exec mysql -uroot --default-character-set=utf8mb4 --silent"'
}
# waterdata2 has a table in waterdata's tablespace until its script moves it.
echo 'drop database if exists waterdata2;' | sql
sql < "$here/waterdata.sql"
in_mysql <<'EOF'
export MYSQL_PWD="$MYSQL_ROOT_PASSWORD"
mysql -uroot -e 'drop database if exists waterdata2; create database waterdata2 character set utf8mb4 collate utf8mb4_hu_0900_ai_ci'
mysqldump -uroot --routines --triggers --events --single-transaction --set-gtid-purged=OFF waterdata \
    | mysql -uroot --default-character-set=utf8mb4 waterdata2
EOF
sql < "$here/waterdata2.sql"
sql < "$here/users.sql"
echo "waterdata and waterdata2 loaded into MySQL on $HOST in $(($(date +%s) - start)) s"
