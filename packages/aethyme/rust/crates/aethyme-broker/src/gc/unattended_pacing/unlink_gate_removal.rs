//! Gating and charging each unlink.

use super::*;

impl UnattendedPacer {
    /// Pay for `entries` Git deleted in one removal that took
    /// `removal_spent`. That duration is credited at the configured rate (so
    /// the average over removal plus wait never exceeds it) and the rest is
    /// slept off batch by batch, never at a disk-pressure-lifted rate.
    /// Pressure is sampled first, so a removal under memory pressure always
    /// waits it out (or stops the charge) even when the credit covers every
    /// entry; under load each batch waits at most [`LOAD_BATCH_WAIT`] and
    /// the charge goes on. A deadline that cuts the sleep short reports what
    /// is still owed.
    pub(super) fn charge_bulk(
        &mut self,
        entries: u64,
        removal_spent: Duration,
        deadline: Option<Instant>,
    ) -> BulkCharge {
        if entries == 0 {
            return BulkCharge::default();
        }
        if self.checked_wait(deadline, LOAD_BATCH_WAIT) == PressureVerdict::MemoryBackoff {
            return BulkCharge {
                memory_backoff: true,
                ..BulkCharge::default()
            };
        }
        self.bulk_charge_active = true;
        let limit = self.effective_limit();
        let credited = limit.map_or(entries, |limit| {
            let paid = removal_spent.as_millis().saturating_mul(u128::from(limit)) / 1_000;
            u64::try_from(paid).unwrap_or(u64::MAX).min(entries)
        });
        let to_charge = entries - credited;
        self.summary.entries_removed = self.summary.entries_removed.saturating_add(credited);
        let mut charged = 0;
        let mut memory_backoff = false;
        while charged < to_charge && deadline.is_none_or(|deadline| self.clock.now() < deadline) {
            // The charge pays for a deletion already made: it keeps the slot
            // that deletion took but never takes one.
            if !self.gate_unlink(deadline, false) {
                memory_backoff = deadline.is_none_or(|deadline| self.clock.now() < deadline);
                break;
            }
            self.after_unlink(0);
            charged += 1;
        }
        self.bulk_charge_active = false;
        let unpaid = match limit {
            Some(limit) if !memory_backoff && charged < to_charge => Duration::from_millis(
                (to_charge - charged).saturating_mul(1_000) / u64::from(limit.max(1)),
            ),
            _ => Duration::ZERO,
        };
        BulkCharge {
            charged,
            credited,
            memory_backoff,
            unpaid,
        }
    }

    /// Gate one unlink. `false` asks the caller to stop resumably, exactly as
    /// an expired deadline does; memory pressure does that, and so does the
    /// host deleter slot staying with another repository's worker through
    /// the bounded wait. Under load each batch waits at most
    /// [`LOAD_BATCH_WAIT`] and goes on.
    pub(crate) fn before_unlink(&mut self, deadline: Option<Instant>) -> bool {
        self.gate_unlink(deadline, true)
    }

    /// [`Self::before_unlink`]; `take_slot` is false for a charge, which
    /// pays for a deletion already made and takes no slot.
    pub(super) fn gate_unlink(&mut self, deadline: Option<Instant>, take_slot: bool) -> bool {
        // No unattended unlink without the slot, whatever the batch counter
        // says: one about to happen with no slot held starts a fresh batch
        // through the full gate (pressure check, then the slot).
        if take_slot && self.slot_required() && self.host_slot.is_none() && self.in_batch != 0 {
            self.settle_partial_batch(deadline);
        }
        if self.in_batch == 0 {
            if let Some(started) = self.batch_started.take() {
                self.pay_batch(started, deadline);
            }
            if take_slot {
                if self.enter_batch_deletion(deadline) != DeletionGate::Proceed {
                    return false;
                }
            } else {
                // A charge that has held the slot for the maximum hands it
                // over like a tree removal, and pays the rest without it if
                // another worker takes it: the deletion it pays for is over.
                if self.hand_over_if_held_too_long(deadline) {
                    // Busy is counted and the charge goes on without it.
                    self.take_host_slot(deadline, HOST_DELETER_ACQUIRE_WAIT);
                }
                if self.checked_wait(deadline, LOAD_BATCH_WAIT) == PressureVerdict::MemoryBackoff {
                    return false;
                }
            }
            self.batch_started = Some(self.clock.now());
        }
        self.in_batch += 1;
        if self.in_batch >= self.batch_entries {
            self.in_batch = 0;
        }
        true
    }

    pub(crate) fn after_unlink(&mut self, logical_bytes: u64) {
        self.summary.entries_removed = self.summary.entries_removed.saturating_add(1);
        self.summary.logical_bytes_removed = self
            .summary
            .logical_bytes_removed
            .saturating_add(logical_bytes);
    }
}
