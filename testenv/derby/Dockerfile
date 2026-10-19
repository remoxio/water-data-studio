# Apache Derby network server. There is no official image.
FROM eclipse-temurin:21-jre

ARG DERBY_VERSION=10.17.1.0
RUN curl -fsSL "https://archive.apache.org/dist/db/derby/db-derby-${DERBY_VERSION}/db-derby-${DERBY_VERSION}-lib.tar.gz" \
      | tar -xz -C /opt \
 && mv "/opt/db-derby-${DERBY_VERSION}-lib" /opt/derby

ENV DERBY_HOME=/opt/derby
WORKDIR /data
EXPOSE 1527
CMD ["java", "-Dderby.system.home=/data", "-jar", "/opt/derby/lib/derbyrun.jar", \
     "server", "start", "-h", "0.0.0.0", "-noSecurityManager"]
