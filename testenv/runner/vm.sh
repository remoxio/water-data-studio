# Runs as root on the test VM, sent by setup.sh with REPO, VERSION, SHA and
# TOKEN set before it. Installs what the tests build and run with, and the
# runner as a service of the user `runner`, who has neither sudo nor Docker.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive

RUNNER=runner
HOME_DIR=/home/$RUNNER
DIR=$HOME_DIR/actions-runner
MYSQL=mysql-8.4.11-linux-glibc2.28-x86_64-minimal
MYSQL_SHA=383f54e124d5f325d67f0c6912a8f96814eedc761a17ea30112e52fa4cc6b143

# The backup tests need a pg_dump as new as the server: PostgreSQL's own
# repository has it.
keyring=/usr/share/postgresql-common/pgdg/apt.postgresql.org.asc
if [[ ! -f $keyring ]]; then
  install -d "$(dirname "$keyring")"
  curl -fsSL -o "$keyring" https://www.postgresql.org/media/keys/ACCC4CF8.asc
fi
echo "deb [signed-by=$keyring] https://apt.postgresql.org/pub/repos/apt noble-pgdg main" \
  >/etc/apt/sources.list.d/pgdg.list
apt-get update -q
apt-get install -y -q build-essential pkg-config curl git python3 xz-utils \
  openjdk-21-jdk-headless \
  libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libwayland-dev \
  libfontconfig1-dev libfreetype-dev libvulkan-dev libzstd-dev \
  postgresql-client-18 mariadb-client

# MySQL's own client tools: Ubuntu's would replace MariaDB's.
if [[ ! -x /opt/$MYSQL/bin/mysqldump ]]; then
  curl -fsSL -o /tmp/mysql.tar.xz "https://cdn.mysql.com/Downloads/MySQL-8.4/$MYSQL.tar.xz"
  echo "$MYSQL_SHA  /tmp/mysql.tar.xz" | sha256sum -c --quiet -
  tar -xJf /tmp/mysql.tar.xz -C /opt
  rm /tmp/mysql.tar.xz
fi

# SAP ships jConnect only inside ASE: drivers/fetch.sh copies it from here.
install -d /opt/jconnect
docker cp wds-sybase-1:/opt/sybase/jConnect-16_0/classes/jconn4.jar /opt/jconnect/jconn4.jar
chmod 644 /opt/jconnect/jconn4.jar

id "$RUNNER" >/dev/null 2>&1 || useradd --create-home --shell /bin/bash "$RUNNER"
as_runner() { sudo -u "$RUNNER" -H "$@"; }

if [[ -x $HOME_DIR/.cargo/bin/rustup ]]; then
  as_runner "$HOME_DIR/.cargo/bin/rustup" update stable
else
  as_runner sh -c 'curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal'
fi

# Once installed, the runner updates itself.
if [[ ! -x $DIR/config.sh ]]; then
  as_runner mkdir -p "$DIR"
  url=https://github.com/actions/runner/releases/download/v$VERSION/actions-runner-linux-x64-$VERSION.tar.gz
  as_runner curl -fsSL -o "$DIR/runner.tar.gz" "$url"
  echo "$SHA  $DIR/runner.tar.gz" | sha256sum -c --quiet -
  as_runner tar -xzf "$DIR/runner.tar.gz" -C "$DIR"
  rm "$DIR/runner.tar.gz"
  "$DIR/bin/installdependencies.sh"
fi

cd "$DIR"
if [[ ! -f .runner ]]; then
  as_runner ./config.sh --unattended --url "https://github.com/$REPO" --token "$TOKEN" \
    --name wds-dbtest --labels wds-testenv --work _work --replace
fi

# What every job sees: the JDK the JVM is hosted from, the jConnect
# install, MySQL's tools, and cargo.
cat >.env <<EOF
LANG=C.UTF-8
JAVA_HOME=/usr/lib/jvm/java-21-openjdk-amd64
SYBASE=/opt/jconnect
WDS_TOOLS_MYSQL=/opt/$MYSQL/bin
EOF
echo "$HOME_DIR/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" >.path
chown "$RUNNER:" .env .path

[[ -f .service ]] || ./svc.sh install "$RUNNER"
./svc.sh stop >/dev/null 2>&1 || true
./svc.sh start
