//! MySQL's and MariaDB's Database Properties.

use crate::forms::{DatabasePage, DatabaseReads, PageContent, Shown};

use Shown::{Kilobytes, Text};

const GENERAL: &str = "\
select s.schema_name, s.default_character_set_name, s.default_collation_name,
(select count(*) from information_schema.tables t
where t.table_schema = s.schema_name and t.table_type in ('BASE TABLE', 'SYSTEM VERSIONED')),
(select count(*) from information_schema.views v where v.table_schema = s.schema_name),
(select sum(t.data_length + t.index_length) div 1024 from information_schema.tables t
where t.table_schema = s.schema_name)
from information_schema.schemata s
where s.schema_name = ?";

const PAGES: &[DatabasePage] = &[DatabasePage {
    title: "General",
    content: PageContent::Facts(&[(
        "",
        &[
            ("Name", Text),
            ("Character set", Text),
            ("Collation", Text),
            ("Tables", Text),
            ("Views", Text),
            ("Size", Kilobytes),
        ],
    )]),
}];

pub fn pages(registered: &str, database: &str) -> DatabaseReads {
    DatabaseReads {
        pages: PAGES,
        run_in: registered.to_owned(),
        reads: vec![(GENERAL, vec![database.to_owned()])],
    }
}
