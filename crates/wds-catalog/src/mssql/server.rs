//! The server's own objects of SQL Server, under itself, Management and
//! Security: what their menus run on them, and their CREATE and DROP.
//! Job steps, alerts and linked servers are written as the system
//! procedures that make them take them.

use super::ddl::name;
use super::script::literal;
use crate::scripts::{Command, Reads, Verb};
use crate::tree::text;
use crate::{Folder, Quote, Row};

const DROP: Command = Command::confirmed("Drop");
const ENABLE: Command = Command::run("Enable");
const DISABLE: Command = Command::run("Disable");
const START_JOB: Command = Command::run("Start Job");
const STOP_JOB: Command = Command::run("Stop Job");
const HISTORY: Command = Command::show("View Job History");
const VIEW_LOG: Command = Command::show("View Log");

pub fn commands(folder: Folder) -> &'static [Command] {
    match folder {
        Folder::Jobs => &[START_JOB, STOP_JOB, ENABLE, DISABLE, HISTORY, DROP],
        Folder::ServerTriggers
        | Folder::ServerAudits
        | Folder::ServerAuditSpecifications
        | Folder::AgentAlerts
        | Folder::AgentOperators => &[ENABLE, DISABLE, DROP],
        Folder::LinkedServers
        | Folder::RemoteServers
        | Folder::BackupDevices
        | Folder::Snapshots => &[DROP],
        Folder::ServerLogs | Folder::AgentLogs => &[VIEW_LOG],
        _ => &[],
    }
}

/// `command` on the object `name` of `folder`; `table` is a log's number.
pub fn command(folder: Folder, name: &str, table: &str, command: &Command, quote: Quote) -> String {
    let enabled = if *command == ENABLE { "1" } else { "0" };
    let state = if *command == ENABLE { "ON" } else { "OFF" };
    match (folder, command.label) {
        (_, "Drop") => drop(folder, name, quote),
        (Folder::Jobs, "Start Job") => {
            format!("EXEC msdb.dbo.sp_start_job @job_name = {}", literal(name))
        }
        (Folder::Jobs, "Stop Job") => {
            format!("EXEC msdb.dbo.sp_stop_job @job_name = {}", literal(name))
        }
        (Folder::Jobs, "View Job History") => format!(
            "SELECT h.run_date, h.run_time, h.step_id, h.step_name, h.run_status, h.run_duration, h.message\n\
             FROM msdb.dbo.sysjobhistory h\n\
             JOIN msdb.dbo.sysjobs j ON j.job_id = h.job_id\n\
             WHERE j.name = {}\n\
             ORDER BY h.instance_id DESC",
            literal(name)
        ),
        (Folder::Jobs, _) => format!(
            "EXEC msdb.dbo.sp_update_job @job_name = {}, @enabled = {enabled}",
            literal(name)
        ),
        (Folder::ServerTriggers, label) => format!(
            "{} TRIGGER {} ON ALL SERVER",
            label.to_uppercase(),
            self::name(name, quote)
        ),
        (Folder::ServerAudits, _) => {
            format!(
                "ALTER SERVER AUDIT {} WITH (STATE = {state})",
                self::name(name, quote)
            )
        }
        (Folder::ServerAuditSpecifications, _) => format!(
            "ALTER SERVER AUDIT SPECIFICATION {} WITH (STATE = {state})",
            self::name(name, quote)
        ),
        (Folder::AgentAlerts, _) => format!(
            "EXEC msdb.dbo.sp_update_alert @name = {}, @enabled = {enabled}",
            literal(name)
        ),
        (Folder::AgentOperators, _) => format!(
            "EXEC msdb.dbo.sp_update_operator @name = {}, @enabled = {enabled}",
            literal(name)
        ),
        (Folder::AgentLogs, _) => {
            format!(
                "EXEC sys.xp_readerrorlog {}, 2",
                table.parse::<u32>().unwrap_or(0)
            )
        }
        (_, _) => format!(
            "EXEC sys.xp_readerrorlog {}, 1",
            table.parse::<u32>().unwrap_or(0)
        ),
    }
}

/// The verbs Script Object writes for `folder`.
pub fn scripted(folder: Folder) -> &'static [Verb] {
    match folder {
        Folder::ServerTriggers
        | Folder::LinkedServers
        | Folder::RemoteServers
        | Folder::BackupDevices
        | Folder::Snapshots
        | Folder::ServerAudits
        | Folder::ServerAuditSpecifications
        | Folder::Jobs
        | Folder::AgentAlerts
        | Folder::AgentOperators => &[Verb::Create, Verb::Drop],
        _ => &[],
    }
}

const SERVER_TRIGGER: &str = "\
select m.definition, t.is_disabled from sys.server_triggers t
join sys.server_sql_modules m on m.object_id = t.object_id where t.name = ?";

const SERVER: &str = "\
select server_id, product, provider, data_source, location, provider_string, catalog
from sys.servers where name = ?";

/// The logins a linked server maps: ("1" for the login's own credentials,
/// the local login or none for all, the remote user).
const LINKED_LOGINS: &str = "\
select case when l.uses_self_credential = 1 then '1' else '0' end, p.name, l.remote_name
from sys.linked_logins l
join sys.servers s on s.server_id = l.server_id
left join sys.server_principals p on p.principal_id = l.local_principal_id
where s.name = ? order by p.name";

const BACKUP_DEVICE: &str =
    "select type_desc, physical_name from sys.backup_devices where name = ?";

/// A snapshot's files: (source database, logical name, physical name).
const SNAPSHOT: &str = "\
select src.name, f.name, f.physical_name from sys.databases d
join sys.databases src on src.database_id = d.source_database_id
join sys.master_files f on f.database_id = d.database_id and f.type = 0
where d.name = ? order by f.file_id";

const SERVER_AUDIT: &str = "\
select a.type_desc, a.on_failure_desc, a.queue_delay, a.is_state_enabled, a.predicate,
  f.log_file_path, f.max_file_size, f.max_rollover_files, f.max_files, f.reserve_disk_space
from sys.server_audits a left join sys.server_file_audits f on f.audit_id = a.audit_id
where a.name = ?";

const SERVER_AUDIT_SPECIFICATION: &str = "\
select a.name, s.is_state_enabled from sys.server_audit_specifications s
join sys.server_audits a on a.audit_guid = s.audit_guid where s.name = ?";

const SERVER_AUDIT_ACTIONS: &str = "\
select d.audit_action_name from sys.server_audit_specification_details d
join sys.server_audit_specifications s on s.server_specification_id = d.server_specification_id
where s.name = ? order by d.audit_action_name";

const JOB: &str = "\
select j.enabled, j.description, c.name, suser_sname(j.owner_sid), j.start_step_id
from msdb.dbo.sysjobs j left join msdb.dbo.syscategories c on c.category_id = j.category_id
where j.name = ?";

const JOB_STEPS: &str = "\
select s.step_id, s.step_name, s.subsystem, s.command, s.database_name, s.on_success_action,
  s.on_success_step_id, s.on_fail_action, s.on_fail_step_id, s.retry_attempts, s.retry_interval
from msdb.dbo.sysjobsteps s join msdb.dbo.sysjobs j on j.job_id = s.job_id
where j.name = ? order by s.step_id";

const JOB_SCHEDULES: &str = "\
select sc.name, sc.enabled, sc.freq_type, sc.freq_interval, sc.freq_subday_type,
  sc.freq_subday_interval, sc.freq_relative_interval, sc.freq_recurrence_factor,
  sc.active_start_date, sc.active_end_date, sc.active_start_time, sc.active_end_time
from msdb.dbo.sysjobschedules js
join msdb.dbo.sysschedules sc on sc.schedule_id = js.schedule_id
join msdb.dbo.sysjobs j on j.job_id = js.job_id
where j.name = ? order by sc.name";

/// The servers a job runs on, (local) for this one.
const JOB_SERVERS: &str = "\
select case when js.server_id = 0 then '(local)' else s.name end
from msdb.dbo.sysjobservers js join msdb.dbo.sysjobs j on j.job_id = js.job_id
left join sys.servers s on s.server_id = js.server_id where j.name = ?";

const ALERT: &str = "\
select a.message_id, a.severity, a.enabled, a.delay_between_responses,
  a.include_event_description, a.database_name, a.event_description_keyword,
  a.performance_condition, j.name
from msdb.dbo.sysalerts a left join msdb.dbo.sysjobs j on j.job_id = a.job_id where a.name = ?";

const OPERATOR: &str = "\
select enabled, email_address, pager_address, pager_days, weekday_pager_start_time,
  weekday_pager_end_time, saturday_pager_start_time, saturday_pager_end_time,
  sunday_pager_start_time, sunday_pager_end_time
from msdb.dbo.sysoperators where name = ?";

pub fn reads(folder: Folder, name: &str, verb: Verb) -> Reads {
    if verb == Verb::Drop {
        return Vec::new();
    }
    let sqls: &[&'static str] = match folder {
        Folder::ServerTriggers => &[SERVER_TRIGGER],
        Folder::LinkedServers => &[SERVER, LINKED_LOGINS],
        Folder::RemoteServers => &[SERVER],
        Folder::BackupDevices => &[BACKUP_DEVICE],
        Folder::Snapshots => &[SNAPSHOT],
        Folder::ServerAudits => &[SERVER_AUDIT],
        Folder::ServerAuditSpecifications => &[SERVER_AUDIT_SPECIFICATION, SERVER_AUDIT_ACTIONS],
        Folder::Jobs => &[JOB, JOB_STEPS, JOB_SCHEDULES, JOB_SERVERS],
        Folder::AgentAlerts => &[ALERT],
        Folder::AgentOperators => &[OPERATOR],
        _ => &[],
    };
    sqls.iter()
        .map(|sql| (*sql, vec![name.to_owned()]))
        .collect()
}

pub fn drop(folder: Folder, object: &str, quote: Quote) -> String {
    let quoted = name(object, quote);
    let named = literal(object);
    match folder {
        Folder::ServerTriggers => format!("DROP TRIGGER {quoted} ON ALL SERVER"),
        Folder::LinkedServers => {
            format!("EXEC master.dbo.sp_dropserver @server = {named}, @droplogins = 'droplogins'")
        }
        Folder::RemoteServers => format!("EXEC master.dbo.sp_dropserver @server = {named}"),
        Folder::BackupDevices => format!("EXEC master.dbo.sp_dropdevice @logicalname = {named}"),
        Folder::Snapshots => format!("DROP DATABASE {quoted}"),
        Folder::ServerAudits => format!("DROP SERVER AUDIT {quoted}"),
        Folder::ServerAuditSpecifications => format!("DROP SERVER AUDIT SPECIFICATION {quoted}"),
        Folder::Jobs => format!("EXEC msdb.dbo.sp_delete_job @job_name = {named}"),
        Folder::AgentAlerts => format!("EXEC msdb.dbo.sp_delete_alert @name = {named}"),
        _ => format!("EXEC msdb.dbo.sp_delete_operator @name = {named}"),
    }
}

/// `@name = value` for each value given.
fn arguments(pairs: &[(&str, Option<String>)]) -> String {
    pairs
        .iter()
        .filter_map(|(name, value)| value.as_ref().map(|value| format!("@{name} = {value}")))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A text column as an N'' literal, none when NULL.
fn given(row: &Row, ix: usize) -> Option<String> {
    row.get(ix).cloned().flatten().map(|value| literal(&value))
}

/// A number column as it is, none when NULL.
fn number(row: &Row, ix: usize) -> Option<String> {
    row.get(ix).cloned().flatten()
}

pub fn script(
    folder: Folder,
    object: &str,
    verb: Verb,
    rows: &[Vec<Row>],
    quote: Quote,
) -> Result<Vec<String>, String> {
    if verb == Verb::Drop {
        return Ok(vec![drop(folder, object, quote)]);
    }
    let quoted = name(object, quote);
    let named = literal(object);
    let gone = || format!("{object} no longer exists.");
    let first = rows
        .first()
        .and_then(|rows| rows.first())
        .ok_or_else(gone)?;
    Ok(match folder {
        Folder::ServerTriggers => {
            let mut statements = vec![text(first, 0).trim().to_owned()];
            if text(first, 1) == "1" {
                statements.push(format!("DISABLE TRIGGER {quoted} ON ALL SERVER"));
            }
            statements
        }
        Folder::LinkedServers => {
            let mut statements = vec![format!(
                "EXEC master.dbo.sp_addlinkedserver {}",
                arguments(&[
                    ("server", Some(named.clone())),
                    ("srvproduct", Some(literal(&text(first, 1)))),
                    ("provider", given(first, 2)),
                    ("datasrc", given(first, 3)),
                    ("location", given(first, 4)),
                    ("provstr", given(first, 5)),
                    ("catalog", given(first, 6)),
                ])
            )];
            for login in rows.get(1).into_iter().flatten() {
                let own = text(login, 0) == "1";
                statements.push(format!(
                    "EXEC master.dbo.sp_addlinkedsrvlogin {}",
                    arguments(&[
                        ("rmtsrvname", Some(named.clone())),
                        (
                            "useself",
                            Some(if own { "N'True'" } else { "N'False'" }.into())
                        ),
                        (
                            "locallogin",
                            Some(given(login, 1).unwrap_or_else(|| "NULL".into()))
                        ),
                        ("rmtuser", if own { None } else { given(login, 2) }),
                        ("rmtpassword", (!own).then(|| "N'<password>'".into())),
                    ])
                ));
            }
            statements
        }
        Folder::RemoteServers if text(first, 0) == "0" => vec![format!(
            "EXEC master.dbo.sp_addserver @server = {named}, @local = 'local'"
        )],
        Folder::RemoteServers => vec![format!("EXEC master.dbo.sp_addserver @server = {named}")],
        Folder::BackupDevices => vec![format!(
            "EXEC master.dbo.sp_addumpdevice @devtype = {}, @logicalname = {named}, @physicalname = {}",
            literal(&text(first, 0).to_lowercase()),
            literal(&text(first, 1))
        )],
        Folder::Snapshots => {
            let files: Vec<String> = rows[0]
                .iter()
                .map(|row| {
                    format!(
                        "(NAME = {}, FILENAME = {})",
                        name(&text(row, 1), quote),
                        literal(&text(row, 2))
                    )
                })
                .collect();
            vec![format!(
                "CREATE DATABASE {quoted} ON {} AS SNAPSHOT OF {}",
                files.join(", "),
                name(&text(first, 0), quote)
            )]
        }
        Folder::ServerAudits => {
            let to = match text(first, 0).as_str() {
                "FILE" => {
                    let size = match text(first, 6).as_str() {
                        "0" => "UNLIMITED".to_owned(),
                        mb => format!("{mb} MB"),
                    };
                    let mut options = vec![
                        format!("FILEPATH = {}", literal(&text(first, 5))),
                        format!("MAXSIZE = {size}"),
                    ];
                    match text(first, 8).as_str() {
                        "0" | "" => {
                            let rollover = match text(first, 7).as_str() {
                                "2147483647" | "0" => "UNLIMITED".to_owned(),
                                files => files.to_owned(),
                            };
                            options.push(format!("MAX_ROLLOVER_FILES = {rollover}"));
                        }
                        files => options.push(format!("MAX_FILES = {files}")),
                    }
                    let reserve = if text(first, 9) == "1" { "ON" } else { "OFF" };
                    options.push(format!("RESERVE_DISK_SPACE = {reserve}"));
                    format!("FILE ({})", options.join(", "))
                }
                "SECURITY LOG" => "SECURITY_LOG".into(),
                "APPLICATION LOG" => "APPLICATION_LOG".into(),
                other => other.replace(' ', "_"),
            };
            let on_failure = text(first, 1).replace(' ', "_");
            let mut create = format!(
                "CREATE SERVER AUDIT {quoted} TO {to} WITH (QUEUE_DELAY = {}, ON_FAILURE = {on_failure})",
                text(first, 2)
            );
            let predicate = text(first, 4);
            if !predicate.is_empty() {
                create.push_str(&format!(" WHERE {predicate}"));
            }
            let mut statements = vec![create];
            if text(first, 3) == "1" {
                statements.push(format!("ALTER SERVER AUDIT {quoted} WITH (STATE = ON)"));
            }
            statements
        }
        Folder::ServerAuditSpecifications => {
            let actions: Vec<String> = rows
                .get(1)
                .into_iter()
                .flatten()
                .map(|row| format!("ADD ({})", text(row, 0)))
                .collect();
            let state = if text(first, 1) == "1" { "ON" } else { "OFF" };
            let mut create = format!(
                "CREATE SERVER AUDIT SPECIFICATION {quoted} FOR SERVER AUDIT {}",
                name(&text(first, 0), quote)
            );
            if !actions.is_empty() {
                create.push_str(&format!(" {}", actions.join(", ")));
            }
            create.push_str(&format!(" WITH (STATE = {state})"));
            vec![create]
        }
        Folder::Jobs => job(&named, rows),
        Folder::AgentAlerts => vec![format!(
            "EXEC msdb.dbo.sp_add_alert {}",
            arguments(&[
                ("name", Some(named)),
                ("message_id", number(first, 0)),
                ("severity", number(first, 1)),
                ("enabled", number(first, 2)),
                ("delay_between_responses", number(first, 3)),
                ("include_event_description_in", number(first, 4)),
                ("database_name", given(first, 5)),
                ("event_description_keyword", given(first, 6)),
                ("performance_condition", given(first, 7)),
                ("job_name", given(first, 8)),
            ])
        )],
        _ => vec![format!(
            "EXEC msdb.dbo.sp_add_operator {}",
            arguments(&[
                ("name", Some(named)),
                ("enabled", number(first, 0)),
                ("email_address", given(first, 1)),
                ("pager_address", given(first, 2)),
                ("pager_days", number(first, 3)),
                ("weekday_pager_start_time", number(first, 4)),
                ("weekday_pager_end_time", number(first, 5)),
                ("saturday_pager_start_time", number(first, 6)),
                ("saturday_pager_end_time", number(first, 7)),
                ("sunday_pager_start_time", number(first, 8)),
                ("sunday_pager_end_time", number(first, 9)),
            ])
        )],
    })
}

/// A job, its steps, its schedules and its servers.
fn job(named: &str, rows: &[Vec<Row>]) -> Vec<String> {
    let job = &rows[0][0];
    let mut statements = vec![format!(
        "EXEC msdb.dbo.sp_add_job {}",
        arguments(&[
            ("job_name", Some(named.to_owned())),
            ("enabled", number(job, 0)),
            ("description", given(job, 1)),
            ("category_name", given(job, 2)),
            ("owner_login_name", given(job, 3)),
        ])
    )];
    for step in &rows[1] {
        statements.push(format!(
            "EXEC msdb.dbo.sp_add_jobstep {}",
            arguments(&[
                ("job_name", Some(named.to_owned())),
                ("step_id", number(step, 0)),
                ("step_name", given(step, 1)),
                ("subsystem", given(step, 2)),
                ("command", given(step, 3)),
                ("database_name", given(step, 4)),
                ("on_success_action", number(step, 5)),
                ("on_success_step_id", number(step, 6)),
                ("on_fail_action", number(step, 7)),
                ("on_fail_step_id", number(step, 8)),
                ("retry_attempts", number(step, 9)),
                ("retry_interval", number(step, 10)),
            ])
        ));
    }
    if text(job, 4) != "1" {
        statements.push(format!(
            "EXEC msdb.dbo.sp_update_job @job_name = {named}, @start_step_id = {}",
            text(job, 4)
        ));
    }
    for schedule in &rows[2] {
        statements.push(format!(
            "EXEC msdb.dbo.sp_add_jobschedule {}",
            arguments(&[
                ("job_name", Some(named.to_owned())),
                ("name", given(schedule, 0)),
                ("enabled", number(schedule, 1)),
                ("freq_type", number(schedule, 2)),
                ("freq_interval", number(schedule, 3)),
                ("freq_subday_type", number(schedule, 4)),
                ("freq_subday_interval", number(schedule, 5)),
                ("freq_relative_interval", number(schedule, 6)),
                ("freq_recurrence_factor", number(schedule, 7)),
                ("active_start_date", number(schedule, 8)),
                ("active_end_date", number(schedule, 9)),
                ("active_start_time", number(schedule, 10)),
                ("active_end_time", number(schedule, 11)),
            ])
        ));
    }
    for server in &rows[3] {
        statements.push(format!(
            "EXEC msdb.dbo.sp_add_jobserver @job_name = {named}, @server_name = {}",
            literal(&text(server, 0))
        ));
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[Option<&str>]) -> Row {
        cells.iter().map(|c| c.map(str::to_owned)).collect()
    }

    #[test]
    fn writes_commands() {
        assert_eq!(
            command(Folder::Jobs, "nightly", "", &START_JOB, Quote::Needed),
            "EXEC msdb.dbo.sp_start_job @job_name = N'nightly'"
        );
        assert_eq!(
            command(
                Folder::ServerTriggers,
                "audit logins",
                "",
                &DISABLE,
                Quote::Needed
            ),
            "DISABLE TRIGGER [audit logins] ON ALL SERVER"
        );
        assert_eq!(
            command(
                Folder::ServerLogs,
                "Archive #1 - …",
                "1",
                &VIEW_LOG,
                Quote::Needed
            ),
            "EXEC sys.xp_readerrorlog 1, 1"
        );
    }

    #[test]
    fn scripts_a_linked_server_without_its_password() {
        let rows = vec![
            vec![row(&[
                Some("1"),
                Some(""),
                Some("MSOLEDBSQL"),
                Some("localhost"),
                None,
                None,
                Some("waterdata"),
            ])],
            vec![row(&[Some("0"), None, Some("reader")])],
        ];
        assert_eq!(
            script(
                Folder::LinkedServers,
                "LOOP",
                Verb::Create,
                &rows,
                Quote::Needed
            )
            .unwrap(),
            [
                "EXEC master.dbo.sp_addlinkedserver @server = N'LOOP', @srvproduct = N'', @provider = N'MSOLEDBSQL', @datasrc = N'localhost', @catalog = N'waterdata'",
                "EXEC master.dbo.sp_addlinkedsrvlogin @rmtsrvname = N'LOOP', @useself = N'False', @locallogin = NULL, @rmtuser = N'reader', @rmtpassword = N'<password>'",
            ]
        );
    }
}
