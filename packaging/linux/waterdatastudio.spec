# Built by packaging/package.sh from the staged install: rpmbuild packs the
# files as they are, without its own stripping or jar repacking.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

Name:           waterdatastudio
Version:        %{wds_version}
Release:        1
Summary:        Query, browse and manage databases
License:        MIT OR Apache-2.0
URL:            https://github.com/remoxio/water-data-studio
ExclusiveArch:  x86_64
AutoReqProv:    no
Requires:       libxkbcommon, libxkbcommon-x11, libxcb, vulkan-loader, fontconfig, freetype

%description
Water Data Studio is a database query and administration tool. It connects
through the databases' official JDBC drivers, downloaded the first time
each is needed, and bundles the Java runtime they need.

%install
cp -a %{wds_root}/. %{buildroot}/

%files
/usr/share/waterdatastudio
/usr/bin/waterdatastudio
/usr/bin/wds
/usr/share/applications/waterdatastudio.desktop
/usr/share/icons/hicolor/*/apps/waterdatastudio.png
