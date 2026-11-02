//! What the compares read one side through: the app's connections, or the
//! service's own as `wds` holds them.

use std::cell::RefCell;

use futures::FutureExt;
use futures::future::LocalBoxFuture;
use wds_catalog::Row;
use wds_catalog::scripts::Reads;
use wds_jdbc::ResultTable;
use wds_servers::ServerId;

use crate::Connections;

pub type Pending<T> = LocalBoxFuture<'static, Result<T, String>>;

/// One server's reads, each started when asked and run on its session.
pub trait Reader {
    /// Each query's rows, run in `database`.
    fn rows(&mut self, database: &str, reads: Reads) -> Pending<Vec<Vec<Row>>>;
    /// A query's first result set, with its columns, at most `max_rows`.
    fn table(
        &mut self,
        database: &str,
        sql: String,
        max_rows: Option<usize>,
    ) -> Pending<ResultTable>;
}

/// `server`'s reads through `connections`, which other readers share.
pub struct On<'a> {
    pub connections: &'a RefCell<Connections>,
    pub server: ServerId,
}

impl Reader for On<'_> {
    fn rows(&mut self, database: &str, reads: Reads) -> Pending<Vec<Vec<Row>>> {
        let mut connections = self.connections.borrow_mut();
        connections
            .query_all(&self.server, database, reads)
            .boxed_local()
    }

    fn table(
        &mut self,
        database: &str,
        sql: String,
        max_rows: Option<usize>,
    ) -> Pending<ResultTable> {
        let mut connections = self.connections.borrow_mut();
        connections
            .query_table(&self.server, database, sql, max_rows)
            .boxed_local()
    }
}
