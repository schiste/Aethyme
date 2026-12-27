//! Handing the slot over between gates.

use super::*;

impl crate::gates::VerificationSlotHandoff for PooledSlotHandoff<'_> {
    fn requeue_limit(&self) -> u32 {
        self.requeue_limit
    }

    fn release(&self, store: &crate::BrokerStore) {
        let Some(slot) = self.slot.borrow_mut().take() else {
            return;
        };
        // One rename into the trash when possible; dropping the slot then
        // finds nothing left to remove and releases its lock at once.
        // Otherwise dropping it removes its checkout and then its lock, so
        // the next holder starts from an empty directory either way.
        if let Some(trash) = self.trash {
            trash(store, slot.path());
        }
        drop(slot);
        self.releases.set(self.releases.get() + 1);
    }

    fn reacquire(&self, keepalive: &mut dyn FnMut()) -> Result<Option<GitRepo>, BrokerOpError> {
        // Without a reservation (its directory unwritable) the wait still
        // works, as an ordinary arrival.
        let reservation = {
            let _span = crate::phase_telemetry::span("gate_slot_reservation");
            SlotReservation::create(self.main_root, self.namespace)
        };
        if reservation.is_err() {
            crate::phase_telemetry::add("gate_slot_reservation_unavailable", Duration::ZERO);
        }
        let mut on_busy = |waited: Duration, report: bool| {
            keepalive();
            if report && let Some(progress) = self.progress {
                progress.report_slot_wait(self.main_root, waited);
            }
            waited >= self.hold_bound
        };
        let slot = match &reservation {
            Ok(reservation) => ExactTreeVerificationSlot::acquire_pooled_reserved(
                self.main_root,
                self.namespace,
                self.size,
                self.root_plan,
                crate::gates::heartbeat_interval(),
                reservation,
                &mut on_busy,
            )?,
            Err(_) => ExactTreeVerificationSlot::acquire_pooled_until(
                self.main_root,
                self.namespace,
                self.size,
                self.root_plan,
                crate::gates::heartbeat_interval(),
                &mut on_busy,
            )?,
        };
        drop(reservation);
        let Some(mut slot) = slot else {
            return Ok(None);
        };
        let repository = GitRepo::discover(self.main_root)?;
        let checkout = slot.materialize(&repository, self.commit);
        // Held even when materializing failed, so the caller cleans it up.
        **self.slot.borrow_mut() = Some(slot);
        self.reacquires.set(self.reacquires.get() + 1);
        checkout.map(Some)
    }
}
