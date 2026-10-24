#!/usr/bin/env bash
# Cargo's runner on macOS (.cargo/config.toml). The Dock names an app after
# its bundle, or a bare executable after its file, so `cargo run` starts the
# app from target/<profile>/Water Data Studio.app, whose executable links to
# the one Cargo built. Every other program (wds, tests) runs as it is.
set -euo pipefail

exe=$1
shift
if [[ $(basename "$exe") != waterdatastudio ]]; then
  exec "$exe" "$@"
fi

root=$(cd "$(dirname "$0")/../.." && pwd)
exe=$(cd "$(dirname "$exe")" && pwd)/waterdatastudio
contents="$(dirname "$exe")/Water Data Studio.app/Contents"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)

mkdir -p "$contents/MacOS" "$contents/Resources"
sed "s/@VERSION@/$version/g" "$root/packaging/macos/Info.plist" >"$contents/Info.plist"
cp "$root/packaging/icons/waterdatastudio.icns" "$contents/Resources/"
ln -sfn "$exe" "$contents/MacOS/waterdatastudio"
exec "$contents/MacOS/waterdatastudio" "$@"
