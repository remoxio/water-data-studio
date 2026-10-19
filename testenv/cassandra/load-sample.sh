#!/usr/bin/env bash
# Re-creates the waterdata keyspace in the test VM's Cassandra.
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
here=$(cd "$(dirname "$0")" && pwd)

tar -C "$here" -cf - schema.cql generate.py load.sh triggers \
  | ssh -o BatchMode=yes "wds@$HOST" 'cd testenv && docker compose exec -T cassandra sh -c "rm -rf /tmp/waterdata && mkdir /tmp/waterdata && tar -C /tmp/waterdata -xf - && sh /tmp/waterdata/load.sh"'
