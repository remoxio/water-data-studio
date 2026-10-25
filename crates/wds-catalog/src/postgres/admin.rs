//! PostgreSQL's database tasks: a database refusing connections is as good
//! as offline, and VACUUM FULL rewrites its tables, giving their free
//! space back.

use super::Postgres;
use super::ddl::name;
use crate::Quote;
use crate::admin::{Admin, Tasks, literal};

const SESSIONS: &str = "\
select count(*) from pg_catalog.pg_stat_activity
where datname = ? and pid <> pg_catalog.pg_backend_pid()";

impl Admin for Postgres {
    fn tasks(&self) -> Tasks {
        Tasks {
            offline: true,
            shrink_database: true,
            ..Tasks::default()
        }
    }

    fn sessions(&self) -> &'static str {
        SESSIONS
    }

    fn take_offline(&self, database: &str, close: bool, quote: Quote) -> Vec<String> {
        let mut statements = vec![format!(
            "ALTER DATABASE {} ALLOW_CONNECTIONS false",
            name(database, quote)
        )];
        if close {
            statements.push(format!(
                "SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity \
                 WHERE datname = {} AND pid <> pg_catalog.pg_backend_pid()",
                literal(database)
            ));
        }
        statements
    }

    fn bring_online(&self, database: &str, quote: Quote) -> Vec<String> {
        vec![format!(
            "ALTER DATABASE {} ALLOW_CONNECTIONS true",
            name(database, quote)
        )]
    }

    fn shrink_database(&self, _: &str, _: Option<u8>, _: Quote) -> Vec<String> {
        vec!["VACUUM FULL".into()]
    }
}

#[cfg(test)]
mod tests {
    use crate::Quote;
    use crate::admin::Admin;
    use crate::postgres::Postgres;

    #[test]
    fn offline_refuses_connections() {
        assert_eq!(
            Postgres.take_offline("Sales", true, Quote::Needed),
            [
                "ALTER DATABASE \"Sales\" ALLOW_CONNECTIONS false",
                "SELECT pg_catalog.pg_terminate_backend(pid) FROM pg_catalog.pg_stat_activity \
                 WHERE datname = 'Sales' AND pid <> pg_catalog.pg_backend_pid()",
            ]
        );
        assert_eq!(
            Postgres.bring_online("sales", Quote::Needed),
            ["ALTER DATABASE sales ALLOW_CONNECTIONS true"]
        );
    }
}
