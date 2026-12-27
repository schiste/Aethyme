//! Removal to get back under the checkout limit.

use super::*;

impl Broker {
    /// The removal lane alone, for `broker start` at the linked-checkout
    /// limit: no retirement (it frees no slot now), the whole `budget` for
    /// selecting and removing closed checkouts. Waits up to `lock_wait` for
    /// a GC lock another maintenance pass holds instead of giving up at
    /// once; `None` when it stays held.
    /// `max_removals` caps the selection (`None`: the usual per-pass cap).
    /// `bound_revalidation` makes revalidation honor the budget too (see
    /// [`AutoCleanupPlan`]); Git's removal of a checkout already started is
    /// never interrupted. `selection` names the lanes selection runs: the
    /// background worker's steady removal (no capacity pressure) passes
    /// [`RemovalSelection::Steady`]; every other caller lets the capacity
    /// probe decide.
    pub(crate) fn auto_cleanup_for_checkout_capacity(
        &mut self,
        lock_wait: Duration,
        budget: Duration,
        max_removals: Option<usize>,
        bound_revalidation: bool,
        selection: RemovalSelection,
    ) -> Result<Option<AutoCleanupReport>, BrokerOpError> {
        let waiting_since = Instant::now();
        // While it waits it says so: the background worker yields the GC
        // lock to a waiting foreground command instead of taking it again.
        let _lock = match crate::gc::GcLock::acquire_waiting(self.main_root(), lock_wait) {
            Ok(lock) => lock,
            Err(BrokerOpError::GcLocked { .. }) => {
                crate::phase_telemetry::add(
                    "checkout_capacity_cleanup_lock_busy",
                    waiting_since.elapsed(),
                );
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let started = Instant::now();
        let deadline = started + budget;
        let selection_deadline = lane_deadline(started, Some(deadline), REMOVAL_SELECTION_SHARE);
        let mut plan = {
            let _span = crate::phase_telemetry::span("auto_cleanup_removal_lane");
            self.auto_cleanup_plan_selecting(
                selection_deadline,
                max_removals.unwrap_or(AUTO_CLEANUP_MAX_SELECTED_PER_PASS),
                selection,
            )?
        };
        // Revalidation and removal may use the whole budget.
        plan.deadline = Some(deadline);
        plan.bound_revalidation = bound_revalidation;
        let planned = plan.report.lanes.unwrap_or_default();
        plan.report.lanes = Some(AutoCleanupLanes {
            capacity_pressure: selection == RemovalSelection::Probe,
            removal_budget_ms: duration_ms(Some(budget)),
            removal_elapsed_ms: duration_ms(Some(started.elapsed())),
            removal_selected: plan.selected.len(),
            removal_apply_reserve_ms: duration_ms(
                selection_deadline.map(|end| deadline.saturating_duration_since(end)),
            ),
            ..planned
        });
        let report = self.auto_cleanup_apply(plan)?;
        record_lane_telemetry(&report);
        Ok(Some(report))
    }

    /// Run an auto-cleanup pass now, outside the sweep's cadence. Takes the
    /// GC lock; returns `None` when another GC holds it.
    pub fn auto_cleanup_now(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Option<AutoCleanupReport>, BrokerOpError> {
        let Ok(_lock) = crate::gc::GcLock::acquire(self.main_root()) else {
            return Ok(None);
        };
        self.auto_remove_disposable_checkouts(deadline).map(Some)
    }
}
