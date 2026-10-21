#!/usr/bin/env bash
# Re-creates the waterdata sample database in the SQL Server container of the
# test VM, then waterdata2 from it, then the test users.
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
DIR=$(dirname "$0")

run() {
    ssh -o BatchMode=yes "wds@$HOST" 'cd testenv && docker compose exec -T mssql sh -c "
        cat > /tmp/script.sql
        /opt/mssql-tools18/bin/sqlcmd -C -S localhost -U sa -P \"\$MSSQL_SA_PASSWORD\" -I -b -f 65001 -i /tmp/script.sql
        rc=\$?
        rm -f /tmp/script.sql
        exit \$rc"' < "$1"
}

run "$DIR/waterdata.sql"
run "$DIR/waterdata2.sql"
run "$DIR/users.sql"
