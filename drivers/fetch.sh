#!/usr/bin/env bash
# Fills this folder with the JDBC driver jars Water Data Studio loads, each
# from its vendor's official release channel and verified against the
# SHA-256 pinned in the list the app downloads them from on first use.
# Safe to re-run; jars that match are kept.
#
# SAP publishes jConnect (Sybase ASE) only inside its products: set SYBASE to
# an SAP ASE or SAP ASE SDK installation and the jar is copied from there.
set -euo pipefail
cd "$(dirname "$0")"

LIST=../crates/wds-jdbc/src/downloads.txt
MAVEN=https://repo1.maven.org/maven2/

# local name | variable naming the vendor's install | file name to look for there
FROM_INSTALL=(
  "jconn4.jar|SYBASE|jconn4.jar"
)

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

while IFS='|' read -r name url sum; do
  [[ -z $name || $name == \#* ]] && continue
  [[ $url == https://* ]] || url=$MAVEN$url
  if [[ -f $name && ! -L $name && $(sha256 "$name") == "$sum" ]]; then
    continue
  fi
  echo "Downloading $name"
  rm -f "$name"
  curl -fL --retry 3 -o "$name.part" "$url"
  if [[ $(sha256 "$name.part") != "$sum" ]]; then
    echo "Checksum mismatch for $name" >&2
    rm -f "$name.part"
    exit 1
  fi
  mv "$name.part" "$name"
done <"$LIST"

missing=()
for entry in "${FROM_INSTALL[@]}"; do
  IFS='|' read -r name var pattern <<<"$entry"
  [[ -f $name ]] && continue
  install=${!var:-}
  found=""
  if [[ -n $install ]]; then
    found=$(find "$install" -iname "$pattern" -print -quit 2>/dev/null || true)
  fi
  if [[ -n $found ]]; then
    cp "$found" "$name"
    echo "Copied $name from $found"
  else
    missing+=("$name (set $var to the vendor's install)")
  fi
done
if ((${#missing[@]})); then
  echo "Not available without the vendor's install:"
  printf '  %s\n' "${missing[@]}"
fi
