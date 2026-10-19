#!/bin/sh
# Runs inside the cassandra container from /tmp/waterdata (see load-sample.sh).
set -eu
cd /tmp/waterdata

cp=$(ls /opt/cassandra/lib/*.jar | grep -v -e high-scale-lib -e sjk-cli | tr '\n' ':')
mkdir -p classes /var/lib/cassandra/triggers
java -cp "$(ls /opt/cassandra/lib/ecj-*.jar)" org.eclipse.jdt.internal.compiler.batch.Main -17 -nowarn -proc:none -cp "$cp" -d classes triggers/*.java
python3 -c 'import shutil; shutil.make_archive("waterdata-triggers", "zip", "classes")'
cp waterdata-triggers.zip /var/lib/cassandra/triggers/waterdata-triggers.jar
nodetool reloadtriggers

python3 generate.py /tmp/waterdata
cqlsh --request-timeout=300 -f schema.cql >/dev/null
cqlsh --request-timeout=300 -f data.cql >/dev/null

expected=$(cat expected)
actual=$(cqlsh --request-timeout=300 -e "SELECT count(*) FROM waterdata.measurements" | sed -n 4p | tr -d ' ')
if [ "$actual" != "$expected" ]; then
    echo "measurements: $actual rows, expected $expected" >&2
    exit 1
fi
