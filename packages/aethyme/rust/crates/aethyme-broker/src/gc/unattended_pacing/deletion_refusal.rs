//! Why a deletion was refused, and the slot's state.

use super::*;

/// What a deletion gate answers when the installed pacer is already
/// borrowed: refused, as if another worker held the slot.
pub(super) const BORROWED_REFUSAL: DeletionGate = DeletionGate::HostDeleterBusy;

thread_local! {
    pub(super) static BORROWED_DELETION_REFUSAL: std::cell::Cell<Option<DeletionGate>> =
        const { std::cell::Cell::new(None) };
}

/// Why the last [`enter_unattended_deletion`] refused, once; `None` when it
/// did not (or no pacer is installed).
pub(crate) fn take_deletion_refusal() -> Option<DeletionGate> {
    let borrowed = BORROWED_DELETION_REFUSAL.with(std::cell::Cell::take);
    with_active(None, |pacer| pacer.deletion_refusal.take()).or(borrowed)
}

/// Give the host deleter slot back, unless a lane pins it. A no-op when it
/// is not held or no pacer is installed.
pub(crate) fn release_host_deleter_slot() {
    with_active((), UnattendedPacer::end_deletion);
}

/// Start a new pass for the sticky busy refusal of tree-removal batches.
pub(crate) fn clear_host_deleter_busy() {
    with_active((), |pacer| pacer.host_busy_this_pass = false);
}

/// Whether a tree removal found the slot with another worker in this pass.
pub(crate) fn host_deleter_busy_this_pass() -> bool {
    with_active(false, |pacer| pacer.host_busy_this_pass)
}
