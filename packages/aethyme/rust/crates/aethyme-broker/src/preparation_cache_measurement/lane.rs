//! Entry points of the background measurement lane.

use super::*;

impl Broker {
    /// The measurement lane of the detached `gc` artifact worker. Runs at most
    /// one walk, never holds the cache lease, and leaves the request durable
    /// whenever it cannot finish.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn run_preparation_cache_measurement_lane(
        &mut self,
        host_lock_directory: Option<&Path>,
    ) -> Result<MeasurementLaneOutcome, BrokerOpError> {
        if !self.shared_cache_measurement_due(now_ms()) {
            return Ok(MeasurementLaneOutcome::NotDue);
        }
        // A root that can no longer be resolved is reported as changed.
        let bindings = self
            .preparation_cache_root_bindings_for_maintenance()
            .unwrap_or_default();
        let resource_db_path = self.storage_context().host_resource_db_path.clone();
        self.run_preparation_cache_measurement_lane_with(
            host_lock_directory,
            &bindings,
            resource_db_path.as_deref(),
        )
    }

    /// [`Self::run_preparation_cache_measurement_lane`] against explicit
    /// cache-root bindings and host resource database.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn run_preparation_cache_measurement_lane_with(
        &mut self,
        host_lock_directory: Option<&Path>,
        bindings: &[crate::broker::PreparationCacheRootBinding],
        resource_db_path: Option<&Path>,
    ) -> Result<MeasurementLaneOutcome, BrokerOpError> {
        self.run_preparation_cache_measurement_lane_hooked(
            host_lock_directory,
            bindings,
            resource_db_path,
            MAX_WALK_DURATION,
            &mut |_| {},
        )
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn run_preparation_cache_measurement_lane(
        &mut self,
        _host_lock_directory: Option<&Path>,
    ) -> Result<MeasurementLaneOutcome, BrokerOpError> {
        Ok(MeasurementLaneOutcome::NotDue)
    }

    /// Make the next budget check due (not overdue) so an over-budget store
    /// rotates at the next prepare that finds the cache free.
    pub(super) fn make_shared_cache_budget_check_due(&mut self, cache_root: &Path, now: i64) {
        let key = super::super::shared_cache_budget_checked_key(cache_root);
        let due_at = now.saturating_sub(SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS);
        let current = self
            .store_ref()
            .meta_get(&key)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<i64>().ok());
        if current.is_some_and(|checked| checked <= due_at) {
            return;
        }
        let written = self
            .store()
            .meta_set(&key, &due_at.to_string())
            .map_err(|error| error.to_string());
        crate::warn_unrecorded("make the shared-cache budget check due", written);
    }
}
