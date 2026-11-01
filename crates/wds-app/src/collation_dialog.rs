//! Picks a column's collation from the server's, searching by name.

use gpui_kit::*;

use crate::connections::Connections;
use crate::pick_dialog::{self, Pick};
use crate::servers::ServerId;

/// `done` gets the collation picked, empty for the database's.
#[allow(clippy::too_many_arguments)]
pub fn open(
    servers: WeakEntity<Connections>,
    server: &ServerId,
    database: &str,
    sql: &'static str,
    current: &str,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(String, &mut Window, &mut App) + 'static,
) {
    let Ok(read) = servers.update(cx, |servers, _| {
        servers.query_all(server, database, vec![(sql, vec![])])
    }) else {
        return;
    };
    let names = async move {
        let rows = read.await?;
        Ok(rows[0]
            .iter()
            .map(|row| row.first().cloned().flatten().unwrap_or_default().into())
            .collect())
    };
    let pick = Pick {
        title: "Collation",
        // The database's own collation: the column names none.
        none: Some("<Default>"),
        current: current.to_owned(),
    };
    pick_dialog::open(pick, names, window, cx, done);
}
