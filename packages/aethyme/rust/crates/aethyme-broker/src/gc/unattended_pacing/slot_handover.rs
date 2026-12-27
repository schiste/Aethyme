//! Handing the slot over and releasing it.

use super::*;

impl UnattendedPacer {
    /// Hand a slot held for [`HOST_DELETER_MAX_HOLD`] over: give it back and
    /// leave it free for [`HOST_DELETER_HANDOFF`]. `true` when it did.
    pub(super) fn hand_over_if_held_too_long(&mut self, deadline: Option<Instant>) -> bool {
        let held_too_long = self.host_slot_pins == 0
            && self.host_slot.as_ref().is_some_and(|(_, since)| {
                self.clock.now().saturating_duration_since(*since) >= HOST_DELETER_MAX_HOLD
            });
        if !held_too_long {
            return false;
        }
        self.release_host_slot();
        let pause = cap_to_deadline(HOST_DELETER_HANDOFF, self.clock.now(), deadline);
        self.clock.sleep(pause);
        true
    }

    /// Give the slot back, unless a lane pins it.
    pub(super) fn release_host_slot(&mut self) {
        if self.host_slot_pins > 0 {
            return;
        }
        if let Some((lock, since)) = self.host_slot.take() {
            self.host_slot_held += self.clock.now().saturating_duration_since(since);
            drop(lock);
        }
    }

    /// Sleep `duration`, counting it against the slot's hold when held.
    pub(super) fn sleep_noting_slot(&mut self, duration: Duration) {
        self.clock.sleep(duration);
        if self.host_slot.is_some() {
            self.host_slot_slept += duration;
        }
    }
}
