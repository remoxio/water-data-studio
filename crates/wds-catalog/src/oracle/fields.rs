//! Oracle's objects that a form of fields makes: tablespaces and their data
//! files, directories, profiles and the scheduler's jobs.

use std::collections::BTreeMap;

use super::ddl;
use crate::accounts::{Setting, SettingKind};
use crate::forms::changed_settings;
use crate::scripts::Reads;
use crate::{Folder, Quote};

const fn text(key: &'static str, label: &'static str, placeholder: &'static str) -> Setting {
    Setting {
        key,
        label,
        kind: SettingKind::Text(placeholder),
    }
}

const TABLESPACE: &[Setting] = &[
    Setting {
        key: "contents",
        label: "Contents:",
        kind: SettingKind::Choice(0),
    },
    text("file", "Data File:", "A file on the server's machine"),
    text("size", "Size:", "100M"),
    Setting {
        key: "autoextend",
        label: "Grows as Needed",
        kind: SettingKind::Check,
    },
    text("next", "Grows By:", "The server's default"),
    text("maxsize", "Grows Up To:", "UNLIMITED"),
    Setting {
        key: "bigfile",
        label: "One Big File",
        kind: SettingKind::Check,
    },
    Setting {
        key: "logging",
        label: "Logged",
        kind: SettingKind::Check,
    },
    Setting {
        key: "status",
        label: "Status:",
        kind: SettingKind::Choice(1),
    },
];

/// What a tablespace has from when it is made.
pub const TABLESPACE_FIXED: &[&str] = &["contents", "file", "bigfile"];

const CONTENTS: &str = "\
select column_value from table(sys.odcivarchar2list('PERMANENT', 'TEMPORARY', 'UNDO'))";
const STATUSES: &str = "\
select column_value from table(sys.odcivarchar2list('ONLINE', 'OFFLINE', 'READ ONLY'))";

/// Bytes as a size: 10G, 100M, 64K, else bytes; none for 0.
macro_rules! size {
    ($bytes:literal) => {
        concat!(
            "case when nvl(",
            $bytes,
            ", 0) = 0 then null when mod(",
            $bytes,
            ", 1073741824) = 0 then ",
            $bytes,
            " / 1073741824 || 'G' ",
            "when mod(",
            $bytes,
            ", 1048576) = 0 then ",
            $bytes,
            " / 1048576 || 'M' ",
            "when mod(",
            $bytes,
            ", 1024) = 0 then ",
            $bytes,
            " / 1024 || 'K' ",
            "else to_char(",
            $bytes,
            ") end"
        )
    };
}

/// Its first data file's facts. Takes the name.
const TABLESPACE_VALUES: &str = concat!(
    "select t.contents, f.file_name, ",
    size!("f.bytes"),
    ", decode(f.autoextensible, 'YES', '1'), ",
    size!("f.increment_by * t.block_size"),
    ", ",
    size!("f.maxbytes"),
    ", decode(t.bigfile, 'YES', '1'), decode(t.logging, 'LOGGING', '1'), t.status\n",
    "from dba_tablespaces t\n",
    "left join (select tablespace_name, file_name, bytes, autoextensible, increment_by, maxbytes,\n",
    "    row_number() over (partition by tablespace_name order by file_id) n from dba_data_files\n",
    "  union all select tablespace_name, file_name, bytes, autoextensible, increment_by, maxbytes,\n",
    "    row_number() over (partition by tablespace_name order by file_id) from dba_temp_files) f\n",
    "  on f.tablespace_name = t.tablespace_name and f.n = 1\n",
    "where t.tablespace_name = ?"
);

/// A data file, named by its path: Create adds one to a tablespace.
const DATAFILE: &[Setting] = &[
    Setting {
        key: "tablespace",
        label: "Tablespace:",
        kind: SettingKind::Choice(0),
    },
    Setting {
        key: "kind",
        label: "Kind:",
        kind: SettingKind::Choice(1),
    },
    text("size", "Size:", "100M"),
    Setting {
        key: "autoextend",
        label: "Grows as Needed",
        kind: SettingKind::Check,
    },
    text("next", "Grows By:", "The server's default"),
    text("maxsize", "Grows Up To:", "UNLIMITED"),
    Setting {
        key: "status",
        label: "Status:",
        kind: SettingKind::Choice(2),
    },
];

pub const DATAFILE_FIXED: &[&str] = &["tablespace", "kind"];

const TABLESPACE_NAMES: &str = "select tablespace_name from dba_tablespaces order by 1";
const FILE_KINDS: &str =
    "select column_value from table(sys.odcivarchar2list('DATAFILE', 'TEMPFILE'))";
const FILE_STATUSES: &str =
    "select column_value from table(sys.odcivarchar2list('ONLINE', 'OFFLINE'))";

const DATAFILE_VALUES: &str = concat!(
    "select tablespace_name, kind, ",
    size!("bytes"),
    ", decode(autoextensible, 'YES', '1'), ",
    size!("increment_by * block_size"),
    ", ",
    size!("maxbytes"),
    ", decode(status, 'SYSTEM', 'ONLINE', status)\n",
    "from (select f.tablespace_name, 'DATAFILE' kind, f.bytes, f.autoextensible, f.increment_by,\n",
    "    t.block_size, f.maxbytes, f.online_status status from dba_data_files f\n",
    "    join dba_tablespaces t on t.tablespace_name = f.tablespace_name where f.file_name = ?\n",
    "  union all select f.tablespace_name, 'TEMPFILE', f.bytes, f.autoextensible, f.increment_by,\n",
    "    t.block_size, f.maxbytes, f.status from dba_temp_files f\n",
    "    join dba_tablespaces t on t.tablespace_name = f.tablespace_name where f.file_name = ?)"
);

const DIRECTORY: &[Setting] = &[text("path", "Path:", "A directory on the server's machine")];

/// Each limit by its name in CREATE PROFILE; empty is DEFAULT.
const PROFILE: &[Setting] = &[
    text("SESSIONS_PER_USER", "Sessions per User:", "Default"),
    text("CPU_PER_SESSION", "CPU per Session:", "Default"),
    text("CPU_PER_CALL", "CPU per Call:", "Default"),
    text("CONNECT_TIME", "Connect Time:", "Default"),
    text("IDLE_TIME", "Idle Time:", "Default"),
    text(
        "LOGICAL_READS_PER_SESSION",
        "Logical Reads per Session:",
        "Default",
    ),
    text(
        "LOGICAL_READS_PER_CALL",
        "Logical Reads per Call:",
        "Default",
    ),
    text("PRIVATE_SGA", "Private SGA:", "Default"),
    text("COMPOSITE_LIMIT", "Composite Limit:", "Default"),
    text("FAILED_LOGIN_ATTEMPTS", "Failed Login Attempts:", "Default"),
    text("PASSWORD_LIFE_TIME", "Password Life Time:", "Default"),
    text("PASSWORD_REUSE_TIME", "Password Reuse Time:", "Default"),
    text("PASSWORD_REUSE_MAX", "Password Reuse Max:", "Default"),
    text("PASSWORD_LOCK_TIME", "Password Lock Time:", "Default"),
    text("PASSWORD_GRACE_TIME", "Password Grace Time:", "Default"),
    text(
        "PASSWORD_VERIFY_FUNCTION",
        "Password Verify Function:",
        "Default",
    ),
];

const JOB: &[Setting] = &[
    Setting {
        key: "job_type",
        label: "Job Type:",
        kind: SettingKind::Choice(0),
    },
    text(
        "job_action",
        "Action:",
        "A PL/SQL block, a procedure's name, or a program",
    ),
    text(
        "start_date",
        "Start Date:",
        "Now; YYYY-MM-DD HH24:MI:SS and a time zone",
    ),
    text(
        "repeat_interval",
        "Repeat Interval:",
        "Runs once; FREQ=DAILY;BYHOUR=2",
    ),
    text("end_date", "End Date:", "Never"),
    Setting {
        key: "enabled",
        label: "Enabled",
        kind: SettingKind::Check,
    },
    text("comments", "Comments:", "None"),
];

const DIRECTORY_VALUES: &str =
    "select directory_path from all_directories where directory_name = ?";

const PROFILE_VALUES: &str = "\
select max(decode(resource_name, 'SESSIONS_PER_USER', lim)),
  max(decode(resource_name, 'CPU_PER_SESSION', lim)),
  max(decode(resource_name, 'CPU_PER_CALL', lim)),
  max(decode(resource_name, 'CONNECT_TIME', lim)),
  max(decode(resource_name, 'IDLE_TIME', lim)),
  max(decode(resource_name, 'LOGICAL_READS_PER_SESSION', lim)),
  max(decode(resource_name, 'LOGICAL_READS_PER_CALL', lim)),
  max(decode(resource_name, 'PRIVATE_SGA', lim)),
  max(decode(resource_name, 'COMPOSITE_LIMIT', lim)),
  max(decode(resource_name, 'FAILED_LOGIN_ATTEMPTS', lim)),
  max(decode(resource_name, 'PASSWORD_LIFE_TIME', lim)),
  max(decode(resource_name, 'PASSWORD_REUSE_TIME', lim)),
  max(decode(resource_name, 'PASSWORD_REUSE_MAX', lim)),
  max(decode(resource_name, 'PASSWORD_LOCK_TIME', lim)),
  max(decode(resource_name, 'PASSWORD_GRACE_TIME', lim)),
  max(decode(resource_name, 'PASSWORD_VERIFY_FUNCTION', lim))
from (select resource_name, decode(limit, 'DEFAULT', null, limit) lim
      from dba_profiles where profile = ?)";

const JOB_TYPES: &str = "\
select column_value from table(sys.odcivarchar2list('PLSQL_BLOCK', 'STORED_PROCEDURE',
  'EXECUTABLE', 'CHAIN', 'EXTERNAL_SCRIPT', 'SQL_SCRIPT', 'BACKUP_SCRIPT'))";

/// The time zone keeps its region or offset.
const DATE_FORMAT: &str = "YYYY-MM-DD HH24:MI:SS TZR";

const JOB_VALUES: &str = "\
select job_type, job_action, to_char(start_date, 'YYYY-MM-DD HH24:MI:SS TZR'), repeat_interval,
  to_char(end_date, 'YYYY-MM-DD HH24:MI:SS TZR'), decode(enabled, 'TRUE', '1'), comments
from all_scheduler_jobs where owner = ? and job_name = ?";

pub fn fields(folder: Folder) -> &'static [Setting] {
    match folder {
        Folder::Tablespaces => TABLESPACE,
        Folder::Datafiles => DATAFILE,
        Folder::Directories => DIRECTORY,
        Folder::Profiles => PROFILE,
        Folder::Jobs => JOB,
        _ => &[],
    }
}

pub fn reads(folder: Folder, schema: &str, name: Option<&str>) -> Reads {
    let mut reads = Vec::new();
    if folder == Folder::Jobs {
        reads.push((JOB_TYPES, Vec::new()));
    }
    if folder == Folder::Tablespaces {
        reads.push((CONTENTS, Vec::new()));
        reads.push((STATUSES, Vec::new()));
    }
    if folder == Folder::Datafiles {
        reads.push((TABLESPACE_NAMES, Vec::new()));
        reads.push((FILE_KINDS, Vec::new()));
        reads.push((FILE_STATUSES, Vec::new()));
    }
    if let Some(name) = name {
        reads.push(match folder {
            Folder::Tablespaces => (TABLESPACE_VALUES, vec![name.to_owned()]),
            Folder::Datafiles => (DATAFILE_VALUES, vec![name.to_owned(), name.to_owned()]),
            Folder::Directories => (DIRECTORY_VALUES, vec![name.to_owned()]),
            Folder::Profiles => (PROFILE_VALUES, vec![name.to_owned()]),
            _ => (JOB_VALUES, vec![schema.to_owned(), name.to_owned()]),
        });
    }
    reads
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn value<'v>(values: &'v BTreeMap<String, String>, key: &str) -> &'v str {
    values.get(key).map_or("", |v| v.trim())
}

/// A job's date, or NULL.
fn date(text: &str) -> String {
    if text.is_empty() {
        "NULL".into()
    } else {
        format!("TO_TIMESTAMP_TZ({}, '{DATE_FORMAT}')", literal(text))
    }
}

/// A job's name, as the scheduler takes it.
fn job(schema: &str, name: &str, quote: Quote) -> String {
    literal(&ddl::qualified(schema, name, quote))
}

pub fn create(
    folder: Folder,
    schema: &str,
    name: &str,
    values: &BTreeMap<String, String>,
    quote: Quote,
) -> Vec<String> {
    let named = ddl::name(name, quote);
    match folder {
        Folder::Tablespaces => create_tablespace(&named, values),
        Folder::Datafiles => {
            let tablespace = ddl::name(value(values, "tablespace"), quote);
            let kind = match value(values, "kind") {
                "" => "DATAFILE",
                kind => kind,
            };
            let size = match value(values, "size") {
                "" => "100M",
                size => size,
            };
            vec![format!(
                "ALTER TABLESPACE {tablespace} ADD {kind} {} SIZE {size} {}",
                literal(name),
                autoextend(values)
            )]
        }
        Folder::Directories => vec![format!(
            "CREATE DIRECTORY {named} AS {}",
            literal(value(values, "path"))
        )],
        Folder::Profiles => {
            let limits: Vec<String> = PROFILE
                .iter()
                .filter(|s| !value(values, s.key).is_empty())
                .map(|s| format!("{} {}", s.key, value(values, s.key)))
                .collect();
            let limits = if limits.is_empty() {
                "SESSIONS_PER_USER DEFAULT".to_owned()
            } else {
                limits.join("\n  ")
            };
            vec![format!("CREATE PROFILE {named} LIMIT\n  {limits}")]
        }
        _ => {
            let job_type = match value(values, "job_type") {
                "" => "PLSQL_BLOCK",
                job_type => job_type,
            };
            let mut arguments = vec![
                format!("job_name => {}", job(schema, name, quote)),
                format!("job_type => {}", literal(job_type)),
                format!("job_action => {}", literal(value(values, "job_action"))),
                format!("start_date => {}", date(value(values, "start_date"))),
            ];
            if !value(values, "repeat_interval").is_empty() {
                arguments.push(format!(
                    "repeat_interval => {}",
                    literal(value(values, "repeat_interval"))
                ));
            }
            arguments.push(format!("end_date => {}", date(value(values, "end_date"))));
            arguments.push(format!(
                "enabled => {}",
                if value(values, "enabled") == "1" {
                    "TRUE"
                } else {
                    "FALSE"
                }
            ));
            if !value(values, "comments").is_empty() {
                arguments.push(format!(
                    "comments => {}",
                    literal(value(values, "comments"))
                ));
            }
            vec![format!(
                "BEGIN\n  dbms_scheduler.create_job(\n    {}\n  );\nEND;",
                arguments.join(",\n    ")
            )]
        }
    }
}

pub fn alter(
    folder: Folder,
    schema: &str,
    old_name: &str,
    name: &str,
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    quote: Quote,
) -> Vec<String> {
    let changed = changed_settings(fields(folder), old, new);
    if folder == Folder::Tablespaces {
        return alter_tablespace(old_name, name, old, new, quote);
    }
    if folder == Folder::Datafiles {
        return alter_datafile(old_name, old, new);
    }
    if changed.is_empty() {
        return Vec::new();
    }
    let named = ddl::name(name, quote);
    match folder {
        Folder::Directories => vec![format!(
            "CREATE OR REPLACE DIRECTORY {named} AS {}",
            literal(value(new, "path"))
        )],
        Folder::Profiles => {
            let limits: Vec<String> = changed
                .iter()
                .map(|(key, value)| {
                    let value = if value.is_empty() { "DEFAULT" } else { value };
                    format!("{key} {value}")
                })
                .collect();
            vec![format!(
                "ALTER PROFILE {named} LIMIT\n  {}",
                limits.join("\n  ")
            )]
        }
        _ => {
            let job = job(schema, name, quote);
            let calls: Vec<String> = changed
                .iter()
                .map(|(key, value)| match *key {
                    "enabled" if *value == "1" => format!("dbms_scheduler.enable({job});"),
                    "enabled" => format!("dbms_scheduler.disable({job});"),
                    _ if value.is_empty() && *key != "job_action" => {
                        format!(
                            "dbms_scheduler.set_attribute_null({job}, {});",
                            literal(key)
                        )
                    }
                    "start_date" | "end_date" => format!(
                        "dbms_scheduler.set_attribute({job}, {}, {});",
                        literal(key),
                        date(value)
                    ),
                    _ => format!(
                        "dbms_scheduler.set_attribute({job}, {}, {});",
                        literal(key),
                        literal(value)
                    ),
                })
                .collect();
            vec![format!("BEGIN\n  {}\nEND;", calls.join("\n  "))]
        }
    }
}

/// DATAFILE or TEMPFILE, as the contents take.
fn file_kind(values: &BTreeMap<String, String>) -> &'static str {
    if value(values, "contents") == "TEMPORARY" {
        "TEMPFILE"
    } else {
        "DATAFILE"
    }
}

/// AUTOEXTEND ON NEXT … MAXSIZE …, or OFF.
fn autoextend(values: &BTreeMap<String, String>) -> String {
    if value(values, "autoextend") != "1" {
        return "AUTOEXTEND OFF".into();
    }
    let mut clause = "AUTOEXTEND ON".to_owned();
    if !value(values, "next").is_empty() {
        clause.push_str(&format!(" NEXT {}", value(values, "next")));
    }
    clause.push_str(&format!(
        " MAXSIZE {}",
        match value(values, "maxsize") {
            "" => "UNLIMITED",
            max => max,
        }
    ));
    clause
}

/// What turns a tablespace's status from `old` into `new`.
fn status_changes(old: &str, new: &str) -> Vec<&'static str> {
    match (old, new) {
        (_, "") => vec![],
        (old, new) if old == new => vec![],
        ("READ ONLY", "ONLINE") => vec!["READ WRITE"],
        ("OFFLINE", "READ ONLY") => vec!["ONLINE", "READ ONLY"],
        (_, "READ ONLY") => vec!["READ ONLY"],
        (_, "OFFLINE") => vec!["OFFLINE"],
        _ => vec!["ONLINE"],
    }
}

fn create_tablespace(named: &str, values: &BTreeMap<String, String>) -> Vec<String> {
    let contents = value(values, "contents");
    // Said either way: servers differ in which they make.
    let mut create = String::from("CREATE ");
    create.push_str(if value(values, "bigfile") == "1" {
        "BIGFILE "
    } else {
        "SMALLFILE "
    });
    if matches!(contents, "TEMPORARY" | "UNDO") {
        create.push_str(&format!("{contents} "));
    }
    create.push_str(&format!("TABLESPACE {named}\n  {} ", file_kind(values)));
    if !value(values, "file").is_empty() {
        create.push_str(&format!("{} ", literal(value(values, "file"))));
    }
    let size = match value(values, "size") {
        "" => "100M",
        size => size,
    };
    create.push_str(&format!("SIZE {size} {}", autoextend(values)));
    if contents.is_empty() || contents == "PERMANENT" {
        create.push_str(if value(values, "logging") == "1" {
            "\n  LOGGING"
        } else {
            "\n  NOLOGGING"
        });
    }
    let mut statements = vec![create];
    for change in status_changes("ONLINE", value(values, "status")) {
        statements.push(format!("ALTER TABLESPACE {named} {change}"));
    }
    statements
}

/// Drops a data or temp file from its tablespace, which Oracle allows
/// when the file is empty and not the tablespace's first.
pub fn drop_datafile(path: &str) -> String {
    let path = literal(path);
    format!(
        "BEGIN
  FOR f IN (SELECT tablespace_name, 'DATAFILE' kind FROM dba_data_files WHERE file_name = {path}
            UNION ALL
            SELECT tablespace_name, 'TEMPFILE' FROM dba_temp_files WHERE file_name = {path}) LOOP
    EXECUTE IMMEDIATE 'ALTER TABLESPACE \"' || f.tablespace_name || '\" DROP ' || f.kind || ' ' || q'[{}]';
  END LOOP;
END;",
        path.replace("]'", "] '")
    )
}

fn alter_datafile(
    path: &str,
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
) -> Vec<String> {
    let kind = match value(old, "kind") {
        "" => "DATAFILE",
        kind => kind,
    };
    let file = format!("ALTER DATABASE {kind} {}", literal(path));
    let changed = |key: &str| value(old, key) != value(new, key);
    let mut statements = Vec::new();
    if changed("size") && !value(new, "size").is_empty() {
        statements.push(format!("{file} RESIZE {}", value(new, "size")));
    }
    if changed("autoextend") || changed("next") || changed("maxsize") {
        statements.push(format!("{file} {}", autoextend(new)));
    }
    if changed("status") && !value(new, "status").is_empty() {
        statements.push(format!("{file} {}", value(new, "status")));
    }
    statements
}

fn alter_tablespace(
    old_name: &str,
    name: &str,
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    quote: Quote,
) -> Vec<String> {
    let mut named = ddl::name(old_name, quote);
    let mut statements = Vec::new();
    if old_name != name {
        let renamed = ddl::name(name, quote);
        statements.push(format!("ALTER TABLESPACE {named} RENAME TO {renamed}"));
        named = renamed;
    }
    let changed = |key: &str| value(old, key) != value(new, key);
    let file = format!(
        "ALTER DATABASE {} {}",
        file_kind(old),
        literal(value(old, "file"))
    );
    if changed("size") && !value(new, "size").is_empty() {
        statements.push(format!("{file} RESIZE {}", value(new, "size")));
    }
    if changed("autoextend") || changed("next") || changed("maxsize") {
        statements.push(format!("{file} {}", autoextend(new)));
    }
    if changed("logging") && value(old, "contents") == "PERMANENT" {
        let logging = if value(new, "logging") == "1" {
            "LOGGING"
        } else {
            "NOLOGGING"
        };
        statements.push(format!("ALTER TABLESPACE {named} {logging}"));
    }
    for change in status_changes(value(old, "status"), value(new, "status")) {
        statements.push(format!("ALTER TABLESPACE {named} {change}"));
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_profiles_and_jobs() {
        let values: BTreeMap<String, String> = [
            ("SESSIONS_PER_USER".to_owned(), "3".to_owned()),
            ("IDLE_TIME".to_owned(), "30".to_owned()),
        ]
        .into();
        assert_eq!(
            create(Folder::Profiles, "", "GAUGE", &values, Quote::Needed),
            ["CREATE PROFILE GAUGE LIMIT\n  SESSIONS_PER_USER 3\n  IDLE_TIME 30"]
        );
        let mut changed = values.clone();
        changed.remove("IDLE_TIME");
        assert_eq!(
            alter(
                Folder::Profiles,
                "",
                "GAUGE",
                "GAUGE",
                &values,
                &changed,
                Quote::Needed
            ),
            ["ALTER PROFILE GAUGE LIMIT\n  IDLE_TIME DEFAULT"]
        );
        let job: BTreeMap<String, String> = [
            ("job_action".to_owned(), "BEGIN NULL; END;".to_owned()),
            ("enabled".to_owned(), "1".to_owned()),
        ]
        .into();
        let mut off = job.clone();
        off.remove("enabled");
        off.insert("repeat_interval".into(), "FREQ=DAILY".into());
        assert_eq!(
            alter(
                Folder::Jobs,
                "HYDRO",
                "TICK",
                "TICK",
                &job,
                &off,
                Quote::Needed
            ),
            [
                "BEGIN\n  dbms_scheduler.set_attribute('HYDRO.TICK', 'repeat_interval', 'FREQ=DAILY');\n  dbms_scheduler.disable('HYDRO.TICK');\nEND;"
            ]
        );
    }

    #[test]
    fn makes_and_alters_tablespaces() {
        let values: BTreeMap<String, String> = [
            ("contents".to_owned(), "PERMANENT".to_owned()),
            ("file".to_owned(), "/u01/gauge01.dbf".to_owned()),
            ("size".to_owned(), "64M".to_owned()),
            ("autoextend".to_owned(), "1".to_owned()),
            ("logging".to_owned(), "1".to_owned()),
            ("status".to_owned(), "ONLINE".to_owned()),
        ]
        .into();
        assert_eq!(
            create(Folder::Tablespaces, "", "GAUGE", &values, Quote::Needed),
            [
                "CREATE SMALLFILE TABLESPACE GAUGE\n  DATAFILE '/u01/gauge01.dbf' SIZE 64M AUTOEXTEND ON MAXSIZE UNLIMITED\n  LOGGING"
            ]
        );
        let mut changed = values.clone();
        changed.insert("size".into(), "128M".into());
        changed.insert("status".into(), "READ ONLY".into());
        assert_eq!(
            alter(
                Folder::Tablespaces,
                "",
                "GAUGE",
                "GAUGES",
                &values,
                &changed,
                Quote::Needed
            ),
            [
                "ALTER TABLESPACE GAUGE RENAME TO GAUGES",
                "ALTER DATABASE DATAFILE '/u01/gauge01.dbf' RESIZE 128M",
                "ALTER TABLESPACE GAUGES READ ONLY",
            ]
        );
    }
}
