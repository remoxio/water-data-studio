# PostgreSQL with pldebugger, which WDS's PL/pgSQL debugger uses.
FROM postgres:18
RUN apt-get update \
 && apt-get install -y --no-install-recommends postgresql-18-pldebugger \
 && rm -rf /var/lib/apt/lists/*
