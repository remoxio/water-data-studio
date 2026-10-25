//! Oracle's schema tasks: Data Pump exports a schema to a file in one of
//! the server's directories, and imports it into the same schema or
//! another, as jobs running on the server.

use super::Oracle;
use crate::admin::{Admin, Existing, Export, Files, Import, Job, Tasks, literal};

const EXISTS: &str = "select 1 from all_users where username = ?";

const DIRECTORIES: &str = "\
select directory_name, directory_path from all_directories
order by case directory_name when 'DATA_PUMP_DIR' then 0 else 1 end, directory_name";

const FILE_SIZE: &str = "\
select case dbms_lob.fileexists(f) when 1 then dbms_lob.getlength(f) end
from (select bfilename(?, ?) f from dual)";

const FILE_TEXT: &str = "select to_clob(bfilename(?, ?)) from dual";

const JOB_STATE: &str = "select state from user_datapump_jobs where job_name = ?";

/// Imports only the file's master table, reads the schemas its objects
/// are in, and drops it.
const FILE_SCHEMAS: &str = "\
WITH FUNCTION schemas(dir_name VARCHAR2, file_name VARCHAR2) RETURN VARCHAR2 IS
  PRAGMA AUTONOMOUS_TRANSACTION;
  job VARCHAR2(30) := 'WDS_PEEK_' || TO_CHAR(SYSTIMESTAMP, 'YYMMDDHH24MISSFF3');
  h NUMBER;
  state VARCHAR2(30);
  found VARCHAR2(4000);
BEGIN
  h := DBMS_DATAPUMP.OPEN('IMPORT', 'FULL', job_name => job);
  DBMS_DATAPUMP.ADD_FILE(h, file_name, dir_name);
  DBMS_DATAPUMP.SET_PARAMETER(h, 'MASTER_ONLY', 1);
  DBMS_DATAPUMP.START_JOB(h);
  DBMS_DATAPUMP.WAIT_FOR_JOB(h, state);
  EXECUTE IMMEDIATE 'SELECT LISTAGG(object_schema, '','') WITHIN GROUP (ORDER BY object_schema) '
    || 'FROM (SELECT DISTINCT object_schema FROM \"' || job || '\" WHERE object_type IS NOT NULL)'
    INTO found;
  EXECUTE IMMEDIATE 'DROP TABLE \"' || job || '\" PURGE';
  RETURN found;
EXCEPTION
  WHEN OTHERS THEN
    BEGIN DBMS_DATAPUMP.STOP_JOB(h, 1, 0); EXCEPTION WHEN OTHERS THEN NULL; END;
    BEGIN EXECUTE IMMEDIATE 'DROP TABLE \"' || job || '\" PURGE'; EXCEPTION WHEN OTHERS THEN NULL; END;
    RAISE;
END;
SELECT schemas(?, ?) FROM dual";

/// Starts a Data Pump job doing `steps` on handle `h`, leaving it running;
/// one that fails to start is dropped, saying why.
fn start(operation: &str, name: &str, steps: &[String]) -> String {
    let steps: String = steps.iter().map(|step| format!("  {step}\n")).collect();
    format!(
        "DECLARE
  h NUMBER;
  state VARCHAR2(30);
  status ku$_Status;
  said VARCHAR2(4000);
BEGIN
  h := DBMS_DATAPUMP.OPEN('{operation}', 'SCHEMA', job_name => {});
{steps}  DBMS_DATAPUMP.START_JOB(h);
  DBMS_DATAPUMP.DETACH(h);
EXCEPTION
  WHEN OTHERS THEN
    said := SQLERRM;
    IF h IS NOT NULL THEN
      BEGIN
        DBMS_DATAPUMP.GET_STATUS(h, DBMS_DATAPUMP.KU$_STATUS_JOB_ERROR, 0, state, status);
        IF status.error IS NOT NULL THEN
          FOR i IN 1 .. status.error.COUNT LOOP
            said := SUBSTR(said || CHR(10) || status.error(i).LogText, 1, 4000);
          END LOOP;
        END IF;
      EXCEPTION
        WHEN OTHERS THEN NULL;
      END;
      BEGIN
        DBMS_DATAPUMP.STOP_JOB(h, 1, 0);
      EXCEPTION
        WHEN OTHERS THEN NULL;
      END;
    END IF;
    RAISE_APPLICATION_ERROR(-20000, SUBSTR(said, 1, 2000));
END;",
        literal(name)
    )
}

/// Waits for a job to end; one that ended already is not there.
fn wait(name: &str) -> String {
    format!(
        "DECLARE
  h NUMBER;
  state VARCHAR2(30);
  gone EXCEPTION;
  PRAGMA EXCEPTION_INIT(gone, -31626);
BEGIN
  h := DBMS_DATAPUMP.ATTACH({}, USER);
  DBMS_DATAPUMP.WAIT_FOR_JOB(h, state);
  IF state <> 'COMPLETED' THEN
    RAISE_APPLICATION_ERROR(-20000, 'The job ended ' || state || '.');
  END IF;
EXCEPTION
  WHEN gone THEN NULL;
END;",
        literal(name)
    )
}

/// The dump file, written over with `reuse`, and the log.
fn files(directory: &str, file: &str, log: &str, reuse: bool) -> Vec<String> {
    let directory = literal(directory);
    let reuse = if reuse { ", reusefile => 1" } else { "" };
    vec![
        format!(
            "DBMS_DATAPUMP.ADD_FILE(h, {}, {directory}{reuse});",
            literal(file)
        ),
        format!(
            "DBMS_DATAPUMP.ADD_FILE(h, {}, {directory}, filetype => DBMS_DATAPUMP.KU$_FILE_TYPE_LOG_FILE, reusefile => 1);",
            literal(log)
        ),
    ]
}

fn only(schema: &str) -> String {
    format!(
        "DBMS_DATAPUMP.METADATA_FILTER(h, 'SCHEMA_EXPR', {});",
        literal(&format!("IN ({})", literal(schema)))
    )
}

impl Admin for Oracle {
    fn tasks(&self) -> Tasks {
        Tasks {
            backup: true,
            restore: true,
            ..Tasks::default()
        }
    }

    fn backup_files(&self) -> Files {
        Files::Server
    }

    fn exports(&self) -> bool {
        true
    }

    fn exists(&self) -> &'static str {
        EXISTS
    }

    fn directories(&self) -> &'static str {
        DIRECTORIES
    }

    fn file_size(&self) -> &'static str {
        FILE_SIZE
    }

    fn file_text(&self) -> &'static str {
        FILE_TEXT
    }

    fn file_schemas(&self) -> &'static str {
        FILE_SCHEMAS
    }

    fn export(&self, export: &Export) -> Option<Job> {
        // Back Up asks before writing over a file.
        let mut steps = files(&export.directory, &export.file, &export.log, true);
        steps.push(only(&export.schema));
        if export.consistent {
            steps.push("DBMS_DATAPUMP.SET_PARAMETER(h, 'FLASHBACK_TIME', 'SYSTIMESTAMP');".into());
        }
        if export.definitions_only {
            steps.push("DBMS_DATAPUMP.DATA_FILTER(h, 'INCLUDE_ROWS', 0);".into());
        }
        Some(Job {
            start: start("EXPORT", &export.job, &steps),
            wait: wait(&export.job),
        })
    }

    fn import(&self, import: &Import) -> Option<Job> {
        let mut steps = files(&import.directory, &import.file, &import.log, false);
        steps.push(only(&import.from));
        // Object types keep their identifiers unless told; a copy in the
        // same database needs new ones.
        if import.into != import.from {
            steps.push(format!(
                "DBMS_DATAPUMP.METADATA_REMAP(h, 'REMAP_SCHEMA', {}, {});",
                literal(&import.from),
                literal(&import.into)
            ));
            steps.push("DBMS_DATAPUMP.METADATA_TRANSFORM(h, 'OID', 0);".into());
        }
        let existing = match import.existing {
            Existing::Replace => "REPLACE",
            Existing::Truncate => "TRUNCATE",
            Existing::Append => "APPEND",
            Existing::Skip => "SKIP",
        };
        steps.push(format!(
            "DBMS_DATAPUMP.SET_PARAMETER(h, 'TABLE_EXISTS_ACTION', '{existing}');"
        ));
        Some(Job {
            start: start("IMPORT", &import.job, &steps),
            wait: wait(&import.job),
        })
    }

    fn job_state(&self) -> &'static str {
        JOB_STATE
    }

    fn stop_job(&self, job: &str) -> String {
        format!(
            "DECLARE
  h NUMBER;
  gone EXCEPTION;
  PRAGMA EXCEPTION_INIT(gone, -31626);
BEGIN
  h := DBMS_DATAPUMP.ATTACH({}, USER);
  DBMS_DATAPUMP.STOP_JOB(h, 1, 0);
EXCEPTION
  WHEN gone THEN NULL;
END;",
            literal(job)
        )
    }

    fn log_problems(&self, log: &str) -> Vec<String> {
        log.lines()
            .map(str::trim)
            .filter(|line| line.starts_with("ORA-"))
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::admin::{Admin, Existing, Export, Import};
    use crate::oracle::Oracle;

    #[test]
    fn export_and_import_jobs() {
        let export = Oracle.export(&Export {
            job: "WDS_EXPORT_1".into(),
            schema: "HYDRO".into(),
            directory: "DATA_PUMP_DIR".into(),
            file: "hydro's.dmp".into(),
            log: "hydro's.log".into(),
            definitions_only: true,
            consistent: true,
        });
        let export = export.expect("Oracle exports").start;
        assert!(
            export.contains("DBMS_DATAPUMP.OPEN('EXPORT', 'SCHEMA', job_name => 'WDS_EXPORT_1');")
        );
        assert!(export.contains(
            "DBMS_DATAPUMP.ADD_FILE(h, 'hydro''s.dmp', 'DATA_PUMP_DIR', reusefile => 1);"
        ));
        assert!(
            export.contains("DBMS_DATAPUMP.METADATA_FILTER(h, 'SCHEMA_EXPR', 'IN (''HYDRO'')');")
        );
        assert!(export.contains("'FLASHBACK_TIME', 'SYSTIMESTAMP'"));
        assert!(export.contains("DATA_FILTER(h, 'INCLUDE_ROWS', 0)"));

        let import = |into: &str| Import {
            job: "WDS_IMPORT_1".into(),
            directory: "DATA_PUMP_DIR".into(),
            file: "hydro.dmp".into(),
            log: "hydro_restore.log".into(),
            from: "HYDRO".into(),
            into: into.into(),
            existing: Existing::Truncate,
        };
        let copy = Oracle
            .import(&import("HYDRO_COPY"))
            .expect("Oracle imports");
        assert!(
            copy.wait
                .contains("DBMS_DATAPUMP.ATTACH('WDS_IMPORT_1', USER);")
        );
        let copy = copy.start;
        assert!(copy.contains("DBMS_DATAPUMP.ADD_FILE(h, 'hydro.dmp', 'DATA_PUMP_DIR');"));
        assert!(copy.contains("METADATA_REMAP(h, 'REMAP_SCHEMA', 'HYDRO', 'HYDRO_COPY')"));
        assert!(copy.contains("METADATA_TRANSFORM(h, 'OID', 0)"));
        assert!(copy.contains("'TABLE_EXISTS_ACTION', 'TRUNCATE'"));
        let same = Oracle
            .import(&import("HYDRO"))
            .expect("Oracle imports")
            .start;
        assert!(!same.contains("REMAP_SCHEMA") && !same.contains("'OID'"));

        let log = "Starting \"SYSTEM\".\"WDS_EXPORT_1\":\n\
                   . . exported \"HYDRO\".\"RIVERS\"  6 KB  12 rows\n\
                   ORA-31693: Table data object \"HYDRO\".\"ALERT_LEVELS\" failed to load/unload\n\
                   ORA-30657: operation not supported on external organized table\n\
                   Job \"SYSTEM\".\"WDS_EXPORT_1\" completed with 1 error(s)";
        assert_eq!(Oracle.log_problems(log).len(), 2);
    }
}
