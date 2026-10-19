#!/usr/bin/env bash
# Re-creates the waterdata sample in every server (or the named ones):
#   testenv/load-samples.sh
#   testenv/load-samples.sh oracle db2
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
if [ $# -eq 0 ]; then
  set -- $(cd "$here" && ls -d */ | tr -d / | while read -r dir; do
    [ -x "$here/$dir/load-sample.sh" ] && echo "$dir"; done)
fi
failed=()
for name in "$@"; do
  echo "== $name"
  start=$(date +%s)
  if "$here/$name/load-sample.sh"; then
    echo "   done in $(( $(date +%s) - start ))s"
  else
    failed+=("$name")
  fi
done
if [ ${#failed[@]} -gt 0 ]; then
  echo "failed: ${failed[*]}" >&2
  exit 1
fi
