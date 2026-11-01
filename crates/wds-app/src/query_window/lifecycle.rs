//! A Query Analyzer's connection as it goes, apart from the view: whether
//! statements commit as they end, the transaction they leave open, and the
//! generation that tells an answer for the connection as it is from one an
//! older connection sent.

/// Taken when something is asked; see [`Lifecycle::current`] and
/// [`Lifecycle::same_server`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ticket {
    connection: u64,
    server: u64,
}

#[derive(Debug)]
pub(super) struct Lifecycle {
    /// Counts the connections: a new database or server, or one closed.
    connection: u64,
    /// Counts the servers the window ran on.
    server: u64,
    auto_commit: bool,
    /// Something ran since the last Commit or Rollback, auto commit off.
    transaction: bool,
}

impl Lifecycle {
    pub fn new() -> Self {
        Self {
            connection: 0,
            server: 0,
            auto_commit: true,
            transaction: false,
        }
    }

    pub fn ticket(&self) -> Ticket {
        Ticket {
            connection: self.connection,
            server: self.server,
        }
    }

    /// Whether what was asked of the connection with `ticket` still answers
    /// for it: not once it moved.
    pub fn current(&self, ticket: Ticket) -> bool {
        ticket.connection == self.connection
    }

    /// Whether what was asked of the server, as its databases, still
    /// answers for the window: not once it switched servers.
    pub fn same_server(&self, ticket: Ticket) -> bool {
        ticket.server == self.server
    }

    /// The connection is closed, or the next run is on another database:
    /// the transaction is gone, and the connection's answers are stale.
    pub fn moved(&mut self) {
        self.connection += 1;
        self.transaction = false;
    }

    /// The window runs on another server: the old one's answers are stale.
    pub fn switched(&mut self) {
        self.moved();
        self.server += 1;
    }

    pub fn auto_commit(&self) -> bool {
        self.auto_commit
    }

    pub fn transaction(&self) -> bool {
        self.transaction
    }

    /// Only with no transaction open; whether it changed.
    pub fn set_auto_commit(&mut self, on: bool) -> bool {
        if self.transaction {
            return false;
        }
        self.auto_commit = on;
        true
    }

    /// A run ended. `fresh`: it connected anew; `open`: its connection is
    /// still there. True when a transaction it ran on was lost.
    pub fn ran(&mut self, fresh: bool, open: bool) -> bool {
        let lost = self.transaction && fresh;
        self.transaction = !self.auto_commit && open;
        lost
    }

    /// Statements joined the open transaction outside a run, as a grid's
    /// changes do.
    pub fn joined(&mut self) {
        if !self.auto_commit {
            self.transaction = true;
        }
    }

    /// Commit or Rollback ended the transaction, or, failing, closed the
    /// connection with it.
    pub fn ended(&mut self) {
        self.transaction = false;
    }
}

#[cfg(test)]
mod tests {
    use super::Lifecycle;

    /// An answer asked for before the window moved to another server or
    /// database, or before its connection closed, is not applied.
    #[test]
    fn answers_from_before_a_move_are_stale() {
        let mut state = Lifecycle::new();
        let asked = state.ticket();
        assert!(state.current(asked) && state.same_server(asked));
        state.moved();
        assert!(!state.current(asked));
        assert!(
            state.same_server(asked),
            "another database, the same server"
        );
        assert!(state.current(state.ticket()));

        let asked = state.ticket();
        state.switched();
        assert!(!state.current(asked) && !state.same_server(asked));
    }

    #[test]
    fn transactions_follow_runs_and_ends() {
        let mut state = Lifecycle::new();
        assert!(!state.ran(true, true));
        assert!(!state.transaction(), "auto commit keeps none open");

        assert!(state.set_auto_commit(false));
        assert!(!state.ran(false, true));
        assert!(state.transaction());
        assert!(!state.set_auto_commit(true), "not with one open");

        // Connected anew: the open one was lost.
        assert!(state.ran(true, true));
        assert!(state.transaction());
        state.ended();
        assert!(!state.transaction());

        state.ran(false, true);
        state.moved();
        assert!(!state.transaction(), "moving closes it");

        state.ran(false, false);
        assert!(!state.transaction(), "a lost connection keeps none");
        state.joined();
        assert!(state.transaction());
        state.ended();
        assert!(state.set_auto_commit(true));
        state.joined();
        assert!(!state.transaction());
    }
}
