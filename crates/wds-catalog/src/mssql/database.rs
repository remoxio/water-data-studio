//! SQL Server's Database Properties: its pages and the reads that fill them,
//! run in the database.

use crate::forms::{DatabaseOption, DatabasePage, DatabaseReads, PageContent, Shown};

use Shown::{Check, Kilobytes, Text};

const GENERAL: &str = "\
select d.name, d.state_desc, suser_sname(d.owner_sid),
convert(varchar(19), d.create_date, 120),
(select sum(cast(size as bigint)) * 8 from sys.database_files where type in (0, 1)),
(select sum(cast(size as bigint)) * 8 from sys.database_files where type = 0)
- (select sum(total_pages) * 8 from sys.allocation_units),
(select count(*) from sys.database_principals where type in ('S', 'U', 'G', 'C', 'K', 'E', 'X')),
d.collation_name,
isnull(b.full_backup, 'None'), isnull(b.differential_backup, 'None'), isnull(b.log_backup, 'None')
from sys.databases d
outer apply (
select convert(varchar(19), max(case when type = 'D' then backup_finish_date end), 120) full_backup,
convert(varchar(19), max(case when type = 'I' then backup_finish_date end), 120) differential_backup,
convert(varchar(19), max(case when type = 'L' then backup_finish_date end), 120) log_backup
from msdb.dbo.backupset where database_name = d.name
) b
where d.database_id = db_id()";

/// A file's name, location, size, space used, then its growth and maximum
/// size as written.
macro_rules! file_columns {
    () => {
        "f.name, f.physical_name, cast(f.size as bigint) * 8,
cast(fileproperty(f.name, 'SpaceUsed') as bigint) * 8"
    };
}

macro_rules! file_limits {
    () => {
        "case when f.growth = 0 then 'None'
when f.is_percent_growth = 1 then concat(f.growth, '%')
when f.growth % 128 = 0 then concat(f.growth / 128, ' MB')
else concat(f.growth * 8, ' KB') end,
case when f.max_size = -1 then 'Unlimited'
when f.max_size = 0 then 'No growth'
when f.max_size % 134217728 = 0 then concat(f.max_size / 134217728, ' TB')
when f.max_size % 131072 = 0 then concat(f.max_size / 131072, ' GB')
else concat(cast(f.max_size as bigint) / 128, ' MB') end"
    };
}

const DATA_FILES: &str = concat!(
    "select ",
    file_columns!(),
    ", isnull(g.name, ''), ",
    file_limits!(),
    ", f.type_desc
from sys.database_files f
left join sys.filegroups g on g.data_space_id = f.data_space_id
where f.type <> 1
order by f.file_id"
);

const LOG_FILES: &str = concat!(
    "select ",
    file_columns!(),
    ", ",
    file_limits!(),
    "
from sys.database_files f
where f.type = 1
order by f.file_id"
);

const FILEGROUPS: &str = "\
select g.name,
case g.type when 'FG' then 'Rows' when 'FD' then 'FILESTREAM'
when 'FX' then 'Memory-optimized' else g.type_desc end,
(select count(*) from sys.database_files f where f.data_space_id = g.data_space_id),
cast(g.is_read_only as int), cast(g.is_default as int)
from sys.filegroups g
order by g.data_space_id";

/// One column per [`OPTIONS`] entry, in order. Columns SQL Server 2012 has.
const OPTIONS_READ: &str = "\
select d.state_desc, cast(d.is_read_only as int), d.user_access_desc, cast(d.is_encrypted as int),
d.recovery_model_desc, d.page_verify_option_desc,
concat(d.target_recovery_time_in_seconds, ' s'), d.delayed_durability_desc,
cast(d.is_auto_close_on as int), cast(d.is_auto_create_stats_on as int),
cast(d.is_auto_shrink_on as int), cast(d.is_auto_update_stats_on as int),
cast(d.is_auto_update_stats_async_on as int),
cast(d.compatibility_level as varchar(10)), cast(d.is_parameterization_forced as int),
cast(d.is_date_correlation_on as int),
d.containment_desc, d.default_language_name, d.default_fulltext_language_name,
cast(d.two_digit_year_cutoff as varchar(10)), cast(d.is_nested_triggers_on as int),
cast(d.is_transform_noise_words_on as int),
cast(d.is_cursor_close_on_commit_on as int), cast(d.is_local_cursor_default as int),
cast(d.is_ansi_null_default_on as int), cast(d.is_ansi_nulls_on as int),
cast(d.is_ansi_padding_on as int), cast(d.is_ansi_warnings_on as int),
cast(d.is_arithabort_on as int), cast(d.is_concat_null_yields_null_on as int),
cast(d.is_numeric_roundabort_on as int), cast(d.is_quoted_identifier_on as int),
cast(d.is_recursive_triggers_on as int),
d.snapshot_isolation_state_desc, cast(d.is_read_committed_snapshot_on as int),
cast(d.is_memory_optimized_elevate_to_snapshot_on as int),
cast(d.is_db_chaining_on as int), cast(d.is_trustworthy_on as int),
cast(d.is_broker_enabled as int), cast(d.is_honor_broker_priority_on as int),
fs.non_transacted_access_desc, fs.directory_name,
iif(t.database_id is null, 0, 1), cast(t.is_auto_cleanup_on as int),
case when t.database_id is not null
then concat(t.retention_period, ' ', lower(t.retention_period_units_desc)) end
from sys.databases d
left join sys.database_filestream_options fs on fs.database_id = d.database_id
left join sys.change_tracking_databases t on t.database_id = d.database_id
where d.database_id = db_id()";

const fn option(
    group: &'static str,
    label: &'static str,
    shown: Shown,
    description: &'static str,
) -> DatabaseOption {
    DatabaseOption {
        group,
        label,
        description,
        shown,
    }
}

const OPTIONS: &[DatabaseOption] = &[
    option(
        "State",
        "Status",
        Text,
        "Online, offline, restoring, recovering or suspect.",
    ),
    option(
        "State",
        "Read only",
        Check,
        "Data can be read but not changed.",
    ),
    option(
        "State",
        "User access",
        Text,
        "Who may connect: anyone (MULTI_USER), one session at a time (SINGLE_USER), or members of db_owner, dbcreator and sysadmin (RESTRICTED_USER).",
    ),
    option(
        "State",
        "Encrypted",
        Check,
        "Transparent data encryption is on.",
    ),
    option(
        "Recovery",
        "Recovery model",
        Text,
        "FULL and BULK_LOGGED keep the log for log backups; SIMPLE reuses it after each checkpoint.",
    ),
    option(
        "Recovery",
        "Page verify",
        Text,
        "How pages written to disk are checked for damage when read back.",
    ),
    option(
        "Recovery",
        "Target recovery time",
        Text,
        "Indirect checkpoints keep recovery after a crash within this time; 0 leaves checkpoints automatic.",
    ),
    option(
        "Recovery",
        "Delayed durability",
        Text,
        "Whether a commit may return before its log records are on disk.",
    ),
    option(
        "Automatic",
        "Auto close",
        Check,
        "The database shuts down when its last user leaves.",
    ),
    option(
        "Automatic",
        "Auto create statistics",
        Check,
        "Queries create the column statistics they need.",
    ),
    option(
        "Automatic",
        "Auto shrink",
        Check,
        "Files with much free space are shrunk now and then.",
    ),
    option(
        "Automatic",
        "Auto update statistics",
        Check,
        "Statistics out of date are refreshed before a query uses them.",
    ),
    option(
        "Automatic",
        "Auto update statistics asynchronously",
        Check,
        "Queries use the old statistics while new ones are built in the background.",
    ),
    option(
        "Compatibility",
        "Compatibility level",
        Text,
        "The SQL Server version whose behaviour the database follows: 160 is SQL Server 2022, 150 is 2019, 140 is 2017.",
    ),
    option(
        "Compatibility",
        "Forced parameterization",
        Check,
        "Literals in every query become parameters, so similar queries share plans.",
    ),
    option(
        "Compatibility",
        "Date correlation optimization",
        Check,
        "Statistics on related date columns of tables joined by a foreign key are kept for the optimizer.",
    ),
    option(
        "Containment",
        "Containment",
        Text,
        "PARTIAL: users and settings live in the database itself, independent of the server.",
    ),
    option(
        "Containment",
        "Default language",
        Text,
        "Contained databases: the language of users who name none.",
    ),
    option(
        "Containment",
        "Default full-text language",
        Text,
        "Contained databases: the language full-text indexes use by default.",
    ),
    option(
        "Containment",
        "Two-digit year cutoff",
        Text,
        "Contained databases: the last year a two-digit year means.",
    ),
    option(
        "Containment",
        "Nested triggers",
        Check,
        "Contained databases: triggers may fire other triggers.",
    ),
    option(
        "Containment",
        "Transform noise words",
        Check,
        "Contained databases: full-text queries ignore noise words instead of returning nothing.",
    ),
    option(
        "Cursors",
        "Close cursors on commit",
        Check,
        "Open cursors close when a transaction commits.",
    ),
    option(
        "Cursors",
        "Local cursors by default",
        Check,
        "Cursors declared without LOCAL or GLOBAL are local.",
    ),
    option(
        "SQL",
        "ANSI NULL default",
        Check,
        "New columns allow NULL unless declared NOT NULL.",
    ),
    option(
        "SQL",
        "ANSI NULLs",
        Check,
        "Comparisons with NULL are unknown, not true or false.",
    ),
    option(
        "SQL",
        "ANSI padding",
        Check,
        "Trailing blanks and zeros are kept in variable-length values.",
    ),
    option(
        "SQL",
        "ANSI warnings",
        Check,
        "Division by zero, truncation and NULLs in aggregates raise warnings or errors.",
    ),
    option(
        "SQL",
        "Arithmetic abort",
        Check,
        "An overflow or division by zero ends the query.",
    ),
    option(
        "SQL",
        "Concatenating NULL yields NULL",
        Check,
        "A string joined with NULL is NULL.",
    ),
    option(
        "SQL",
        "Numeric round-abort",
        Check,
        "Losing precision in an expression raises an error.",
    ),
    option(
        "SQL",
        "Quoted identifiers",
        Check,
        "Double quotes delimit names, not strings.",
    ),
    option(
        "SQL",
        "Recursive triggers",
        Check,
        "A trigger may fire itself again.",
    ),
    option(
        "Isolation",
        "Snapshot isolation",
        Text,
        "Whether transactions may use the SNAPSHOT isolation level.",
    ),
    option(
        "Isolation",
        "Read committed snapshot",
        Check,
        "READ COMMITTED reads row versions instead of waiting for locks.",
    ),
    option(
        "Isolation",
        "Memory-optimized tables at snapshot",
        Check,
        "Memory-optimized tables are read at SNAPSHOT in lower isolation levels.",
    ),
    option(
        "Security",
        "Cross-database ownership chaining",
        Check,
        "Ownership chains reach objects in other databases.",
    ),
    option(
        "Security",
        "Trustworthy",
        Check,
        "Code in the database may reach outside it with its owner's rights.",
    ),
    option(
        "Service Broker",
        "Broker enabled",
        Check,
        "Service Broker delivers messages for the database.",
    ),
    option(
        "Service Broker",
        "Honor broker priority",
        Check,
        "Conversation priorities decide the order messages are sent in.",
    ),
    option(
        "FILESTREAM",
        "Non-transacted access",
        Text,
        "File system access to FileTables outside transactions: OFF, READ_ONLY or FULL.",
    ),
    option(
        "FILESTREAM",
        "Directory name",
        Text,
        "The database's folder in the FILESTREAM share.",
    ),
    option(
        "Change Tracking",
        "Change tracking",
        Check,
        "Changed rows are recorded for tables that track changes.",
    ),
    option(
        "Change Tracking",
        "Auto cleanup",
        Check,
        "Change records older than the retention period are removed.",
    ),
    option(
        "Change Tracking",
        "Retention period",
        Text,
        "How long change records are kept.",
    ),
];

const EXTENDED_PROPERTIES: &str = "\
select name, convert(nvarchar(4000), value) from sys.extended_properties
where class = 0
order by name";

/// Permissions on the database itself.
const PRIVILEGES: &str = "\
select pr.name, pe.permission_name,
case when pe.state = 'W' then 1 else 0 end, case when pe.state = 'D' then 1 else 0 end, g.name
from sys.database_permissions pe
join sys.database_principals pr on pr.principal_id = pe.grantee_principal_id
join sys.database_principals g on g.principal_id = pe.grantor_principal_id
where pe.class = 0
order by 1, 2";

/// The twenty user tables with the most pages reserved, in kilobytes.
const LARGEST_TABLES: &str = "\
select top 20 s.name, o.name,
sum(case when p.index_id < 2 and a.type = 1 then p.rows else 0 end),
sum(a.total_pages) * 8,
sum(case when a.type in (2, 3) then a.used_pages when p.index_id < 2 then a.data_pages else 0 end) * 8,
(sum(a.used_pages) - sum(case when a.type in (2, 3) then a.used_pages
when p.index_id < 2 then a.data_pages else 0 end)) * 8,
(sum(a.total_pages) - sum(a.used_pages)) * 8
from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
join sys.partitions p on p.object_id = o.object_id
join sys.allocation_units a
on a.container_id = case when a.type = 2 then p.partition_id else p.hobt_id end
where o.type = 'U' and o.is_ms_shipped = 0
group by s.name, o.name
order by sum(a.total_pages) desc, s.name, o.name";

/// Kilobytes of data, indexes, reserved but unused and unallocated pages in
/// the data files, then used and free in the log.
const SPACE_USAGE: &str = "\
select u.data_pages * 8, (u.used_pages - u.data_pages) * 8, (u.total_pages - u.used_pages) * 8,
(select sum(cast(size as bigint)) from sys.database_files where type = 0) * 8 - u.total_pages * 8,
l.used * 8, (l.size - l.used) * 8
from (
select (select sum(total_pages) from sys.allocation_units) total_pages,
(select sum(used_pages) from sys.allocation_units) used_pages,
(select sum(case when a.type in (2, 3) then a.used_pages
when p.index_id < 2 then a.data_pages else 0 end)
from sys.allocation_units a
join sys.partitions p
on a.container_id = case when a.type = 2 then p.partition_id else p.hobt_id end) data_pages
) u
cross join (
select sum(cast(size as bigint)) size, sum(cast(fileproperty(name, 'SpaceUsed') as bigint)) used
from sys.database_files where type = 1
) l";

const PAGES: &[DatabasePage] = &[
    DatabasePage {
        title: "General",
        content: PageContent::Facts(&[
            (
                "Database",
                &[
                    ("Name", Text),
                    ("Status", Text),
                    ("Owner", Text),
                    ("Created", Text),
                    ("Size", Kilobytes),
                    ("Space available", Kilobytes),
                    ("Users", Text),
                    ("Collation", Text),
                ],
            ),
            (
                "Backups",
                &[
                    ("Last full backup", Text),
                    ("Last differential backup", Text),
                    ("Last log backup", Text),
                ],
            ),
        ]),
    },
    DatabasePage {
        title: "Data Files",
        content: PageContent::Table(&[
            ("File Name", Text),
            ("Location", Text),
            ("Size", Kilobytes),
            ("Used", Kilobytes),
            ("Filegroup", Text),
            ("Growth", Text),
            ("Maximum Size", Text),
            ("Type", Text),
        ]),
    },
    DatabasePage {
        title: "Transaction Log",
        content: PageContent::Table(&[
            ("File Name", Text),
            ("Location", Text),
            ("Size", Kilobytes),
            ("Used", Kilobytes),
            ("Growth", Text),
            ("Maximum Size", Text),
        ]),
    },
    DatabasePage {
        title: "Filegroups",
        content: PageContent::Table(&[
            ("Name", Text),
            ("Type", Text),
            ("Files", Text),
            ("Read Only", Check),
            ("Default", Check),
        ]),
    },
    DatabasePage {
        title: "Options",
        content: PageContent::Options(OPTIONS),
    },
    DatabasePage {
        title: "Extended Properties",
        content: PageContent::Table(&[("Name", Text), ("Value", Text)]),
    },
    DatabasePage {
        title: "Privileges",
        content: PageContent::Table(&[
            ("Grantee", Text),
            ("Privilege", Text),
            ("Grantable", Check),
            ("Denied", Check),
            ("Grantor", Text),
        ]),
    },
    DatabasePage {
        title: "Largest Tables",
        content: PageContent::Table(&[
            ("Schema", Text),
            ("Name", Text),
            ("Rows", Text),
            ("Total", Kilobytes),
            ("Data", Kilobytes),
            ("Indexes", Kilobytes),
            ("Unused", Kilobytes),
        ]),
    },
    DatabasePage {
        title: "Space Usage",
        content: PageContent::Usage(&[
            ("Data Files", &["Data", "Indexes", "Unused", "Unallocated"]),
            ("Transaction Log", &["Used", "Free"]),
        ]),
    },
];

pub fn pages(database: &str) -> DatabaseReads {
    let reads = [
        GENERAL,
        DATA_FILES,
        LOG_FILES,
        FILEGROUPS,
        OPTIONS_READ,
        EXTENDED_PROPERTIES,
        PRIVILEGES,
        LARGEST_TABLES,
        SPACE_USAGE,
    ];
    DatabaseReads {
        pages: PAGES,
        run_in: database.to_owned(),
        reads: reads.map(|sql| (sql, Vec::new())).into(),
        local: Vec::new(),
    }
}

pub mod alter {
    //! Alter Database: recovery, compatibility, page verification, who may
    //! connect, and the switches. Each runs on its own, as ALTER DATABASE
    //! runs in no transaction; those that need the database alone do not
    //! wait for it.

    use std::collections::BTreeMap;

    use super::super::ddl;
    use crate::Quote;
    use crate::accounts::{Setting, SettingKind};
    use crate::forms::changed_settings;
    use crate::scripts::Reads;

    pub const SETTINGS: &[Setting] = &[
        Setting {
            key: "owner",
            label: "Owner:",
            kind: SettingKind::Choice(0),
        },
        Setting {
            key: "recovery",
            label: "Recovery Model:",
            kind: SettingKind::Choice(1),
        },
        Setting {
            key: "compatibility",
            label: "Compatibility Level:",
            kind: SettingKind::Choice(2),
        },
        Setting {
            key: "page_verify",
            label: "Page Verify:",
            kind: SettingKind::Choice(3),
        },
        Setting {
            key: "user_access",
            label: "Restrict Access:",
            kind: SettingKind::Choice(4),
        },
        Setting {
            key: "read_only",
            label: "Read Only",
            kind: SettingKind::Check,
        },
        Setting {
            key: "auto_close",
            label: "Auto Close",
            kind: SettingKind::Check,
        },
        Setting {
            key: "auto_shrink",
            label: "Auto Shrink",
            kind: SettingKind::Check,
        },
        Setting {
            key: "auto_create_statistics",
            label: "Auto Create Statistics",
            kind: SettingKind::Check,
        },
        Setting {
            key: "auto_update_statistics",
            label: "Auto Update Statistics",
            kind: SettingKind::Check,
        },
    ];

    const LOGINS: &str = "\
select name from sys.server_principals
where type in ('S', 'U', 'G') and name not like '##%'
order by name";
    const RECOVERY: &str = "select v from (values ('FULL'), ('BULK_LOGGED'), ('SIMPLE')) t(v)";
    const LEVELS: &str = "\
select v from (values ('100'), ('110'), ('120'), ('130'), ('140'), ('150'), ('160'), ('170')) t(v)";
    const PAGE_VERIFY: &str =
        "select v from (values ('CHECKSUM'), ('TORN_PAGE_DETECTION'), ('NONE')) t(v)";
    const USER_ACCESS: &str =
        "select v from (values ('MULTI_USER'), ('RESTRICTED_USER'), ('SINGLE_USER')) t(v)";

    const VALUES: &str = "\
select suser_sname(owner_sid), recovery_model_desc, cast(compatibility_level as varchar(10)),
  page_verify_option_desc,
  user_access_desc, case when is_read_only = 1 then '1' else '' end,
  case when is_auto_close_on = 1 then '1' else '' end,
  case when is_auto_shrink_on = 1 then '1' else '' end,
  case when is_auto_create_stats_on = 1 then '1' else '' end,
  case when is_auto_update_stats_on = 1 then '1' else '' end
from sys.databases where name = ?";

    pub fn reads(database: &str) -> Reads {
        let mut reads: Reads = [LOGINS, RECOVERY, LEVELS, PAGE_VERIFY, USER_ACCESS]
            .map(|sql| (sql, Vec::new()))
            .into();
        reads.push((VALUES, vec![database.to_owned()]));
        reads
    }

    pub fn statements(
        database: &str,
        old: &BTreeMap<String, String>,
        new: &BTreeMap<String, String>,
        quote: Quote,
    ) -> Vec<String> {
        let set = format!("ALTER DATABASE {} SET", ddl::name(database, quote));
        let on = |value: &str| if value == "1" { "ON" } else { "OFF" };
        changed_settings(SETTINGS, old, new)
            .into_iter()
            .filter_map(|(key, value)| {
                let clause = match key {
                    // A list's default leaves it as it is.
                    "owner" | "recovery" | "compatibility" | "page_verify" | "user_access"
                        if value.is_empty() =>
                    {
                        return None;
                    }
                    "owner" => {
                        return Some(format!(
                            "ALTER AUTHORIZATION ON DATABASE::{} TO {}",
                            ddl::name(database, quote),
                            ddl::name(value, quote)
                        ));
                    }
                    "recovery" => format!("RECOVERY {value}"),
                    "compatibility" => format!("COMPATIBILITY_LEVEL = {value}"),
                    "page_verify" => format!("PAGE_VERIFY {value}"),
                    "user_access" => format!("{value} WITH NO_WAIT"),
                    "read_only" if value == "1" => "READ_ONLY WITH NO_WAIT".into(),
                    "read_only" => "READ_WRITE WITH NO_WAIT".into(),
                    "auto_close" => format!("AUTO_CLOSE {}", on(value)),
                    "auto_shrink" => format!("AUTO_SHRINK {}", on(value)),
                    "auto_create_statistics" => format!("AUTO_CREATE_STATISTICS {}", on(value)),
                    "auto_update_statistics" => format!("AUTO_UPDATE_STATISTICS {}", on(value)),
                    _ => return None,
                };
                Some(format!("{set} {clause}"))
            })
            .collect()
    }
}
