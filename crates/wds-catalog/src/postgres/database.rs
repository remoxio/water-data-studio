//! PostgreSQL's Database Properties. What the server keeps for every
//! database is read from the registered one: a database may refuse
//! connections (template0). Its own catalogs are read in it.

use crate::forms::{DatabasePage, DatabaseReads, PageContent, Shown};

use Shown::{Check, Kilobytes, Text};

const GENERAL: &str = "\
select d.datname, pg_catalog.pg_get_userbyid(d.datdba),
pg_catalog.pg_encoding_to_char(d.encoding), d.datcollate, d.datctype, ts.spcname,
case when d.datconnlimit < 0 then 'Unlimited' else d.datconnlimit::text end,
case when d.datallowconn then '1' else '0' end,
case when d.datistemplate then '1' else '0' end,
case when pg_catalog.has_database_privilege(d.oid, 'CONNECT')
then pg_catalog.pg_database_size(d.oid) / 1024 end,
pg_catalog.shobj_description(d.oid, 'pg_database'),
s.numbackends, s.xact_commit, s.xact_rollback,
case when s.blks_hit + s.blks_read > 0
then round(100.0 * s.blks_hit / (s.blks_hit + s.blks_read), 2) || '%' end,
s.deadlocks, s.temp_files, s.temp_bytes / 1024,
coalesce(to_char(s.stats_reset, 'YYYY-MM-DD HH24:MI:SS'), 'Never'),
pg_catalog.age(d.datfrozenxid), pg_catalog.mxid_age(d.datminmxid)
from pg_catalog.pg_database d
join pg_catalog.pg_tablespace ts on ts.oid = d.dattablespace
left join pg_catalog.pg_stat_database s on s.datid = d.oid
where d.datname = ?";

/// What ALTER DATABASE … SET gave it, for every role or one.
const SETTINGS: &str = "\
select coalesce(r.rolname, 'All roles'), split_part(s.setting, '=', 1),
substr(s.setting, strpos(s.setting, '=') + 1)
from pg_catalog.pg_db_role_setting rs
join pg_catalog.pg_database d on d.oid = rs.setdatabase
left join pg_catalog.pg_roles r on r.oid = rs.setrole
cross join lateral unnest(rs.setconfig) s(setting)
where d.datname = ?
order by r.rolname nulls first, 2";

/// The defaults when nothing was granted or revoked.
const PRIVILEGES: &str = "\
select case when a.grantee = 0 then 'PUBLIC' else pg_catalog.pg_get_userbyid(a.grantee) end,
a.privilege_type, case when a.is_grantable then '1' else '0' end,
pg_catalog.pg_get_userbyid(a.grantor)
from pg_catalog.pg_database d
cross join lateral pg_catalog.aclexplode(
coalesce(d.datacl, pg_catalog.acldefault('d', d.datdba))) a
where d.datname = ?
order by 1, 2";

/// User tables and materialized views.
macro_rules! user_tables {
    () => {
        "c.relkind in ('r', 'm') and n.nspname not in ('pg_catalog', 'information_schema')
and n.nspname not like 'pg\\_toast%'"
    };
}

const SCHEMAS: &str = "\
select n.nspname, pg_catalog.pg_get_userbyid(n.nspowner),
count(c.oid) filter (where c.relkind in ('r', 'p')),
count(c.oid) filter (where c.relkind in ('v', 'm')),
(select count(*) from pg_catalog.pg_proc p where p.pronamespace = n.oid),
coalesce(sum(pg_catalog.pg_total_relation_size(c.oid))
filter (where c.relkind in ('r', 'm')), 0)::bigint / 1024,
pg_catalog.obj_description(n.oid, 'pg_namespace')
from pg_catalog.pg_namespace n
left join pg_catalog.pg_class c on c.relnamespace = n.oid
where n.nspname not like 'pg\\_%' and n.nspname <> 'information_schema'
group by n.oid, n.nspname, n.nspowner
order by 1";

const EXTENSIONS: &str = "\
select e.extname, e.extversion, n.nspname, pg_catalog.obj_description(e.oid, 'pg_extension')
from pg_catalog.pg_extension e
join pg_catalog.pg_namespace n on n.oid = e.extnamespace
order by 1";

const LARGEST_TABLES: &str = concat!(
    "select n.nspname, c.relname,
case when c.reltuples < 0 then null else c.reltuples::bigint end,
pg_catalog.pg_total_relation_size(c.oid) / 1024,
(pg_catalog.pg_table_size(c.oid)
- coalesce(pg_catalog.pg_total_relation_size(c.reltoastrelid), 0)) / 1024,
pg_catalog.pg_indexes_size(c.oid) / 1024,
coalesce(pg_catalog.pg_total_relation_size(c.reltoastrelid), 0) / 1024
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where ",
    user_tables!(),
    "
order by pg_catalog.pg_total_relation_size(c.oid) desc, 1, 2
limit 20"
);

/// Kilobytes of the user tables, their indexes and TOAST, then the rest of
/// the database: catalogs and free space maps.
const SPACE_USAGE: &str = concat!(
    "select (coalesce(sum(pg_catalog.pg_table_size(c.oid)
- coalesce(pg_catalog.pg_total_relation_size(c.reltoastrelid), 0)), 0) / 1024)::bigint,
(coalesce(sum(pg_catalog.pg_indexes_size(c.oid)), 0) / 1024)::bigint,
(coalesce(sum(pg_catalog.pg_total_relation_size(c.reltoastrelid)), 0) / 1024)::bigint,
((pg_catalog.pg_database_size(pg_catalog.current_database())
- coalesce(sum(pg_catalog.pg_total_relation_size(c.oid)), 0)) / 1024)::bigint
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where ",
    user_tables!()
);

const PAGES: &[DatabasePage] = &[
    DatabasePage {
        title: "General",
        content: PageContent::Facts(&[
            (
                "Database",
                &[
                    ("Name", Text),
                    ("Owner", Text),
                    ("Encoding", Text),
                    ("Collation", Text),
                    ("Character type", Text),
                    ("Tablespace", Text),
                    ("Connection limit", Text),
                    ("Allows connections", Check),
                    ("Template", Check),
                    ("Size", Kilobytes),
                    ("Comment", Text),
                ],
            ),
            (
                "Activity",
                &[
                    ("Connections", Text),
                    ("Committed transactions", Text),
                    ("Rolled back transactions", Text),
                    ("Cache hit ratio", Text),
                    ("Deadlocks", Text),
                    ("Temporary files", Text),
                    ("Temporary data", Kilobytes),
                    ("Statistics reset", Text),
                ],
            ),
            (
                "Wraparound",
                &[("Transaction ID age", Text), ("Multixact ID age", Text)],
            ),
        ]),
    },
    DatabasePage {
        title: "Settings",
        content: PageContent::Table(&[("Role", Text), ("Name", Text), ("Value", Text)]),
    },
    DatabasePage {
        title: "Privileges",
        content: PageContent::Table(&[
            ("Grantee", Text),
            ("Privilege", Text),
            ("Grantable", Check),
            ("Grantor", Text),
        ]),
    },
    DatabasePage {
        title: "Schemas",
        content: PageContent::Table(&[
            ("Name", Text),
            ("Owner", Text),
            ("Tables", Text),
            ("Views", Text),
            ("Functions", Text),
            ("Size", Kilobytes),
            ("Comment", Text),
        ]),
    },
    DatabasePage {
        title: "Extensions",
        content: PageContent::Table(&[
            ("Name", Text),
            ("Version", Text),
            ("Schema", Text),
            ("Description", Text),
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
            ("TOAST", Kilobytes),
        ]),
    },
    DatabasePage {
        title: "Space Usage",
        content: PageContent::Usage(&[(
            "Database",
            &["Tables", "Indexes", "TOAST", "Catalogs and other"],
        )]),
    },
];

pub fn pages(registered: &str, database: &str) -> DatabaseReads {
    let shared = [GENERAL, SETTINGS, PRIVILEGES].map(|sql| (sql, vec![database.to_owned()]));
    let own = [SCHEMAS, EXTENSIONS, LARGEST_TABLES, SPACE_USAGE].map(|sql| (sql, Vec::new()));
    DatabaseReads {
        pages: PAGES,
        run_in: registered.to_owned(),
        local: (shared.len()..shared.len() + own.len()).collect(),
        reads: shared.into_iter().chain(own).collect(),
    }
}

pub mod alter {
    //! Alter Database: owner, tablespace, connection limit, whether it takes
    //! connections and is a template. Run from another database, each on
    //! its own: a database is moved to a tablespace outside a transaction.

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
            key: "tablespace",
            label: "Tablespace:",
            kind: SettingKind::Choice(1),
        },
        Setting {
            key: "connection_limit",
            label: "Connection Limit:",
            kind: SettingKind::Text("No limit"),
        },
        Setting {
            key: "allow_connections",
            label: "Allow Connections",
            kind: SettingKind::Check,
        },
        Setting {
            key: "is_template",
            label: "Template",
            kind: SettingKind::Check,
        },
    ];

    const ROLES: &str = "select rolname from pg_catalog.pg_roles order by 1";
    const TABLESPACES: &str = "select spcname from pg_catalog.pg_tablespace order by 1";
    const VALUES: &str = "\
select pg_catalog.pg_get_userbyid(d.datdba), t.spcname,
  case when d.datconnlimit < 0 then '' else d.datconnlimit::text end,
  case when d.datallowconn then '1' else '' end, case when d.datistemplate then '1' else '' end
from pg_catalog.pg_database d
join pg_catalog.pg_tablespace t on t.oid = d.dattablespace
where d.datname = ?";

    pub fn reads(database: &str) -> Reads {
        vec![
            (ROLES, Vec::new()),
            (TABLESPACES, Vec::new()),
            (VALUES, vec![database.to_owned()]),
        ]
    }

    pub fn statements(
        database: &str,
        old: &BTreeMap<String, String>,
        new: &BTreeMap<String, String>,
        quote: Quote,
    ) -> Vec<String> {
        let db = ddl::name(database, quote);
        let flag = |value: &str| value == "1";
        changed_settings(SETTINGS, old, new)
            .into_iter()
            .filter_map(|(key, value)| {
                Some(match key {
                    "owner" if !value.is_empty() => {
                        format!("ALTER DATABASE {db} OWNER TO {}", ddl::name(value, quote))
                    }
                    "tablespace" if !value.is_empty() => {
                        format!(
                            "ALTER DATABASE {db} SET TABLESPACE {}",
                            ddl::name(value, quote)
                        )
                    }
                    "connection_limit" => format!(
                        "ALTER DATABASE {db} WITH CONNECTION LIMIT {}",
                        if value.is_empty() { "-1" } else { value }
                    ),
                    "allow_connections" => {
                        format!("ALTER DATABASE {db} WITH ALLOW_CONNECTIONS {}", flag(value))
                    }
                    "is_template" => {
                        format!("ALTER DATABASE {db} WITH IS_TEMPLATE {}", flag(value))
                    }
                    _ => return None,
                })
            })
            .collect()
    }
}
