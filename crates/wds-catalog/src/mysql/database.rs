//! MySQL's and MariaDB's Database Properties, from information_schema.

use crate::forms::{DatabasePage, DatabaseReads, PageContent, Shown};

use Shown::{Check, Kilobytes, Text};

/// The name, character set and collation, what it holds and its size, then
/// MySQL's encryption or MariaDB's comment.
macro_rules! general {
    ($extra:literal) => {
        concat!(
            "select s.schema_name, s.default_character_set_name, s.default_collation_name,
(select count(*) from information_schema.tables t
where t.table_schema = s.schema_name and t.table_type in ('BASE TABLE', 'SYSTEM VERSIONED')),
(select count(*) from information_schema.views v where v.table_schema = s.schema_name),
(select count(*) from information_schema.routines r
where r.routine_schema = s.schema_name and r.routine_type = 'PROCEDURE'),
(select count(*) from information_schema.routines r
where r.routine_schema = s.schema_name and r.routine_type = 'FUNCTION'),
(select count(*) from information_schema.triggers g where g.trigger_schema = s.schema_name),
(select count(*) from information_schema.events e where e.event_schema = s.schema_name),
(select sum(t.data_length + t.index_length) div 1024 from information_schema.tables t
where t.table_schema = s.schema_name), ",
            $extra,
            "
from information_schema.schemata s
where s.schema_name = ?"
        )
    };
}

const MYSQL_GENERAL: &str = general!("case s.default_encryption when 'YES' then '1' else '0' end");
const MARIADB_GENERAL: &str = general!("s.schema_comment");

const TABLES: &str = "\
select t.table_name, t.engine, t.table_rows, t.data_length div 1024, t.index_length div 1024,
t.data_free div 1024, t.auto_increment, t.table_collation,
date_format(t.create_time, '%Y-%m-%d %H:%i:%s'), t.table_comment
from information_schema.tables t
where t.table_schema = ? and t.table_type in ('BASE TABLE', 'SYSTEM VERSIONED')
order by t.table_name";

const PRIVILEGES: &str = "\
select grantee, privilege_type, case is_grantable when 'YES' then '1' else '0' end
from information_schema.schema_privileges
where table_schema = ?
order by 1, 2";

const LARGEST_TABLES: &str = "\
select table_name, table_rows, (data_length + index_length) div 1024, data_length div 1024,
index_length div 1024, data_free div 1024
from information_schema.tables
where table_schema = ? and table_type in ('BASE TABLE', 'SYSTEM VERSIONED')
order by data_length + index_length desc, table_name
limit 20";

/// Kilobytes of data, indexes and allocated but free space.
const SPACE_USAGE: &str = "\
select sum(data_length) div 1024, sum(index_length) div 1024, sum(data_free) div 1024
from information_schema.tables
where table_schema = ?";

macro_rules! facts {
    ($last:expr) => {
        &[(
            "",
            &[
                ("Name", Text),
                ("Character set", Text),
                ("Collation", Text),
                ("Tables", Text),
                ("Views", Text),
                ("Procedures", Text),
                ("Functions", Text),
                ("Triggers", Text),
                ("Events", Text),
                ("Size", Kilobytes),
                $last,
            ],
        )]
    };
}

macro_rules! pages {
    ($general:expr) => {
        &[
            DatabasePage {
                title: "General",
                content: PageContent::Facts($general),
            },
            DatabasePage {
                title: "Tables",
                content: PageContent::Table(&[
                    ("Name", Text),
                    ("Engine", Text),
                    ("Rows", Text),
                    ("Data", Kilobytes),
                    ("Indexes", Kilobytes),
                    ("Free", Kilobytes),
                    ("Next Auto Increment", Text),
                    ("Collation", Text),
                    ("Created", Text),
                    ("Comment", Text),
                ]),
            },
            DatabasePage {
                title: "Privileges",
                content: PageContent::Table(&[
                    ("Grantee", Text),
                    ("Privilege", Text),
                    ("Grantable", Check),
                ]),
            },
            DatabasePage {
                title: "Largest Tables",
                content: PageContent::Table(&[
                    ("Name", Text),
                    ("Rows", Text),
                    ("Total", Kilobytes),
                    ("Data", Kilobytes),
                    ("Indexes", Kilobytes),
                    ("Free", Kilobytes),
                ]),
            },
            DatabasePage {
                title: "Space Usage",
                content: PageContent::Usage(&[("Database", &["Data", "Indexes", "Free"])]),
            },
        ]
    };
}

const MYSQL_PAGES: &[DatabasePage] = pages!(facts!(("Encrypted", Check)));
const MARIADB_PAGES: &[DatabasePage] = pages!(facts!(("Comment", Text)));

pub fn pages(maria: bool, registered: &str, database: &str) -> DatabaseReads {
    let (pages, general) = if maria {
        (MARIADB_PAGES, MARIADB_GENERAL)
    } else {
        (MYSQL_PAGES, MYSQL_GENERAL)
    };
    DatabaseReads {
        pages,
        run_in: registered.to_owned(),
        reads: [general, TABLES, PRIVILEGES, LARGEST_TABLES, SPACE_USAGE]
            .map(|sql| (sql, vec![database.to_owned()]))
            .into(),
        local: Vec::new(),
    }
}
