//! Waiting for a pooled slot.

use super::*;

impl ExactTreeVerificationSlot {
    /// Let a caller leave the wait upon discovering that its pending work
    /// has been claimed elsewhere. The observer first runs only when every
    /// slot is busy. Reporting remains on the original heartbeat cadence.
    ///
    /// A new arrival defers to every live [`SlotReservation`] of the pool: it
    /// takes a free slot only while more slots are free than gates holding a
    /// reservation, so a gate that already holds its host resources and is
    /// waiting for a slot again gets the next one first.
    pub(crate) fn acquire_pooled_until(
        main_root: &Path,
        namespace: &str,
        size: usize,
        root_plan: &crate::WorktreeRootPlan,
        report_every: Duration,
        on_busy: &mut dyn FnMut(Duration, bool) -> bool,
    ) -> Result<Option<Self>, BrokerOpError> {
        Self::acquire_pooled_in_turn(
            main_root,
            namespace,
            size,
            root_plan,
            report_every,
            None,
            on_busy,
        )
    }

    /// [`Self::acquire_pooled_until`] for a holder of `reservation`, which
    /// defers only to reservations made before it, so re-acquirers take slots
    /// in the order they reserved them and ahead of every new arrival.
    pub(crate) fn acquire_pooled_reserved(
        main_root: &Path,
        namespace: &str,
        size: usize,
        root_plan: &crate::WorktreeRootPlan,
        report_every: Duration,
        reservation: &SlotReservation,
        on_busy: &mut dyn FnMut(Duration, bool) -> bool,
    ) -> Result<Option<Self>, BrokerOpError> {
        Self::acquire_pooled_in_turn(
            main_root,
            namespace,
            size,
            root_plan,
            report_every,
            Some(reservation),
            on_busy,
        )
    }

    fn acquire_pooled_in_turn(
        main_root: &Path,
        namespace: &str,
        size: usize,
        root_plan: &crate::WorktreeRootPlan,
        report_every: Duration,
        reservation: Option<&SlotReservation>,
        on_busy: &mut dyn FnMut(Duration, bool) -> bool,
    ) -> Result<Option<Self>, BrokerOpError> {
        let reservations = slot_reservations_directory(main_root, namespace);
        let own = reservation.map(|reservation| reservation.name.as_str());
        let placements = (0..size.max(1))
            .map(|index| {
                let name = if index == 0 {
                    namespace.to_string()
                } else {
                    format!("{namespace}-{index}")
                };
                plan_slot_placement_with_worktree_root_plan(main_root, &name, root_plan)
            })
            .collect::<Vec<_>>();
        let started = std::time::Instant::now();
        let mut next_report = Duration::ZERO;
        let mut deferred = false;
        loop {
            let ahead = live_slot_reservations_ahead(&reservations, own);
            match Self::try_acquire_beyond(main_root, &placements, ahead)? {
                SlotProbe::Acquired(slot) => {
                    if deferred {
                        crate::phase_telemetry::add(
                            "verification_slot_deferred_to_reservation",
                            started.elapsed(),
                        );
                    }
                    return Ok(Some(slot));
                }
                SlotProbe::Deferred => deferred = true,
                SlotProbe::Busy => {}
            }
            let waited = started.elapsed();
            let report = waited >= next_report;
            if report {
                next_report = waited.saturating_add(report_every);
            }
            if on_busy(waited, report) {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}
