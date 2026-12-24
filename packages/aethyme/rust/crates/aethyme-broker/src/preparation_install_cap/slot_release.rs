//! Releasing a slot and refusing one.

use super::*;

pub(super) fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl InstallSlot {
    /// Release the lease now.
    pub(crate) fn release(mut self) {
        self.release_inner();
    }

    pub(super) fn release_inner(&mut self) {
        if let (Some(coordinator), Some(grant)) = (self.coordinator.as_mut(), self.grant.take()) {
            crate::warn_unrecorded(
                "release the preparation install slot",
                coordinator.release(
                    &grant.lease.lease_id,
                    grant.lease.generation,
                    &grant.ownership_token,
                ),
            );
        }
    }
}

/// Why no install slot was granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallSlotRefusal {
    pub(crate) limit: u32,
    pub(crate) holders: usize,
    pub(crate) waited_ms: u64,
    pub(crate) timed_out: bool,
    pub(crate) reason: String,
}

impl InstallSlotRefusal {
    pub(crate) fn next_action(&self, session_id: i64) -> String {
        if self.timed_out {
            format!(
                "retry `aethyme broker submit prepare --session {session_id} --wait <longer>` once one of the {} running install(s) finishes, or raise `[installs] max_concurrent` (now {}) in <host state>/{INSTALL_CAP_FILE}; `aethyme broker advanced resources list` shows the holders",
                self.holders, self.limit
            )
        } else {
            format!(
                "the install pool refused this request without a wait that could help ({}); inspect `aethyme broker advanced resources list` and reconcile any stranded install lease, then retry `aethyme broker submit prepare --session {session_id}`",
                self.reason
            )
        }
    }
}
