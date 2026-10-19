# MongoDB SQL Schema Builder. It writes the `__sql_schemas` collection that
# the official JDBC driver needs on self-managed Enterprise servers.
FROM ubuntu:24.04

ARG VERSION=v2.0.0
ARG SHA256=ac8ef77225387dd98fd6ea34c426a4599b6cbe02ec0aea0659e1eb43131c9a0c
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && curl -fsSL -o /usr/local/bin/mongodb-schema-manager \
      "https://translators-connectors-releases.s3.amazonaws.com/mongodb-schema-manager/x86_64/linux/openssl3/mongodb-schema-manager-${VERSION}" \
 && echo "${SHA256}  /usr/local/bin/mongodb-schema-manager" | sha256sum -c - \
 && chmod +x /usr/local/bin/mongodb-schema-manager

ENTRYPOINT ["mongodb-schema-manager"]
