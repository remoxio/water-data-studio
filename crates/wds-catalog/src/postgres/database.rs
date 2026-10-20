//! PostgreSQL's Database Properties, read from the registered database: a
//! database may refuse connections (template0).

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
pg_catalog.shobj_description(d.oid, 'pg_database')
from pg_catalog.pg_database d
join pg_catalog.pg_tablespace ts on ts.oid = d.dattablespace
where d.datname = ?";

/// What ALTER DATABASE … SET gave it, for every role.
const SETTINGS: &str = "\
select split_part(s.setting, '=', 1), substr(s.setting, strpos(s.setting, '=') + 1)
from pg_catalog.pg_db_role_setting r
join pg_catalog.pg_database d on d.oid = r.setdatabase
cross join lateral unnest(r.setconfig) s(setting)
where d.datname = ? and r.setrole = 0
order by 1";

const PAGES: &[DatabasePage] = &[
    DatabasePage {
        title: "General",
        content: PageContent::Facts(&[(
            "",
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
        )]),
    },
    DatabasePage {
        title: "Settings",
        content: PageContent::Table(&[("Name", Text), ("Value", Text)]),
    },
];

pub fn pages(registered: &str, database: &str) -> DatabaseReads {
    DatabaseReads {
        pages: PAGES,
        run_in: registered.to_owned(),
        reads: [GENERAL, SETTINGS]
            .map(|sql| (sql, vec![database.to_owned()]))
            .into(),
    }
}
