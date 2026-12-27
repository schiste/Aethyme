//! Taking the host deleter slot and ending a deletion.

use super::*;

impl UnattendedPacer {
    /// Take the single-deleter slot unless already held, waiting at most
    /// [`HOST_DELETER_ACQUIRE_WAIT`] (or `wait` when given), never past
    /// `deadline`.
    pub(super) fn take_host_slot(&mut self, deadline: Option<Instant>, wait: Duration) -> SlotTake {
        if self.host_slot.is_some() {
            return SlotTake::AlreadyHeld;
        }
        let wait = cap_to_deadline(wait, self.clock.now(), deadline);
        let directory = self.host_directory.as_deref();
        let clock = &mut self.clock;
        let Some(directory) = directory else {
            return SlotTake::Unserialised;
        };
        let (slot, waited) = super::super::wait_for_host_deleter_slot(
            Some(directory),
            wait,
            HOST_DELETER_ACQUIRE_POLL,
            |step| clock.sleep(step),
        );
        self.host_lock_waited += waited;
        match slot {
            super::super::HostDeleterSlot::Held(lock) => {
                // A transient open error no longer serialises nothing for
                // the rest of the run: the next successful take ends it.
                if self.host_slot_unavailable {
                    self.host_slot_unavailable = false;
                    self.summary.host_slot_recovered =
                        self.summary.host_slot_recovered.saturating_add(1);
                }
                self.host_slot = Some((lock, self.clock.now()));
                self.summary.host_slot_acquisitions =
                    self.summary.host_slot_acquisitions.saturating_add(1);
                if waited.is_zero() {
                    SlotTake::AtOnce
                } else {
                    SlotTake::AfterWait
                }
            }
            super::super::HostDeleterSlot::Unavailable => {
                if !self.host_slot_unavailable {
                    self.host_slot_unavailable = true;
                    self.summary.host_slot_unavailable =
                        self.summary.host_slot_unavailable.saturating_add(1);
                }
                SlotTake::Unserialised
            }
            super::super::HostDeleterSlot::Busy => {
                self.summary.host_slot_busy = self.summary.host_slot_busy.saturating_add(1);
                SlotTake::Busy
            }
        }
    }

    /// Whether an unlink must hold the slot: a host directory serialises
    /// deletion here and has not proved unusable this run.
    pub(super) fn slot_required(&self) -> bool {
        self.host_directory.is_some() && !self.host_slot_unavailable
    }

    /// End a deletion: pay the partial batch it was in (with the slot still
    /// held, so the limiter's sleep stays the machine's one deleter's), start
    /// the next deletion on a fresh batch, and give the slot back unless a
    /// lane pins it. Without a held slot nothing changes, as before.
    pub(super) fn end_deletion(&mut self) {
        if self.host_slot.is_none() || self.host_slot_pins > 0 {
            return;
        }
        self.settle_partial_batch(None);
        self.release_host_slot();
    }

    /// Pay the current batch's share of the bucket for the entries it has
    /// so far, and start the next unlink on a fresh batch.
    pub(super) fn settle_partial_batch(&mut self, deadline: Option<Instant>) {
        if let Some(started) = self.batch_started.take() {
            self.pay_entries(started, self.in_batch, deadline);
        }
        self.in_batch = 0;
    }
}
