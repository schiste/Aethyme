//! The public plan and apply calls.

use super::*;

impl Broker {
    /// Where the closed-checkout planner stands; reads only the database.
    pub(crate) fn capacity_removal_lap_position(
        &mut self,
    ) -> Result<CapacityRemovalLapPosition, BrokerOpError> {
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let index_state = self.store().cleanup_cohort_scan_state(namespace)?;
        let index_complete = index_state.as_ref().is_some_and(|state| state.complete);
        let (index_after_session_id, index_high_water_session_id) =
            index_state.as_ref().map_or((0, 0), |state| {
                (state.after_session_id, state.high_water_session_id)
            });
        let (cursor, _) = self.auto_cleanup_cursor()?;
        let maximum_group_id = self
            .store()
            .cleanup_cohort_group_max_session_id(namespace)?;
        let lap_remaining = self.store().cleanup_cohort_group_count(
            namespace,
            cursor.after_session_id,
            cursor.high_water_session_id.max(maximum_group_id),
        )?;
        Ok(CapacityRemovalLapPosition {
            index_complete,
            lap_remaining,
            after_session_id: cursor.after_session_id,
            high_water_session_id: cursor.high_water_session_id,
            index_after_session_id,
            index_high_water_session_id,
        })
    }

    /// Select under the GC lock, without removing anything.
    pub fn auto_cleanup_plan_now(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Option<AutoCleanupPlan>, BrokerOpError> {
        let Ok(_lock) = crate::gc::GcLock::acquire(self.main_root()) else {
            return Ok(None);
        };
        self.auto_cleanup_plan(deadline).map(Some)
    }

    /// Revalidate and remove under the GC lock.
    pub fn auto_cleanup_apply_now(
        &mut self,
        plan: AutoCleanupPlan,
    ) -> Result<Option<AutoCleanupReport>, BrokerOpError> {
        let Ok(_lock) = crate::gc::GcLock::acquire(self.main_root()) else {
            return Ok(None);
        };
        self.auto_cleanup_apply(plan).map(Some)
    }
}
