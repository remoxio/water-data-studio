#!/usr/bin/env bash
# Re-creates the waterdata sample database in the SQL Server container of the test VM.
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
DIR=$(dirname "$0")

ssh -o BatchMode=yes "wds@$HOST" 'cd testenv && docker compose exec -T mssql sh -c "
    cat > /tmp/waterdata.sql
    /opt/mssql-tools18/bin/sqlcmd -C -S localhost -U sa -P \"\$MSSQL_SA_PASSWORD\" -I -b -f 65001 -i /tmp/waterdata.sql
    rc=\$?
    rm -f /tmp/waterdata.sql
    exit \$rc"' < "$DIR/waterdata.sql"
