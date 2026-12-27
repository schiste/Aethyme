//! Releasing and ensuring the host deleter slot.

use super::*;

/// Releases the host deleter slot when dropped: a slice holds one so the
/// slot never outlives it, whatever exit it takes.
pub(crate) struct HostDeleterSlotRelease;

impl Drop for HostDeleterSlotRelease {
    fn drop(&mut self) {
        release_host_deleter_slot();
    }
}

/// Whether the installed pacer holds the host deleter slot.
#[cfg(test)]
pub(crate) fn host_deleter_slot_held() -> bool {
    with_active(false, |pacer| pacer.host_slot.is_some())
}

/// Before an unlink outside the batch gate (a tree's own root and its
/// witness): take the slot within the bounded wait unless already held.
/// `false` means another worker kept it and the unlink must wait for a
/// later pass. Without a pacer it is always `true`.
pub(crate) fn ensure_host_deleter_slot(deadline: Option<Instant>) -> bool {
    with_active_gate(true, false, |pacer| {
        if pacer.host_busy_this_pass && pacer.host_slot.is_none() {
            return false;
        }
        match pacer.take_host_slot(deadline, HOST_DELETER_ACQUIRE_WAIT) {
            SlotTake::Busy => {
                pacer.host_busy_this_pass = true;
                false
            }
            // Newly taken: memory pressure is read right before the unlink.
            // Elevated, the slot goes back and the tree waits for a later
            // pass (resumably), never holding the slot through the wait.
            SlotTake::AtOnce | SlotTake::AfterWait => {
                if pacer.pressure.sample().memory_elevated == Some(true) {
                    pacer.summary.pressure_yields = pacer.summary.pressure_yields.saturating_add(1);
                    pacer.end_deletion();
                    false
                } else {
                    true
                }
            }
            SlotTake::AlreadyHeld | SlotTake::Unserialised => true,
        }
    })
}
