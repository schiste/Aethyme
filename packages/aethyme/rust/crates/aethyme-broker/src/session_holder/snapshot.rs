//! Taking one process-table snapshot.

use super::*;

impl ProcessRow {
    pub(super) fn args(&self, pid: i64) -> &str {
        self.args
            .get_or_init(|| native_process_args(pid, &self.comm))
    }
}

impl ProcessTableObservation {
    pub(crate) fn into_table(self) -> Option<ProcessTable> {
        match self {
            Self::Complete(table) => Some(table),
            Self::Denied | Self::Failed => None,
        }
    }
}

impl ProcessTable {
    /// Snapshot the host's process table, or `None` when the complete
    /// observation is unavailable. Never parse a timed-out or truncated prefix.
    pub fn snapshot() -> Option<Self> {
        Self::observe().into_table()
    }

    /// Every listed process id.
    pub(crate) fn pids(&self) -> impl Iterator<Item = i64> + '_ {
        self.rows.keys().copied()
    }
}
