#!/usr/bin/env bash
# Builds the trimmed Java runtime bundled with Water Data Studio:
#
#     packaging/runtime.sh <output-dir>
#
# Needs a JDK 21 (JAVA_HOME or jlink on PATH) for the platform being packaged.
# Fails when a driver jar in drivers/ uses a module missing from MODULES.
set -euo pipefail
cd "$(dirname "$0")/.."

out=${1:?usage: runtime.sh <output-dir>}
bin=${JAVA_HOME:+$JAVA_HOME/bin/}

# What the drivers use (jdeps), and what they reach only at run time:
# elliptic-curve TLS, extended charsets (EBCDIC), locales, DNS lookups, zip.
MODULES=(
  java.base java.compiler java.desktop java.instrument java.management
  java.naming java.net.http java.rmi java.scripting java.security.jgss
  java.security.sasl java.sql java.sql.rowset jdk.httpserver jdk.management
  jdk.net jdk.security.auth jdk.security.jgss jdk.unsupported
  jdk.crypto.ec jdk.charsets jdk.localedata jdk.naming.dns jdk.zipfs
)
# Referenced but never loaded: the Cassandra bundle carries Lombok's
# compile-time classes.
UNUSED=(jdk.compiler)

# Drivers that are Java modules (Derby's) find each other on a module path.
modular=$(mktemp -d)
trap 'rm -rf "$modular"' EXIT
for jar in drivers/*.jar; do
  if "${bin}jar" --describe-module --file "$jar" 2>/dev/null | grep -q module-info.class; then
    cp "$jar" "$modular/"
  fi
done

missing=()
for jar in drivers/*.jar; do
  used=$("${bin}jdeps" --print-module-deps --ignore-missing-deps --multi-release 21 \
    --module-path "$modular" "$jar" | tail -1)
  for module in ${used//,/ }; do
    [[ $module == java.* || $module == jdk.* ]] || continue
    [[ " ${MODULES[*]} ${UNUSED[*]} " == *" $module "* ]] || missing+=("$module ($(basename "$jar"))")
  done
done
if ((${#missing[@]})); then
  echo "Modules the drivers need, missing from MODULES:" >&2
  printf '  %s\n' "${missing[@]}" >&2
  exit 1
fi

rm -rf "$out"
modules=$(IFS=,; echo "${MODULES[*]}")
"${bin}jlink" --add-modules "$modules" --strip-debug --strip-native-commands \
  --no-man-pages --no-header-files --compress=zip-6 --output "$out"
