//! Entering a batch of deletions.

use super::*;

impl UnattendedPacer {
    /// The gate before one batch of tree-removal unlinks. The pressure check
    /// runs first, with the slot given back before any wait; then the slot
    /// is taken (or kept from the last batch). When taking it meant waiting,
    /// memory pressure is sampled again, so the check stays immediately
    /// before the deletion; elevated, the slot goes back and the pressure is
    /// waited out without it. A slot held for [`HOST_DELETER_MAX_HOLD`] is
    /// handed over first.
    pub(super) fn enter_batch_deletion(&mut self, deadline: Option<Instant>) -> DeletionGate {
        self.hand_over_if_held_too_long(deadline);
        if self.host_busy_this_pass && self.host_slot.is_none() {
            return DeletionGate::HostDeleterBusy;
        }
        loop {
            if self.checked_wait(deadline, LOAD_BATCH_WAIT) == PressureVerdict::MemoryBackoff {
                return DeletionGate::MemoryBackoff;
            }
            match self.take_host_slot(deadline, HOST_DELETER_ACQUIRE_WAIT) {
                SlotTake::Busy => {
                    self.host_busy_this_pass = true;
                    return DeletionGate::HostDeleterBusy;
                }
                SlotTake::AfterWait if self.pressure.sample().memory_elevated == Some(true) => {
                    self.release_host_slot();
                }
                _ => return DeletionGate::Proceed,
            }
        }
    }

    /// The gate right before Git removes a whole checkout, with the
    /// repository's GC lock held: take the slot within the bounded wait and
    /// sample memory pressure once it is held. Nothing here waits out
    /// pressure (that would hold the GC lock); the slice's own check before
    /// its next pass does, with nothing held.
    pub(super) fn enter_deletion_now(&mut self) -> DeletionGate {
        let gate = match self.take_host_slot(None, HOST_DELETER_ACQUIRE_WAIT) {
            SlotTake::Busy => DeletionGate::HostDeleterBusy,
            SlotTake::Unserialised
            | SlotTake::AlreadyHeld
            | SlotTake::AtOnce
            | SlotTake::AfterWait => {
                if self.pressure.sample().memory_elevated == Some(true) {
                    self.summary.pressure_yields = self.summary.pressure_yields.saturating_add(1);
                    self.release_host_slot();
                    DeletionGate::MemoryBackoff
                } else {
                    DeletionGate::Proceed
                }
            }
        };
        if gate != DeletionGate::Proceed {
            self.deletion_refusal = Some(gate);
        }
        gate
    }
}
