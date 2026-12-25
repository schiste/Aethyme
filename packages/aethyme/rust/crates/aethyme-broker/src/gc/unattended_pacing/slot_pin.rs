//! Pinning the host deleter slot.

use super::*;

/// Pin the host deleter slot for a whole lane that deletes through paths
/// with no per-deletion gate (session retirement, checkout archives, the
/// requested checkout cleanup), waiting at most [`HOST_DELETER_PIN_WAIT`].
/// `None` when another repository's worker kept it through the wait.
/// Without a pacer it pins nothing and always succeeds.
pub(crate) fn pin_host_deleter_slot() -> Option<HostDeleterPin> {
    pin_host_deleter_slot_within(HOST_DELETER_PIN_WAIT)
}

/// [`pin_host_deleter_slot`] with the short wait one deletion gets
/// ([`HOST_DELETER_ACQUIRE_WAIT`]), for a step taken with its
/// repository's GC lock held.
pub(crate) fn pin_host_deleter_slot_briefly() -> Option<HostDeleterPin> {
    pin_host_deleter_slot_within(HOST_DELETER_ACQUIRE_WAIT)
}

pub(super) fn pin_host_deleter_slot_within(wait: Duration) -> Option<HostDeleterPin> {
    with_active_gate(Some(HostDeleterPin { pinned: false }), None, |pacer| {
        if pacer.take_host_slot(None, wait) == SlotTake::Busy {
            return None;
        }
        pacer.host_slot_pins = pacer.host_slot_pins.saturating_add(1);
        Some(HostDeleterPin { pinned: true })
    })
}
