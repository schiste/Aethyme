//! Queuing and finishing a measurement request.

use super::*;

impl Broker {
    /// Queue (or coalesce into the pending) measurement of `repository`'s
    /// store under `cache_root`. Returns whether the request is durable. A
    /// coalesce keeps a running walk's marker and attempt, so the walk still
    /// clears or updates the request it started. A deadline's wait holds for a
    /// new and a coalesced request alike, until the store's identity changes.
    pub(crate) fn queue_shared_cache_measurement(
        &mut self,
        repository: &str,
        cache_root: &Path,
        budget_bytes: u64,
        reason: &str,
    ) -> bool {
        let key = cache_root_key(cache_root);
        let root_identity = identity_digest(cache_root);
        for _ in 0..CAS_ATTEMPTS {
            let (raw, existing) = self.read_measurement_request();
            let now = now_ms();
            let (request, counter) = match existing {
                Some(mut pending)
                    if pending.repository == repository
                        && pending.cache_root_key == key
                        && !self.deadline_wait_is_obsolete(&pending, cache_root) =>
                {
                    pending.times_queued = pending.times_queued.saturating_add(1);
                    pending.budget_bytes = budget_bytes;
                    pending.root_identity = root_identity.clone();
                    // A confirming walk keeps its purpose.
                    if pending.reason != "confirm_over_budget" {
                        pending.reason = reason.to_string();
                    }
                    (pending, "preparation_cache_measurement_coalesced")
                }
                _ => {
                    // `unanswered_deadlines` keeps a budget check from
                    // counting on a walk that has not been able to answer.
                    let wait = self.deadline_wait_of_store(repository, cache_root);
                    (
                        SharedCacheMeasurementRequest {
                            schema: REQUEST_SCHEMA.into(),
                            repository: repository.to_string(),
                            cache_root_key: key.clone(),
                            root_identity: root_identity.clone(),
                            budget_bytes,
                            reason: reason.to_string(),
                            queued_at_ms: now,
                            times_queued: 1,
                            attempts: 0,
                            retry_after_ms: wait.as_ref().and_then(|wait| wait.until(now)),
                            last_interruption: None,
                            running_since_ms: None,
                            running_pid: None,
                            consecutive_failures: 0,
                            failure_store_identity: None,
                            unanswered_deadlines: wait.map_or(0, |wait| wait.consecutive),
                        },
                        "preparation_cache_measurement_queued",
                    )
                }
            };
            match self.replace_measurement_request(raw.as_deref(), Some(&request)) {
                Ok(true) => {
                    crate::phase_telemetry::add(counter, Duration::ZERO);
                    return true;
                }
                Ok(false) => continue,
                Err(error) => {
                    crate::warn_unrecorded(
                        "queue the shared-cache background measurement",
                        Err::<(), _>(error),
                    );
                    return false;
                }
            }
        }
        false
    }

    /// Compare-and-set the request; `None` writes `null` (no request).
    pub(super) fn replace_measurement_request(
        &mut self,
        expected: Option<&str>,
        request: Option<&SharedCacheMeasurementRequest>,
    ) -> Result<bool, String> {
        let value = serde_json::to_string(&request).map_err(|error| error.to_string())?;
        self.store()
            .meta_compare_and_set(REQUEST_KEY, expected, &value)
            .map_err(|error| error.to_string())
    }

    /// The walker's final write: applied only while the request is still the
    /// one this walk marked running (same attempt and start), whatever a
    /// prepare coalesced into it meanwhile. Returns whether it was applied.
    pub(super) fn finish_measurement_request(
        &mut self,
        attempt: u64,
        running_since_ms: i64,
        update: impl Fn(SharedCacheMeasurementRequest) -> Option<SharedCacheMeasurementRequest>,
    ) -> bool {
        for _ in 0..CAS_ATTEMPTS {
            let (raw, current) = self.read_measurement_request();
            let Some(current) = current.filter(|current| {
                current.attempts == attempt && current.running_since_ms == Some(running_since_ms)
            }) else {
                // Dropped by a rotation, or taken over as stale.
                return false;
            };
            let next = update(current).map(|mut next| {
                next.running_since_ms = None;
                next.running_pid = None;
                next
            });
            match self.replace_measurement_request(raw.as_deref(), next.as_ref()) {
                Ok(true) => return true,
                Ok(false) => continue,
                Err(error) => {
                    crate::warn_unrecorded(
                        "finish the shared-cache background measurement request",
                        Err::<(), _>(error),
                    );
                    return false;
                }
            }
        }
        false
    }
}
