//! Reading the request, result and pending state.

use super::*;

impl Broker {
    /// The pending background measurement request, if any.
    pub(crate) fn shared_cache_measurement_request(&self) -> Option<SharedCacheMeasurementRequest> {
        self.read_measurement_request().1
    }

    /// The last completed background measurement, if any.
    pub(crate) fn shared_cache_measurement_result(&self) -> Option<SharedCacheMeasurement> {
        self.read_measurement_result().1
    }

    /// Whether a request is waiting, not running and not backing off. One
    /// metadata read, cheap enough for worker admission on every broker open.
    pub(crate) fn shared_cache_measurement_due(&self, now: i64) -> bool {
        self.shared_cache_measurement_request()
            .is_some_and(|request| request.due(now))
    }

    /// Whether a measurement of `repository`'s store under `cache_root` is
    /// queued or running and can be expected to answer soon: a due
    /// foreground budget check then leaves the answer to it instead of
    /// taking the cache alone. A request whose walks keep failing, that
    /// backs off for long, or that has waited for hours is not counted on.
    pub(crate) fn shared_cache_measurement_pending(
        &self,
        repository: &str,
        cache_root: &Path,
        now: i64,
    ) -> bool {
        self.shared_cache_measurement_request()
            .is_some_and(|request| {
                request.repository == repository
                    && request.cache_root_key == cache_root_key(cache_root)
                    && request.expected_soon(now)
            })
    }
}
