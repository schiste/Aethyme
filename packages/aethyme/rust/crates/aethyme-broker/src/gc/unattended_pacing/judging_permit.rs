//! A permit to judge on a busy host.

use super::*;

/// One of the host-wide judging permits, held until dropped.
pub(crate) struct JudgingPermit {
    pub(super) _lock: Option<crate::file_lock::ExclusiveFileLock>,
}

/// Take a host-wide judging permit on the installed pacer, waiting at most
/// [`HOST_JUDGING_PERMIT_WAIT`]. `None` when every permit stayed taken: the
/// caller ends its slice with a short retry. Without a pacer, or with no
/// host directory, judging is not bounded and a permit is always granted.
pub(crate) fn take_judging_permit() -> Option<JudgingPermit> {
    with_active_gate(Some(JudgingPermit { _lock: None }), None, |pacer| {
        pacer
            .take_judging_permit()
            .ok()
            .map(|lock| JudgingPermit { _lock: lock })
    })
}
