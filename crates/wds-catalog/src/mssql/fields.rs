//! SQL Server's objects that a form of fields makes: linked servers, the
//! Agent's operators, alerts and jobs, backup devices, server audits and
//! the audit specifications of the server and of a database. A job's form
//! edits its first step; an audit specification's actions are written one
//! after another, separated by semicolons.

use std::collections::BTreeMap;

use super::ddl;
use super::script::literal;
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

const fn check(key: &'static str, label: &'static str) -> Setting {
    Setting {
        key,
        label,
        kind: SettingKind::Check,
    }
}

const LINKED_SERVER: &[Setting] = &[
    text("product", "Product:", "SQL Server, or the product's name"),
    text("provider", "Provider:", "MSOLEDBSQL"),
    text("data_source", "Data Source:", "The server, host,port"),
    text("location", "Location:", "None"),
    text("provider_string", "Provider String:", "None"),
    text("catalog", "Catalog:", "The login's default database"),
    check("data access", "Data Access"),
    check("rpc", "RPC"),
    check("rpc out", "RPC Out"),
    check("collation compatible", "Collation Compatible"),
    text("connect timeout", "Connect Timeout:", "The server's"),
    text("query timeout", "Query Timeout:", "The server's"),
];

/// What sp_addlinkedserver sets; options change on their own.
pub const LINKED_SERVER_FIXED: &[&str] = &[
    "product",
    "provider",
    "data_source",
    "location",
    "provider_string",
    "catalog",
];

const OPERATOR: &[Setting] = &[
    check("enabled", "Enabled"),
    text("email_address", "E-mail:", "None"),
    text("pager_address", "Pager:", "None"),
];

const ALERT: &[Setting] = &[
    check("enabled", "Enabled"),
    text("message_id", "Message Number:", "None; or a severity"),
    text("severity", "Severity:", "None; or a message number"),
    text("database_name", "Database:", "Any"),
    text("event_description_keyword", "Message Contains:", "Anything"),
    text("performance_condition", "Performance Condition:", "None"),
    text("delay_between_responses", "Seconds Between Responses:", "0"),
    text("job_name", "Job to Run:", "None"),
];

const JOB: &[Setting] = &[
    check("enabled", "Enabled"),
    text("description", "Description:", "None"),
    Setting {
        key: "category_name",
        label: "Category:",
        kind: SettingKind::Choice(0),
    },
    Setting {
        key: "owner_login_name",
        label: "Owner:",
        kind: SettingKind::Choice(1),
    },
    text("database_name", "Step Database:", "master"),
    text("command", "Step Command:", "The T-SQL its first step runs"),
];

const BACKUP_DEVICE: &[Setting] = &[
    Setting {
        key: "device_type",
        label: "Device Type:",
        kind: SettingKind::Choice(0),
    },
    text("physical_name", "Path:", "A file on the server's machine"),
];

pub const BACKUP_DEVICE_FIXED: &[&str] = &["device_type", "physical_name"];

const SERVER_AUDIT: &[Setting] = &[
    Setting {
        key: "destination",
        label: "Destination:",
        kind: SettingKind::Choice(0),
    },
    text(
        "file_path",
        "File Path:",
        "A directory on the server's machine",
    ),
    text("max_size", "Maximum File Size:", "UNLIMITED; or 100 MB"),
    text("max_rollover_files", "Files Kept:", "UNLIMITED"),
    text("queue_delay", "Queue Delay (ms):", "1000"),
    Setting {
        key: "on_failure",
        label: "On Failure:",
        kind: SettingKind::Choice(1),
    },
    check("enabled", "Enabled"),
];

const AUDIT_SPECIFICATION: &[Setting] = &[
    Setting {
        key: "audit",
        label: "Audit:",
        kind: SettingKind::Choice(0),
    },
    text(
        "actions",
        "Actions:",
        "FAILED_LOGIN_GROUP; SELECT ON SCHEMA::hydro BY public",
    ),
    check("enabled", "Enabled"),
];

const DEVICE_TYPES: &str = "select v from (values ('DISK'), ('TAPE')) t(v)";
const DESTINATIONS: &str =
    "select v from (values ('FILE'), ('APPLICATION_LOG'), ('SECURITY_LOG')) t(v)";
const ON_FAILURES: &str =
    "select v from (values ('CONTINUE'), ('SHUTDOWN'), ('FAIL_OPERATION')) t(v)";
const AUDITS: &str = "select name from sys.server_audits order by name";

const BACKUP_DEVICE_VALUES: &str =
    "select type_desc, physical_name from sys.backup_devices where name = ?";

const SERVER_AUDIT_VALUES: &str = "\
select replace(a.type_desc, ' ', '_'), f.log_file_path,
  case when f.max_file_size > 0 then cast(f.max_file_size as varchar(10)) + ' MB' end,
  case when f.max_rollover_files not in (0, 2147483647)
    then cast(f.max_rollover_files as varchar(10)) end,
  cast(a.queue_delay as varchar(10)),
  case a.on_failure_desc when 'SHUTDOWN SERVER INSTANCE' then 'SHUTDOWN'
    else replace(a.on_failure_desc, ' ', '_') end,
  case when a.is_state_enabled = 1 then '1' end
from sys.server_audits a left join sys.server_file_audits f on f.audit_id = a.audit_id
where a.name = ?";

const SERVER_AUDIT_SPECIFICATION_VALUES: &str = "\
select a.name,
  (select string_agg(d.audit_action_name, '; ') within group (order by d.audit_action_name)
   from sys.server_audit_specification_details d
   where d.server_specification_id = s.server_specification_id),
  case when s.is_state_enabled = 1 then '1' end
from sys.server_audit_specifications s
left join sys.server_audits a on a.audit_guid = s.audit_guid
where s.name = ?";

/// A database audit specification: each action a group, or one action on
/// an object, schema or the database by a principal. One whose audit was
/// made again has none.
const AUDIT_SPECIFICATION_VALUES: &str = "\
select a.name,
  (select string_agg(case when d.is_group = 1 then d.audit_action_name
     else d.audit_action_name + ' ON '
       + case d.class_desc
           when 'OBJECT_OR_COLUMN' then 'OBJECT::' + quotename(object_schema_name(d.major_id))
             + '.' + quotename(object_name(d.major_id))
           when 'SCHEMA' then 'SCHEMA::' + quotename(schema_name(d.major_id))
           else 'DATABASE::' + quotename(db_name()) end
       + ' BY ' + quotename(user_name(d.audited_principal_id)) end, '; ')
     within group (order by d.audit_action_name)
   from sys.database_audit_specification_details d
   where d.database_specification_id = s.database_specification_id),
  case when s.is_state_enabled = 1 then '1' end
from sys.database_audit_specifications s
left join sys.server_audits a on a.audit_guid = s.audit_guid
where s.name = ?";

const LINKED_SERVER_VALUES: &str = "\
select product, provider, data_source, location, provider_string, catalog,
  case when is_data_access_enabled = 1 then '1' end, case when is_remote_login_enabled = 1 then '1' end,
  case when is_rpc_out_enabled = 1 then '1' end, case when is_collation_compatible = 1 then '1' end,
  nullif(cast(connect_timeout as varchar(10)), '0'), nullif(cast(query_timeout as varchar(10)), '0')
from sys.servers where name = ? and is_linked = 1";

const OPERATOR_VALUES: &str = "\
select case when enabled = 1 then '1' end, email_address, pager_address
from msdb.dbo.sysoperators where name = ?";

const ALERT_VALUES: &str = "\
select case when a.enabled = 1 then '1' end, nullif(cast(a.message_id as varchar(10)), '0'),
  nullif(cast(a.severity as varchar(10)), '0'), a.database_name, a.event_description_keyword,
  a.performance_condition, nullif(cast(a.delay_between_responses as varchar(10)), '0'), j.name
from msdb.dbo.sysalerts a left join msdb.dbo.sysjobs j on j.job_id = a.job_id where a.name = ?";

const CATEGORIES: &str = "\
select name from msdb.dbo.syscategories where category_class = 1 order by name";
const LOGINS: &str = "\
select name from sys.server_principals where type in ('S', 'U', 'G') and name not like '##%'
order by name";

const JOB_VALUES: &str = "\
select case when j.enabled = 1 then '1' end, j.description, c.name, suser_sname(j.owner_sid),
  s.database_name, s.command
from msdb.dbo.sysjobs j
left join msdb.dbo.syscategories c on c.category_id = j.category_id
left join msdb.dbo.sysjobsteps s on s.job_id = j.job_id and s.step_id = 1
where j.name = ?";

pub fn fields(folder: Folder) -> &'static [Setting] {
    match folder {
        Folder::LinkedServers => LINKED_SERVER,
        Folder::AgentOperators => OPERATOR,
        Folder::AgentAlerts => ALERT,
        Folder::Jobs => JOB,
        Folder::BackupDevices => BACKUP_DEVICE,
        Folder::ServerAudits => SERVER_AUDIT,
        Folder::ServerAuditSpecifications | Folder::AuditSpecifications => AUDIT_SPECIFICATION,
        _ => &[],
    }
}

/// Audits are made and altered outside a transaction.
pub fn autocommit(folder: Folder) -> bool {
    matches!(
        folder,
        Folder::ServerAudits | Folder::ServerAuditSpecifications | Folder::AuditSpecifications
    )
}

pub fn reads(folder: Folder, name: Option<&str>) -> Reads {
    let mut reads = Vec::new();
    match folder {
        Folder::Jobs => {
            reads.push((CATEGORIES, Vec::new()));
            reads.push((LOGINS, Vec::new()));
        }
        Folder::BackupDevices => reads.push((DEVICE_TYPES, Vec::new())),
        Folder::ServerAudits => {
            reads.push((DESTINATIONS, Vec::new()));
            reads.push((ON_FAILURES, Vec::new()));
        }
        Folder::ServerAuditSpecifications | Folder::AuditSpecifications => {
            reads.push((AUDITS, Vec::new()));
        }
        _ => {}
    }
    if let Some(name) = name {
        let values = match folder {
            Folder::BackupDevices => BACKUP_DEVICE_VALUES,
            Folder::ServerAudits => SERVER_AUDIT_VALUES,
            Folder::ServerAuditSpecifications => SERVER_AUDIT_SPECIFICATION_VALUES,
            Folder::AuditSpecifications => AUDIT_SPECIFICATION_VALUES,
            Folder::LinkedServers => LINKED_SERVER_VALUES,
            Folder::AgentOperators => OPERATOR_VALUES,
            Folder::AgentAlerts => ALERT_VALUES,
            _ => JOB_VALUES,
        };
        reads.push((values, vec![name.to_owned()]));
    }
    reads
}

fn value<'v>(values: &'v BTreeMap<String, String>, key: &str) -> &'v str {
    values.get(key).map_or("", |v| v.trim())
}

/// `@key = N'value'` for each given text field, `@key = n` for a number.
fn arguments(keys: &[&str], numbers: &[&str], values: &BTreeMap<String, String>) -> Vec<String> {
    keys.iter()
        .filter(|key| !value(values, key).is_empty())
        .map(|key| {
            let v = value(values, key);
            if numbers.contains(key) {
                format!("@{key} = {v}")
            } else {
                format!("@{key} = {}", literal(v))
            }
        })
        .collect()
}

fn flag(values: &BTreeMap<String, String>, key: &str) -> &'static str {
    if value(values, key) == "1" { "1" } else { "0" }
}

const OPTIONS: [&str; 6] = [
    "data access",
    "rpc",
    "rpc out",
    "collation compatible",
    "connect timeout",
    "query timeout",
];

fn server_option(name: &str, option: &str, value: &str) -> String {
    let value = match (option, value) {
        ("connect timeout" | "query timeout", "") => "0".to_owned(),
        ("connect timeout" | "query timeout", v) => v.to_owned(),
        (_, "1") => "true".to_owned(),
        _ => "false".to_owned(),
    };
    format!(
        "EXEC master.dbo.sp_serveroption @server = {}, @optname = {}, @optvalue = {}",
        literal(name),
        literal(option),
        literal(&value)
    )
}

/// An audit's destination as TO takes it.
fn audit_to(values: &BTreeMap<String, String>) -> String {
    match value(values, "destination") {
        "" | "FILE" => {
            let mut options = vec![format!(
                "FILEPATH = {}",
                literal(value(values, "file_path"))
            )];
            if !value(values, "max_size").is_empty() {
                options.push(format!("MAXSIZE = {}", value(values, "max_size")));
            }
            if !value(values, "max_rollover_files").is_empty() {
                options.push(format!(
                    "MAX_ROLLOVER_FILES = {}",
                    value(values, "max_rollover_files")
                ));
            }
            format!("FILE ({})", options.join(", "))
        }
        log => log.to_owned(),
    }
}

/// An audit's WITH options but its state.
fn audit_options(values: &BTreeMap<String, String>) -> Vec<String> {
    let mut options = Vec::new();
    if !value(values, "queue_delay").is_empty() {
        options.push(format!("QUEUE_DELAY = {}", value(values, "queue_delay")));
    }
    if !value(values, "on_failure").is_empty() {
        options.push(format!("ON_FAILURE = {}", value(values, "on_failure")));
    }
    options
}

fn actions(values: &BTreeMap<String, String>) -> Vec<String> {
    value(values, "actions")
        .split(';')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .collect()
}

/// SERVER or DATABASE, as the specification's folder says.
fn level(folder: Folder) -> &'static str {
    if folder == Folder::AuditSpecifications {
        "DATABASE"
    } else {
        "SERVER"
    }
}

fn state(on: bool) -> &'static str {
    if on { "ON" } else { "OFF" }
}

pub fn create(folder: Folder, name: &str, values: &BTreeMap<String, String>) -> Vec<String> {
    let named = literal(name);
    let quoted = ddl::name(name, Quote::Needed);
    match folder {
        Folder::BackupDevices => vec![format!(
            "EXEC master.dbo.sp_addumpdevice @devtype = {}, @logicalname = {named}, @physicalname = {}",
            literal(&match value(values, "device_type") {
                "" => "disk".to_owned(),
                kind => kind.to_lowercase(),
            }),
            literal(value(values, "physical_name"))
        )],
        Folder::ServerAudits => {
            let mut create = format!("CREATE SERVER AUDIT {quoted} TO {}", audit_to(values));
            let options = audit_options(values);
            if !options.is_empty() {
                create.push_str(&format!(" WITH ({})", options.join(", ")));
            }
            let mut statements = vec![create];
            if value(values, "enabled") == "1" {
                statements.push(format!("ALTER SERVER AUDIT {quoted} WITH (STATE = ON)"));
            }
            statements
        }
        Folder::ServerAuditSpecifications | Folder::AuditSpecifications => {
            let level = level(folder);
            let mut create = format!(
                "CREATE {level} AUDIT SPECIFICATION {quoted} FOR SERVER AUDIT {}",
                ddl::name(value(values, "audit"), Quote::Needed)
            );
            let added: Vec<String> = actions(values)
                .iter()
                .map(|a| format!("ADD ({a})"))
                .collect();
            if !added.is_empty() {
                create.push_str(&format!(" {}", added.join(", ")));
            }
            create.push_str(&format!(
                " WITH (STATE = {})",
                state(value(values, "enabled") == "1")
            ));
            vec![create]
        }
        Folder::LinkedServers => {
            // SQL Server's own takes no provider: its name is the server's.
            let product = match value(values, "product") {
                "" if value(values, "provider").is_empty()
                    && value(values, "data_source").is_empty() =>
                {
                    "SQL Server"
                }
                product => product,
            };
            let mut add = vec![
                format!("@server = {named}"),
                format!("@srvproduct = {}", literal(product)),
            ];
            for (key, argument) in [
                ("provider", "provider"),
                ("data_source", "datasrc"),
                ("location", "location"),
                ("provider_string", "provstr"),
                ("catalog", "catalog"),
            ] {
                if !value(values, key).is_empty() {
                    add.push(format!("@{argument} = {}", literal(value(values, key))));
                }
            }
            let mut statements = vec![format!(
                "EXEC master.dbo.sp_addlinkedserver {}",
                add.join(", ")
            )];
            statements.extend(
                OPTIONS
                    .iter()
                    .filter(|o| !value(values, o).is_empty())
                    .map(|option| server_option(name, option, value(values, option))),
            );
            statements
        }
        Folder::AgentOperators => {
            let mut add = vec![
                format!("@name = {named}"),
                format!("@enabled = {}", flag(values, "enabled")),
            ];
            add.extend(arguments(&["email_address", "pager_address"], &[], values));
            vec![format!("EXEC msdb.dbo.sp_add_operator {}", add.join(", "))]
        }
        Folder::AgentAlerts => {
            let mut add = vec![
                format!("@name = {named}"),
                format!("@enabled = {}", flag(values, "enabled")),
            ];
            add.extend(arguments(
                &[
                    "message_id",
                    "severity",
                    "database_name",
                    "event_description_keyword",
                    "performance_condition",
                    "delay_between_responses",
                    "job_name",
                ],
                &["message_id", "severity", "delay_between_responses"],
                values,
            ));
            vec![format!("EXEC msdb.dbo.sp_add_alert {}", add.join(", "))]
        }
        _ => {
            let mut add = vec![
                format!("@job_name = {named}"),
                format!("@enabled = {}", flag(values, "enabled")),
            ];
            add.extend(arguments(
                &["description", "category_name", "owner_login_name"],
                &[],
                values,
            ));
            let mut statements = vec![format!("EXEC msdb.dbo.sp_add_job {}", add.join(", "))];
            if !value(values, "command").is_empty() {
                let mut step = vec![
                    format!("@job_name = {named}"),
                    "@step_name = N'Step 1'".to_owned(),
                    "@subsystem = N'TSQL'".to_owned(),
                ];
                step.extend(arguments(&["database_name", "command"], &[], values));
                statements.push(format!("EXEC msdb.dbo.sp_add_jobstep {}", step.join(", ")));
            }
            statements.push(format!(
                "EXEC msdb.dbo.sp_add_jobserver @job_name = {named}, @server_name = N'(local)'"
            ));
            statements
        }
    }
}

pub fn alter(
    folder: Folder,
    old_name: &str,
    name: &str,
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
) -> Vec<String> {
    let changed = changed_settings(fields(folder), old, new);
    let renamed = old_name != name;
    if changed.is_empty() && !renamed {
        return Vec::new();
    }
    let named = literal(old_name);
    let quoted = ddl::name(old_name, Quote::Needed);
    let was_on = value(old, "enabled") == "1";
    let is_on = value(new, "enabled") == "1";
    let set = |key: &str, value: &str, numbers: &[&str]| {
        if value.is_empty() && !numbers.contains(&key) {
            format!("@{key} = N''")
        } else if numbers.contains(&key) || key == "enabled" {
            format!("@{key} = {}", if value.is_empty() { "0" } else { value })
        } else {
            format!("@{key} = {}", literal(value))
        }
    };
    match folder {
        // Set when made.
        Folder::BackupDevices => Vec::new(),
        Folder::ServerAudits => {
            let mut statements = Vec::new();
            let others = renamed || changed.iter().any(|(key, _)| *key != "enabled");
            if others && was_on {
                statements.push(format!("ALTER SERVER AUDIT {quoted} WITH (STATE = OFF)"));
            }
            if changed.iter().any(|(key, _)| *key != "enabled") {
                let mut alter = format!("ALTER SERVER AUDIT {quoted} TO {}", audit_to(new));
                let options = audit_options(new);
                if !options.is_empty() {
                    alter.push_str(&format!(" WITH ({})", options.join(", ")));
                }
                statements.push(alter);
            }
            let quoted = if renamed {
                let renamed = ddl::name(name, Quote::Needed);
                statements.push(format!(
                    "ALTER SERVER AUDIT {quoted} MODIFY NAME = {renamed}"
                ));
                renamed
            } else {
                quoted
            };
            if is_on && (others || !was_on) || !is_on && was_on && !others {
                statements.push(format!(
                    "ALTER SERVER AUDIT {quoted} WITH (STATE = {})",
                    state(is_on)
                ));
            }
            statements
        }
        Folder::ServerAuditSpecifications | Folder::AuditSpecifications => {
            let level = level(folder);
            let spec = format!("ALTER {level} AUDIT SPECIFICATION {quoted}");
            let (before, after) = (actions(old), actions(new));
            let mut changes: Vec<String> = Vec::new();
            if value(old, "audit") != value(new, "audit") {
                changes.push(format!(
                    "FOR SERVER AUDIT {}",
                    ddl::name(value(new, "audit"), Quote::Needed)
                ));
            }
            let mut edits: Vec<String> = after
                .iter()
                .filter(|a| !before.contains(a))
                .map(|a| format!("ADD ({a})"))
                .collect();
            edits.extend(
                before
                    .iter()
                    .filter(|a| !after.contains(a))
                    .map(|a| format!("DROP ({a})")),
            );
            if !edits.is_empty() {
                changes.push(edits.join(", "));
            }
            let mut statements = Vec::new();
            if !changes.is_empty() {
                if was_on {
                    statements.push(format!("{spec} WITH (STATE = OFF)"));
                }
                statements.push(format!("{spec} {}", changes.join(" ")));
                if is_on {
                    statements.push(format!("{spec} WITH (STATE = ON)"));
                }
            } else if was_on != is_on {
                statements.push(format!("{spec} WITH (STATE = {})", state(is_on)));
            }
            statements
        }
        Folder::LinkedServers => changed
            .iter()
            .filter(|(key, _)| OPTIONS.contains(key))
            .map(|(key, value)| server_option(old_name, key, value))
            .collect(),
        Folder::AgentOperators | Folder::AgentAlerts => {
            let numbers: &[&str] = &[
                "enabled",
                "message_id",
                "severity",
                "delay_between_responses",
            ];
            let mut update = vec![format!("@name = {named}")];
            if renamed {
                update.push(format!("@new_name = {}", literal(name)));
            }
            update.extend(changed.iter().map(|(key, value)| set(key, value, numbers)));
            let procedure = if folder == Folder::AgentOperators {
                "sp_update_operator"
            } else {
                "sp_update_alert"
            };
            vec![format!("EXEC msdb.dbo.{procedure} {}", update.join(", "))]
        }
        _ => {
            let mut statements = Vec::new();
            let mut job: Vec<String> = changed
                .iter()
                .filter(|(key, _)| !matches!(*key, "database_name" | "command"))
                .map(|(key, value)| set(key, value, &["enabled"]))
                .collect();
            if renamed {
                job.push(format!("@new_name = {}", literal(name)));
            }
            if !job.is_empty() {
                job.insert(0, format!("@job_name = {named}"));
                statements.push(format!("EXEC msdb.dbo.sp_update_job {}", job.join(", ")));
            }
            let step: Vec<String> = changed
                .iter()
                .filter(|(key, _)| matches!(*key, "database_name" | "command"))
                .map(|(key, value)| set(key, value, &[]))
                .collect();
            if !step.is_empty() {
                let job = literal(name);
                statements.push(format!(
                    "EXEC msdb.dbo.sp_update_jobstep @job_name = {job}, @step_id = 1, {}",
                    step.join(", ")
                ));
            }
            statements
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn makes_operators_and_jobs() {
        assert_eq!(
            create(
                Folder::AgentOperators,
                "dba",
                &map(&[("enabled", "1"), ("email_address", "dba@example.com")])
            ),
            [
                "EXEC msdb.dbo.sp_add_operator @name = N'dba', @enabled = 1, @email_address = N'dba@example.com'"
            ]
        );
        let job = map(&[
            ("enabled", "1"),
            ("command", "SELECT 1"),
            ("database_name", "waterdata"),
        ]);
        let changed = map(&[("command", "SELECT 2"), ("database_name", "waterdata")]);
        assert_eq!(
            alter(Folder::Jobs, "tick", "tock", &job, &changed),
            [
                "EXEC msdb.dbo.sp_update_job @job_name = N'tick', @enabled = 0, @new_name = N'tock'",
                "EXEC msdb.dbo.sp_update_jobstep @job_name = N'tock', @step_id = 1, @command = N'SELECT 2'",
            ]
        );
    }
}
