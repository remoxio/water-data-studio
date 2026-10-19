-- Server-level objects of the waterdata sample. Run with --force=true before
-- waterdata.hql: on the first run none of them exists yet.
SET ROLE ADMIN;
DROP SCHEDULED QUERY waterdata_daily_summary;
DROP ROLE hydro_writers;
DROP ROLE hydro_readers;
DROP CONNECTOR IF EXISTS waterdata_postgres;
DROP RESOURCE PLAN IF EXISTS waterdata_plan;
