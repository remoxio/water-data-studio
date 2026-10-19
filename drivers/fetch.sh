#!/usr/bin/env bash
# Fills this folder with the JDBC driver jars Water Data Studio loads, each
# from its vendor's official release channel and verified against the
# SHA-256 pinned below. Safe to re-run; jars that match are kept.
#
# SAP publishes jConnect (Sybase ASE) only inside its products: set SYBASE to
# an SAP ASE or SAP ASE SDK installation and the jar is copied from there.
set -euo pipefail
cd "$(dirname "$0")"

MAVEN=https://repo1.maven.org/maven2

# local name | URL | sha256
DOWNLOADS=(
  "postgresql.jar|$MAVEN/org/postgresql/postgresql/42.7.14/postgresql-42.7.14.jar|73914527305a40cce504b0d3d90b23caf565136912d607ae8ae7c5895512332c"
  "mssql-jdbc.jar|$MAVEN/com/microsoft/sqlserver/mssql-jdbc/13.6.1.jre11/mssql-jdbc-13.6.1.jre11.jar|4f470d23dfdf187ece2d1f9feb33d9dbd2230051b9c9676456727692a1b97d5e"
  "mysql-connector-j.jar|$MAVEN/com/mysql/mysql-connector-j/26.7.0/mysql-connector-j-26.7.0.jar|69084713593a4aa8d07c383619b9639276f08bccf8faf1c562178147d389b1e1"
  "mariadb-java-client.jar|$MAVEN/org/mariadb/jdbc/mariadb-java-client/3.5.10/mariadb-java-client-3.5.10.jar|919b8c1c771d9ee3465811462f242c9543ab401e140c64988ddbf1d8abcb18b2"
  # Oracle: the driver, national character sets, and XMLType support.
  "ojdbc17.jar|$MAVEN/com/oracle/database/jdbc/ojdbc17/23.26.3.0.0/ojdbc17-23.26.3.0.0.jar|17ad1c2d5242432cc4db9e2a7f67762bc8a4086cbcb3cd81f6ffaa2a510c41d8"
  "orai18n.jar|$MAVEN/com/oracle/database/nls/orai18n/23.26.3.0.0/orai18n-23.26.3.0.0.jar|f1583639ab751194b36c36a385ebf3c61655786c059f759066ec91b2e8924ae5"
  "xdb.jar|$MAVEN/com/oracle/database/xml/xdb/23.26.3.0.0/xdb-23.26.3.0.0.jar|9dbba48cbca58fb5cc3f902e7a5356ad5a0e9bcc8e42bbbe6e66adf1d84f46d5"
  "xmlparserv2.jar|$MAVEN/com/oracle/database/xml/xmlparserv2/23.26.3.0.0/xmlparserv2-23.26.3.0.0.jar|b7ee75d15a191eb2005f481a4f87e594c0260aad2e68cc533c3e76ec3eea74c4"
  "sqlite-jdbc.jar|$MAVEN/org/xerial/sqlite-jdbc/3.53.4.0/sqlite-jdbc-3.53.4.0.jar|bcb1f51e36f940867e83342f9efbf5968ac44a6bef4d397bb4af7b17b45cd2fb"
  "db2-jcc.jar|$MAVEN/com/ibm/db2/jcc/12.1.5.0/jcc-12.1.5.0.jar|04150111a29370247d162c3f05b8e938bf1314f19a63ad9a5302d88dd478e8e8"
  "informix-jdbc.jar|$MAVEN/com/ibm/informix/jdbc/15.0.1.4/jdbc-15.0.1.4.jar|152fe3380e414261266d7bde6bacae348c94b6db0cf16f969d1094368449cec7"
  # jTDS: open-source TDS driver for SQL Server and Sybase ASE.
  "jtds.jar|$MAVEN/net/sourceforge/jtds/jtds/1.3.1/jtds-1.3.1.jar|aac05ebf5504c91b29420129b02dd878a86c52f8fa6eccf9235e0bfd7a60bef1"
  "derby.jar|$MAVEN/org/apache/derby/derby/10.17.1.0/derby-10.17.1.0.jar|764e4c133f860a8876e835ef2306efecad27a742d27f05bc4bce669432c6b397"
  "derbyclient.jar|$MAVEN/org/apache/derby/derbyclient/10.17.1.0/derbyclient-10.17.1.0.jar|8f3e7a1f2eec23faf8c1c0fb21767b37c4d60d32223362a1f82a740b39b3726a"
  "derbyshared.jar|$MAVEN/org/apache/derby/derbyshared/10.17.1.0/derbyshared-10.17.1.0.jar|fb68bab30785375c1f8cb5e9583b349750f8904d6f7ee15ce8e1c30b6be30ef4"
  "derbytools.jar|$MAVEN/org/apache/derby/derbytools/10.17.1.0/derbytools-10.17.1.0.jar|c1e24e47d944a7c4c6fa88ad1a0989d7cf37e4108dc2fbde8cb07e758087996e"
  "hive-jdbc-standalone.jar|$MAVEN/org/apache/hive/hive-jdbc/4.2.1/hive-jdbc-4.2.1-standalone.jar|8a6633722aff9865b94a67f3af4d42c22f425e45203721fdf5bbf54fb8c7ec3e"
  # Apache Cassandra publishes no JDBC driver: ING's wrapper bundled with
  # the official Apache Cassandra Java driver.
  "cassandra-jdbc.jar|https://github.com/ing-bank/cassandra-jdbc-wrapper/releases/download/v5.0.4/cassandra-jdbc-wrapper-5.0.4-bundle.jar|5eeeeaeb0547fb204a5194870a2cb8d10451d8de747f3f563ca32760a36ea566"
  # MongoDB's official JDBC driver (Atlas SQL / Enterprise), with native
  # libmongosqltranslate for Linux, macOS and Windows inside.
  "mongodb-jdbc.jar|$MAVEN/org/mongodb/mongodb-jdbc/4.0.0/mongodb-jdbc-4.0.0-all.jar|6e4438cad39bb9090c7f584172d43ab5f5d2f8a3cc3abbe9a5c8d84cdc1dacdd"
)

# local name | variable naming the vendor's install | file name to look for there
FROM_INSTALL=(
  "jconn4.jar|SYBASE|jconn4.jar"
)

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

for entry in "${DOWNLOADS[@]}"; do
  IFS='|' read -r name url sum <<<"$entry"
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
done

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
