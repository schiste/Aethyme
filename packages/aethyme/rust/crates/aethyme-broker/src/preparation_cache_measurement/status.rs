//! The measurement status, and forgetting or reusing a result.

use super::*;

impl Broker {
    /// The status view, or `None` when nothing was ever queued or measured.
    pub(crate) fn shared_cache_measurement_status(&self) -> Option<SharedCacheMeasurementStatus> {
        let request = self.shared_cache_measurement_request();
        let result = self.shared_cache_measurement_result();
        if request.is_none() && result.is_none() {
            return None;
        }
        let now = now_ms();
        Some(SharedCacheMeasurementStatus {
            result_fresh: result.as_ref().is_some_and(|result| result.fresh(now)),
            running: request.as_ref().is_some_and(|request| request.running(now)),
            request,
            result,
        })
    }

    /// Drop the request and the result: the store they describe was, or may
    /// have been, rotated away. A deadline wait stays, bound to its store's
    /// identity; see [`Self::end_deadline_wait`].
    pub(crate) fn forget_shared_cache_measurement(&mut self) {
        for key in [REQUEST_KEY, RESULT_KEY] {
            let written = self
                .store()
                .meta_set(key, "null")
                .map_err(|error| error.to_string());
            crate::warn_unrecorded("forget the shared-cache background measurement", written);
        }
    }

    /// A measurement of `repository`'s store under `cache_root` that is within
    /// its trust, bound to the root's current identity, and decides `budget`.
    /// The store's identity is checked later, under the lease.
    pub(crate) fn fresh_shared_cache_measurement(
        &self,
        repository: &str,
        cache_root: &Path,
        budget: u64,
        now: i64,
    ) -> Option<SharedCacheMeasurement> {
        let result = self.shared_cache_measurement_result()?;
        if result.repository != repository || result.cache_root_key != cache_root_key(cache_root) {
            return None;
        }
        if !result.fresh(now) || !result.decides(budget) {
            return None;
        }
        let root_identity = identity_digest(cache_root);
        if root_identity.is_none() || result.root_identity != root_identity {
            crate::phase_telemetry::add(
                "preparation_cache_measurement_ignored_root_changed",
                Duration::ZERO,
            );
            return None;
        }
        Some(result)
    }
}
