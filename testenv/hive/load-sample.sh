#!/usr/bin/env bash
# Re-creates the waterdata database in the test VM's Hive.
set -euo pipefail

HOST=${WDS_TESTENV_HOST:-192.168.122.60}
here=$(cd "$(dirname "$0")" && pwd)
now_epoch=$(( $(date +%s) / 3600 * 3600 ))

hive() { ssh -o BatchMode=yes "wds@$HOST" "cd testenv && docker compose exec -T hive $1"; }

tar -C "$here" -cf - cleanup.hql waterdata.hql procedures.hql \
  | hive 'sh -c "rm -rf /tmp/waterdata && mkdir /tmp/waterdata && tar -C /tmp/waterdata -xf -"'

hive "beeline -u jdbc:hive2://localhost:10000/ -n hive --silent=true --force=true -f /tmp/waterdata/cleanup.hql" >/dev/null 2>&1 || true
if ! out=$(hive "beeline -u jdbc:hive2://localhost:10000/ -n hive --silent=true --hivevar now_epoch=$now_epoch -f /tmp/waterdata/waterdata.hql" 2>&1); then
  grep -v -e SLF4J -e '^\[WARN' -e '^No such file' -e '^$' <<<"$out" >&2
  exit 1
fi
# HPL/SQL mode often reports errors only in its output.
if ! out=$(hive "beeline -u 'jdbc:hive2://localhost:10000/waterdata;mode=hplsql' -n hive -f /tmp/waterdata/procedures.hql" 2>&1) \
    || grep -q -e 'ERROR' -e '^Error' <<<"$out"; then
  grep -v -e SLF4J -e '^INFO' <<<"$out" >&2
  exit 1
fi
