//! Waiting before a failed rescue is tried again.

use super::*;

impl Broker {
    pub(super) fn rescue_backoff_until(&self, session_id: i64) -> Option<i64> {
        let raw = self.store_ref().meta_get(&backoff_key(session_id)).ok()??;
        serde_json::from_str::<serde_json::Value>(&raw)
            .ok()?
            .get("until_ms")?
            .as_i64()
    }

    pub(super) fn clear_rescue_backoff(&mut self, session_id: i64) {
        // An absent record is a cleared one; a write that fails only leaves
        // a backoff that lapses by itself.
        if self
            .store_ref()
            .meta_get(&backoff_key(session_id))
            .ok()
            .flatten()
            .is_some()
            && self
                .store()
                .meta_set(&backoff_key(session_id), "{}")
                .is_err()
        {
            crate::phase_telemetry::add("session_rescue_backoff_unrecorded", Duration::ZERO);
        }
    }

    /// Record why a rescue failed and when to try again: one hour, doubling
    /// per consecutive failure, at most a day. Returns that time.
    pub(super) fn record_rescue_failure(
        &mut self,
        session_id: i64,
        failure: Failure,
        now_ms: i64,
    ) -> i64 {
        let attempts = self
            .store_ref()
            .meta_get(&backoff_key(session_id))
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|value| value.get("attempts").and_then(serde_json::Value::as_u64))
            .unwrap_or(0);
        let delay = BACKOFF_BASE_MS
            .saturating_mul(1_i64 << attempts.min(5))
            .min(BACKOFF_MAX_MS);
        let until = now_ms.saturating_add(delay);
        let record = serde_json::json!({
            "until_ms": until,
            "attempts": attempts + 1,
            "reason": failure.code(),
            "at_ms": now_ms,
        });
        if self
            .store()
            .meta_set(&backoff_key(session_id), &record.to_string())
            .is_err()
        {
            crate::phase_telemetry::add("session_rescue_backoff_unrecorded", Duration::ZERO);
        }
        until
    }
}
