//! Backing off the retirement lanes that run out of budget.

use super::*;

impl Broker {
    /// The session a previous pass left the retirement cursor on because its
    /// landed proof ran out of budget, if any.
    /// Sessions whose landed proof ran out of budget, with how many times
    /// in a row and until when their landed proof is not asked again.
    pub(super) fn landed_budget_backoff(&self) -> std::collections::BTreeMap<i64, (u32, i64)> {
        self.store_ref()
            .meta_get(LANDED_BUDGET_BACKOFF_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    /// Record a landed proof's outcome for `session_id`: running out of
    /// budget backs its landed proof off (1 h, doubling, at most 24 h), so a
    /// proof that cannot finish in any pass's budget stops holding the
    /// cursor; any other outcome clears it.
    pub(super) fn record_landed_budget_outcome(
        &self,
        session_id: i64,
        exhausted: bool,
        now_ms: i64,
    ) {
        let mut backoff = self.landed_budget_backoff();
        if exhausted {
            let failures = backoff
                .get(&session_id)
                .map_or(0, |(failures, _)| *failures)
                + 1;
            let delay = LANDED_BUDGET_BACKOFF_BASE_MS
                .saturating_mul(1_i64 << failures.saturating_sub(1).min(20))
                .min(LANDED_BUDGET_BACKOFF_MAX_MS);
            backoff.insert(session_id, (failures, now_ms.saturating_add(delay)));
            crate::phase_telemetry::add("landed_proof_budget_backoff_set", Duration::ZERO);
        } else if backoff.remove(&session_id).is_none() {
            return;
        }
        while backoff.len() > LANDED_BUDGET_BACKOFF_MAX_ENTRIES {
            backoff.pop_first();
        }
        if let Ok(raw) = serde_json::to_string(&backoff) {
            crate::warn_unrecorded(
                "remember a landed proof's budget backoff",
                self.store_ref().meta_set(LANDED_BUDGET_BACKOFF_KEY, &raw),
            );
        }
    }

    pub(super) fn retirement_budget_hold(&self) -> Option<i64> {
        self.store_ref()
            .meta_get(SESSION_RETIREMENT_BUDGET_HOLD_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|session_id| *session_id > 0)
    }

    pub(super) fn set_retirement_budget_hold(&self, session_id: Option<i64>) {
        crate::warn_unrecorded(
            "remember the retirement budget hold",
            self.store_ref().meta_set(
                SESSION_RETIREMENT_BUDGET_HOLD_KEY,
                &session_id.unwrap_or(0).to_string(),
            ),
        );
    }
}
