//! SQLite's Database Properties, from its pragmas and the dbstat table.
//! Each read takes the database; the versions and the application id are
//! `main`'s alone, which pragmas give no other.

use crate::forms::{DatabasePage, DatabaseReads, PageContent, Shown};

use Shown::{Check, Kilobytes, Text};

/// The bytes the file has and those its tables and indexes use.
macro_rules! space {
    () => {
        "(select c.page_count * p.page_size from pragma_page_count c, pragma_page_size p
  where c.schema = ?1 and p.schema = ?1)"
    };
}

const GENERAL: &str = concat!(
    "select d.name, d.file, (select encoding from pragma_encoding), sqlite_version(),
(select count(*) from pragma_table_list t where t.schema = d.name and t.type in ('table', 'virtual')
  and t.name not like 'sqlite\\_%' escape '\\'),
(select count(*) from pragma_table_list t where t.schema = d.name and t.type = 'view'),
(select count(*) from pragma_table_list t join pragma_index_list(t.name, t.schema) i
  where t.schema = d.name and t.type = 'table'),
(select count(*) from sqlite_schema where type = 'trigger' and d.name = 'main'),
",
    space!(),
    " / 1024,
(",
    space!(),
    " - (select sum(pgsize) from dbstat(?1, 1))) / 1024,
(select page_size from pragma_page_size where schema = ?1),
(select case auto_vacuum when 0 then 'None' when 1 then 'Full' else 'Incremental' end
  from pragma_auto_vacuum where schema = ?1),
(select upper(journal_mode) from pragma_journal_mode where schema = ?1),
case d.name when 'main' then (select user_version from pragma_user_version) end,
case d.name when 'main' then (select application_id from pragma_application_id) end,
(select foreign_keys from pragma_foreign_keys)
from pragma_database_list d where d.name = ?1"
);

/// A table's own pages and its indexes'; a virtual table keeps its rows
/// in tables of its own.
macro_rules! tables {
    ($order:literal) => {
        concat!(
            "select name, type, ncol, wr, strict, data, indexes, data + coalesce(indexes, 0) from (
  select t.name, t.type, t.ncol, t.wr, t.strict,
    (select sum(d.pgsize) / 1024 from dbstat(?1, 1) d where d.name = t.name) as data,
    (select sum(d.pgsize) / 1024 from dbstat(?1, 1) d
      join pragma_index_list(t.name, t.schema) i on d.name = i.name) as indexes
  from pragma_table_list t
  where t.schema = ?1 and t.type in ('table', 'virtual') and t.name not like 'sqlite\\_%' escape '\\'
)
",
            $order
        )
    };
}

const TABLES: &str = tables!("order by name");
const LARGEST_TABLES: &str = tables!("where data is not null order by 8 desc, name limit 20");

/// Kilobytes of tables, of indexes, and of the file's other pages.
const SPACE_USAGE: &str = concat!(
    "with i as (select x.name from pragma_table_list t join pragma_index_list(t.name, t.schema) x
  where t.schema = ?1),
d as (select name, pgsize from dbstat(?1, 1))
select (select sum(pgsize) from d where name not in (select name from i)) / 1024,
(select sum(pgsize) from d where name in (select name from i)) / 1024,
(",
    space!(),
    " - (select sum(pgsize) from d)) / 1024"
);

const TABLE_COLUMNS: &[(&str, Shown)] = &[
    ("Name", Text),
    ("Type", Text),
    ("Columns", Text),
    ("Without Rowid", Check),
    ("Strict", Check),
    ("Data", Kilobytes),
    ("Indexes", Kilobytes),
    ("Total", Kilobytes),
];

const PAGES: &[DatabasePage] = &[
    DatabasePage {
        title: "General",
        content: PageContent::Facts(&[
            (
                "",
                &[
                    ("Name", Text),
                    ("File", Text),
                    ("Encoding", Text),
                    ("SQLite version", Text),
                    ("Tables", Text),
                    ("Views", Text),
                    ("Indexes", Text),
                    ("Triggers", Text),
                ],
            ),
            (
                "Storage",
                &[
                    ("Size", Kilobytes),
                    ("Free", Kilobytes),
                    ("Page size", Text),
                    ("Auto vacuum", Text),
                    ("Journal mode", Text),
                ],
            ),
            (
                "Settings",
                &[
                    ("User version", Text),
                    ("Application ID", Text),
                    ("Foreign keys", Check),
                ],
            ),
        ]),
    },
    DatabasePage {
        title: "Tables",
        content: PageContent::Table(TABLE_COLUMNS),
    },
    DatabasePage {
        title: "Largest Tables",
        content: PageContent::Table(TABLE_COLUMNS),
    },
    DatabasePage {
        title: "Space Usage",
        content: PageContent::Usage(&[("Database", &["Tables", "Indexes", "Free"])]),
    },
];

pub fn pages(registered: &str, database: &str) -> DatabaseReads {
    DatabaseReads {
        pages: PAGES,
        run_in: registered.to_owned(),
        reads: [GENERAL, TABLES, LARGEST_TABLES, SPACE_USAGE]
            .map(|sql| (sql, vec![database.to_owned()]))
            .into(),
        local: Vec::new(),
    }
}
