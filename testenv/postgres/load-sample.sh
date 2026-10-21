#!/usr/bin/env bash
# Re-creates the waterdata sample database in the VM's PostgreSQL, then
# waterdata2 from it, then the test users.
set -euo pipefail
HOST=${WDS_TESTENV_HOST:-192.168.122.60}
here=$(cd "$(dirname "$0")" && pwd)
ssh -o BatchMode=yes "wds@$HOST" \
  'cd testenv && docker compose exec -T postgres psql -U postgres -v ON_ERROR_STOP=1 -q' \
  < "$here/waterdata.sql"
ssh -o BatchMode=yes "wds@$HOST" \
  'cd testenv && docker compose exec -T postgres psql -U postgres -v ON_ERROR_STOP=1 -q' \
  < "$here/waterdata2.sql"
ssh -o BatchMode=yes "wds@$HOST" \
  'cd testenv && docker compose exec -T postgres psql -U postgres -v ON_ERROR_STOP=1 -q' \
  < "$here/users.sql"
