#!/usr/bin/env bash
# Makes the test VM a self-hosted GitHub Actions runner labelled
# wds-testenv, for CI's `servers` job. Run on the host, with gh logged in as
# an admin of the repository. Safe to re-run: the tools are updated and the
# registration kept.
set -euo pipefail
cd "$(dirname "$0")"

VM=${WDS_VM_SSH:-wds@192.168.122.60}
REPO=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
release=$(gh api repos/actions/runner/releases/latest --jq '.tag_name + "\n" + .body')
VERSION=$(head -1 <<<"$release" | sed 's/^v//')
SHA=$(sed -n 's/.*<!-- BEGIN SHA linux-x64 -->\([0-9a-f]\{64\}\)<!-- END SHA linux-x64 -->.*/\1/p' <<<"$release")
if [[ -z $SHA ]]; then
  echo "The runner's release $VERSION names no checksum for linux-x64." >&2
  exit 1
fi
TOKEN=$(gh api -X POST "repos/$REPO/actions/runners/registration-token" --jq .token)

# The values go in through the script, not the command line.
{
  printf 'REPO=%q VERSION=%q SHA=%q TOKEN=%q\n' "$REPO" "$VERSION" "$SHA" "$TOKEN"
  cat vm.sh
} | ssh "$VM" 'sudo bash -s'

gh api "repos/$REPO/actions/runners" \
  --jq '.runners[] | "\(.name): \(.status), labels \(.labels | map(.name) | join(", "))"'
