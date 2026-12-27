//! Scopes that hold the slot across a tree.

use super::*;

/// A tree removal's hold on the host deleter slot: whatever the removal
/// took is given back when it returns. A slot already held when it began
/// (a pinned lane's) stays.
pub(crate) struct TreeRemovalSlotScope {
    pub(super) held_before: bool,
}

impl TreeRemovalSlotScope {
    pub(crate) fn enter() -> Self {
        // A removal that starts with no slot held starts on a fresh batch,
        // so its first unlink goes through the full gate; that is also where
        // a host directory that failed earlier in the run gets another try.
        let held_before = with_active(false, |pacer| {
            if pacer.host_slot.is_none() && pacer.host_directory.is_some() {
                pacer.settle_partial_batch(None);
            }
            pacer.host_slot.is_some()
        });
        Self { held_before }
    }
}

impl Drop for TreeRemovalSlotScope {
    fn drop(&mut self) {
        if !self.held_before {
            release_host_deleter_slot();
        }
    }
}

/// A lane's pin on the host deleter slot: held, and kept through pressure
/// waits and hand-overs, until dropped.
pub(crate) struct HostDeleterPin {
    pub(super) pinned: bool,
}

impl Drop for HostDeleterPin {
    fn drop(&mut self) {
        if self.pinned {
            with_active((), |pacer| {
                pacer.host_slot_pins = pacer.host_slot_pins.saturating_sub(1);
                pacer.end_deletion();
            });
        }
    }
}
