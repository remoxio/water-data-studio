#!/usr/bin/env bash
# Loads the waterdata sample into schema HYDRO of FREEPDB1 in the Oracle
# service of the test VM (re-creates it). Run from the repo root:
#   testenv/oracle/load-sample.sh
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
start=$(date +%s)

# SYSTEM's password comes from the container's ORACLE_PASSWORD; NLS_LANG keeps
# the Hungarian names intact.
status=0
output=$(ssh -o BatchMode=yes "wds@$HOST" \
    'cd testenv && docker compose exec -T oracle mkdir -p /opt/oracle/oradata/hydro_files < /dev/null &&
     docker compose exec -T -e NLS_LANG=AMERICAN_AMERICA.AL32UTF8 oracle bash -c '"'"'
        { printf "define admin_password = \"%s\"\n" "$ORACLE_PASSWORD"; cat; } | sqlplus -s -L /nolog'"'" \
    < "$DIR/waterdata.sql" 2>&1) || status=$?

printf '%s\n' "$output"
if [ "$status" -ne 0 ] || grep -qE '^(ORA|SP2|PLS)-[0-9]+|compilation errors' <<< "$output"; then
    echo "loading the Oracle waterdata sample failed (exit status $status)" >&2
    exit 1
fi
echo "waterdata loaded into Oracle FREEPDB1.HYDRO on $HOST in $(($(date +%s) - start)) s"
