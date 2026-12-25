//! What one pass shares across the verdicts it reaches.

use super::*;

/// Reuse one process-table observation during planning, but take it lazily:
/// most closed checkouts have no retained lease rows to classify. Apply gives
/// each candidate its own fresh instance under the lifecycle claim.
#[derive(Default)]
pub(super) struct LeaseProcessTableSnapshot {
    pub(super) snapshot: Option<Option<crate::session_holder::ProcessTable>>,
}

impl LeaseProcessTableSnapshot {
    pub(super) fn get_or_snapshot(&mut self) -> Option<&crate::session_holder::ProcessTable> {
        self.snapshot
            .get_or_insert_with(crate::session_holder::ProcessTable::snapshot)
            .as_ref()
    }
}

pub(super) struct AutoCleanupVerdictOptions<'a> {
    pub(super) deep: bool,
    pub(super) deadline: Option<Instant>,
    pub(super) selected: Option<&'a ContainmentProof>,
    pub(super) lease_process_table: &'a mut LeaseProcessTableSnapshot,
    pub(super) gate_witnesses: &'a mut GateWitnessSnapshot,
    /// Selection only: the open sessions and their resolved paths the pass
    /// already read, instead of resolving every open session's path again
    /// for each candidate. Apply passes `None` and reads them fresh.
    pub(super) live_index: Option<(&'a [Session], &'a [ResolvedWorktreePath])>,
}
