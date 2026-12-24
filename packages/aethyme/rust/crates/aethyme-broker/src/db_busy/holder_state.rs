//! Per-connection tracking of the current write transaction.

use super::*;

/// Per-connection holder state shared by the hooks and the statement trace.
/// Dropped when the connection closes (rusqlite drops its hooks first), which
/// unregisters the trace and removes a record a transaction abandoned
/// mid-way would otherwise leave behind.
pub(super) struct HolderState {
    pub(super) path: PathBuf,
    /// The record written while this connection holds the write lock, and
    /// when it was taken.
    pub(super) held: Mutex<Option<(WriterHolder, Instant)>>,
    /// A statement is running: its commit is still ahead when the commit
    /// hook fires, and the trace callback that follows it releases.
    pub(super) statement_running: AtomicBool,
    pub(super) priority: lock_priority::LockPriority,
    /// The connection's `sqlite3*`, for the trace; 0 when none is registered.
    pub(super) db: usize,
}

impl HolderState {
    /// Before a statement runs: one that may take the write lock does so at
    /// an ordinary disk priority. Waiting for the lock sleeps, so a raise
    /// during the wait costs nobody anything.
    pub(super) fn before_statement(&self, may_write: bool) {
        self.statement_running.store(true, Ordering::Relaxed);
        if may_write {
            self.priority.raise();
        }
    }

    /// After each statement: a connection that now holds the write lock
    /// (`BEGIN IMMEDIATE` returned, or an implicit write is under way) records
    /// itself before it does anything else; one that no longer holds it has
    /// finished its commit and lets go of the record.
    pub(super) fn after_statement(&self) {
        self.statement_running.store(false, Ordering::Relaxed);
        if self.db == 0 {
            return;
        }
        // SAFETY: `db` is the open connection whose statement just finished;
        // the trace is unregistered before the connection closes.
        let state =
            unsafe { ffi::sqlite3_txn_state(self.db as *mut ffi::sqlite3, c"main".as_ptr()) };
        if state == TXN_WRITE {
            self.arm();
        } else {
            self.release(true);
        }
    }

    /// The commit hook runs before the commit writes and syncs anything. The
    /// statement that commits is still running, and [`Self::after_statement`]
    /// releases when it is done; only a commit made by resetting a statement
    /// (one whose rows were not read to the end) has no callback after it.
    pub(super) fn committing(&self) {
        if !self.statement_running.load(Ordering::Relaxed) {
            self.release(true);
        }
    }

    pub(super) fn arm(&self) {
        let Ok(mut held) = self.held.lock() else {
            return;
        };
        if held.is_some() {
            return;
        }
        self.priority.raise();
        let holder = WriterHolder {
            pid: std::process::id(),
            start: own_start(),
            command: process_command(),
            since_ms: crate::clock::epoch_ms(),
        };
        // Best effort: a failed record write must never fail the transaction.
        if write_holder(&self.path, &holder).is_err() {
            crate::phase_telemetry::add("broker_db_holder_record_failed", Duration::ZERO);
        }
        *held = Some((holder, Instant::now()));
    }
}
