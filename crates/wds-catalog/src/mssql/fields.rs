//! SQL Server's server objects that a form of fields makes: linked servers
//! and the Agent's operators, alerts and jobs, through the system
//! procedures. A job's form edits its first step.

use std::collections::BTreeMap;

use super::script::literal;
use crate::Folder;
use crate::accounts::{Setting, SettingKind};
use crate::forms::changed_settings;
use crate::scripts::Reads;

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
        _ => &[],
    }
}

pub fn reads(folder: Folder, name: Option<&str>) -> Reads {
    let mut reads = Vec::new();
    if folder == Folder::Jobs {
        reads.push((CATEGORIES, Vec::new()));
        reads.push((LOGINS, Vec::new()));
    }
    if let Some(name) = name {
        let values = match folder {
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

pub fn create(folder: Folder, name: &str, values: &BTreeMap<String, String>) -> Vec<String> {
    let named = literal(name);
    match folder {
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
