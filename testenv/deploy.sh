#!/usr/bin/env bash
# Copies the database stack to the test VM and starts it (or the named services).
#   testenv/deploy.sh                  # all services
#   testenv/deploy.sh postgres oracle  # a subset
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
here=$(cd "$(dirname "$0")" && pwd)

rsync -a --delete --exclude vm/ "$here/" "wds@$HOST:testenv/"
ssh "wds@$HOST" "cd testenv && docker compose up -d --build $*"
