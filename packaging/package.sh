#!/usr/bin/env bash
# Builds Water Data Studio's installers for the platform it runs on, into
# target/dist:
#
#   Linux    .tar.gz, .deb (dpkg-deb) and .rpm (rpmbuild)
#   Windows  WaterDataStudioUserSetup-x64-<version>.exe (Inno Setup 6)
#   macOS    Water Data Studio.app, zipped
#
# Each holds the app, the wds command line tool and the trimmed Java runtime
# (runtime.sh, checked against the drivers drivers/fetch.sh downloads), on
# Linux the desktop-look helpers built beside them; the app downloads the
# drivers on first use. Needs Rust and a JDK 21 for the
# platform.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
dist=target/dist
stage=target/stage
rm -rf "$dist" "$stage"
mkdir -p "$dist" "$stage"

cargo build --release --locked -p wds-app -p wds-cli
drivers/fetch.sh
packaging/runtime.sh "$stage/jre"
# <dir> <exe suffix>: the app as installed, with the runtime beside it.
# Drivers are not shipped: the app downloads each on first use.
stage_app() {
  mkdir -p "$1"
  cp "target/release/waterdatastudio$2" "target/release/wds$2" "$1/"
  cp -R "$stage/jre" "$1/jre"
  # Linux: the desktop's Qt style, GTK 3 theme or libadwaita draw controls
  # through these (gpui-helper's desktop-look), where their development files
  # were there to build them; without them the app draws its own.
  cp target/release/desktop-look-* "$1/" 2>/dev/null || true
}

linux() {
  local name=WaterDataStudio-linux-x64
  stage_app "$stage/$name" ""
  tar -C "$stage" -czf "$dist/$name-$version.tar.gz" "$name"

  # VS Code's layout: the app in /usr/share, its commands linked from /usr/bin.
  local root=$stage/root
  mkdir -p "$root/usr/bin" "$root/usr/share/applications" "$root/usr/share/icons"
  cp -a "$stage/$name" "$root/usr/share/waterdatastudio"
  ln -s ../share/waterdatastudio/waterdatastudio "$root/usr/bin/waterdatastudio"
  ln -s ../share/waterdatastudio/wds "$root/usr/bin/wds"
  cp packaging/linux/waterdatastudio.desktop "$root/usr/share/applications/"
  cp -R packaging/icons/hicolor "$root/usr/share/icons/"

  local glibc
  glibc=$(objdump -T target/release/waterdatastudio | grep -o 'GLIBC_[0-9.]*' | cut -d_ -f2 | sort -V | tail -1)
  local deb=$stage/deb
  cp -a "$root" "$deb"
  mkdir "$deb/DEBIAN"
  cat >"$deb/DEBIAN/control" <<EOF
Package: waterdatastudio
Version: $version
Architecture: amd64
Maintainer: Water Data Studio <info@remoxio.app>
Installed-Size: $(du -sk "$root" | cut -f1)
Depends: libc6 (>= $glibc), libxkbcommon0, libxkbcommon-x11-0, libxcb1, libvulkan1, libfontconfig1, libfreetype6
Recommends: libwayland-client0
Section: devel
Priority: optional
Homepage: https://github.com/remoxio/water-data-studio
Description: Query, browse and manage databases
 Water Data Studio is a database query and administration tool. It connects
 through the databases' official JDBC drivers, downloaded the first time
 each is needed, and bundles the Java runtime they need.
EOF
  # xz: older dpkg cannot read the zstd newer ones default to.
  dpkg-deb -Zxz --root-owner-group --build "$deb" "$dist/waterdatastudio_${version}_amd64.deb"

  rpmbuild -bb packaging/linux/waterdatastudio.spec \
    --define "_topdir $PWD/$stage/rpmbuild" \
    --define "_rpmdir $PWD/$dist" \
    --define "_build_name_fmt %%{NAME}-%%{VERSION}-%%{RELEASE}.%%{ARCH}.rpm" \
    --define "wds_version $version" \
    --define "wds_root $PWD/$root"
}

windows() {
  stage_app "$stage/windows" .exe
  local iscc=iscc
  command -v iscc >/dev/null || iscc="/c/Program Files (x86)/Inno Setup 6/ISCC.exe"
  # Git Bash would turn the /D options into paths.
  MSYS2_ARG_CONV_EXCL='*' "$iscc" \
    "/DAppVersion=$version" \
    "/DStageDir=$(cygpath -w "$PWD/$stage/windows")" \
    "/DDistDir=$(cygpath -w "$PWD/$dist")" \
    packaging/windows/waterdatastudio.iss
}

macos() {
  local arch bundle="$stage/Water Data Studio.app"
  arch=$(uname -m)
  [[ $arch == x86_64 ]] && arch=x64
  local contents=$bundle/Contents
  mkdir -p "$contents/MacOS" "$contents/PlugIns" "$contents/Resources"
  cp target/release/waterdatastudio target/release/wds "$contents/MacOS/"
  cp -R "$stage/jre" "$contents/PlugIns/jre"
  cp packaging/icons/waterdatastudio.icns "$contents/Resources/"
  sed "s/@VERSION@/$version/g" packaging/macos/Info.plist >"$contents/Info.plist"
  # Ad hoc: Apple silicon runs nothing unsigned.
  codesign --force --deep --sign - "$bundle"
  ditto -c -k --sequesterRsrc --keepParent "$bundle" "$dist/WaterDataStudio-darwin-$arch-$version.zip"
}

case $(uname -s) in
  Linux) linux ;;
  Darwin) macos ;;
  MINGW* | MSYS* | CYGWIN*) windows ;;
  *) echo "Unsupported platform: $(uname -s)" >&2; exit 1 ;;
esac
ls -l "$dist"
