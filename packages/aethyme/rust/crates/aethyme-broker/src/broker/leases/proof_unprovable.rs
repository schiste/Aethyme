//! Sessions whose landed proof cannot succeed.

use super::*;

impl Broker {
    /// Drop the streaks and unprovable marks of sessions that are no longer
    /// open: once per likely-landed pass, bounded by the stored entries.
    pub(crate) fn prune_landed_proof_timeouts(&self, open: &std::collections::BTreeSet<i64>) {
        let mut streaks = self.landed_proof_timeout_streaks();
        let before = streaks.len();
        streaks.retain(|session_id, _| open.contains(session_id));
        for _ in streaks.len()..before {
            crate::phase_telemetry::add(
                "landed_proof_timeout_streaks_pruned",
                std::time::Duration::ZERO,
            );
        }
        if streaks.len() != before {
            self.store_landed_proof_timeout_streaks(streaks);
        }
        let gone = self
            .landed_proof_unprovable_sessions()
            .into_iter()
            .filter(|session_id| !open.contains(session_id))
            .collect::<Vec<_>>();
        self.forget_landed_proof_unprovable(&gone);
    }

    /// The sessions that still timed out with a long-budget grant.
    pub(crate) fn landed_proof_unprovable_sessions(&self) -> std::collections::BTreeSet<i64> {
        self.store_ref()
            .meta_get(LANDED_PROOF_UNPROVABLE_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<std::collections::BTreeSet<i64>>(&value).ok())
            .unwrap_or_default()
    }

    pub(super) fn store_landed_proof_unprovable(&self, sessions: &std::collections::BTreeSet<i64>) {
        crate::warn_unrecorded(
            "remember sessions the landed proof could not conclude",
            self.store_ref().meta_set(
                LANDED_PROOF_UNPROVABLE_KEY,
                &serde_json::to_string(sessions).unwrap_or_default(),
            ),
        );
    }

    /// Record that `session_id` timed out even with a long-budget grant.
    pub(crate) fn mark_landed_proof_unprovable(&self, session_id: i64) {
        crate::phase_telemetry::add("landed_proof_unprovable", std::time::Duration::ZERO);
        let mut sessions = self.landed_proof_unprovable_sessions();
        if sessions.insert(session_id) {
            while sessions.len() > LANDED_PROOF_TIMEOUTS_MAX {
                sessions.pop_first();
            }
            self.store_landed_proof_unprovable(&sessions);
        }
    }
}
