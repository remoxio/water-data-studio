//! Oracle's objects that a form of fields makes: directories, profiles
//! and the scheduler's jobs.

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
    if let Some(name) = name {
        reads.push(match folder {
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
    name: &str,
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    quote: Quote,
) -> Vec<String> {
    let changed = changed_settings(fields(folder), old, new);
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
            alter(Folder::Jobs, "HYDRO", "TICK", &job, &off, Quote::Needed),
            [
                "BEGIN\n  dbms_scheduler.set_attribute('HYDRO.TICK', 'repeat_interval', 'FREQ=DAILY');\n  dbms_scheduler.disable('HYDRO.TICK');\nEND;"
            ]
        );
    }
}
