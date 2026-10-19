#!/usr/bin/env bash
# Re-creates the waterdata sample database in the SAP ASE container of the test VM.
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
DIR=$(dirname "$0")

ssh -o BatchMode=yes "wds@$HOST" 'cd testenv && docker compose exec -T sybase sh -c "
    cat > /tmp/waterdata.sql
    . /opt/sybase/SYBASE.sh
    isql -Usa -PmyPassword -SMYSYBASE -J utf8 -w 200 --retserverror -i /tmp/waterdata.sql
    rc=\$?
    rm -f /tmp/waterdata.sql
    exit \$rc"' < "$DIR/waterdata.sql"
