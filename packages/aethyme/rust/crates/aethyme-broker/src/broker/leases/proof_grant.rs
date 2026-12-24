//! Which session gets the longer landed-proof deadline.

use super::*;

impl Broker {
    pub(super) fn forget_landed_proof_unprovable(&self, session_ids: &[i64]) {
        if session_ids.is_empty() {
            return;
        }
        let mut sessions = self.landed_proof_unprovable_sessions();
        let before = sessions.len();
        for session_id in session_ids {
            sessions.remove(session_id);
        }
        if sessions.len() != before {
            self.store_landed_proof_unprovable(&sessions);
        }
    }

    /// Whether this likely-landed pass, which has a session to grant, runs
    /// the grant first: every [`LANDED_PROOF_GRANT_FIRST_EVERY`]th such pass.
    /// Otherwise it runs last, after the normal queue.
    pub(crate) fn landed_proof_grant_goes_first(&self) -> bool {
        let passes = self
            .store_ref()
            .meta_get(LANDED_PROOF_GRANT_PASSES_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
            .wrapping_add(1);
        crate::warn_unrecorded(
            "count landed-proof grant passes",
            self.store_ref()
                .meta_set(LANDED_PROOF_GRANT_PASSES_KEY, &passes.to_string()),
        );
        passes.is_multiple_of(LANDED_PROOF_GRANT_FIRST_EVERY)
    }

    /// The one session deadline of a landed judgement of `session_id` in a
    /// pass ending at `pass`. A long-budget grant gets what is left of the
    /// pass less a tenth (at most a second), so a proof that still runs out
    /// is told apart from the pass running out (`proof_timed_out`, not
    /// `budget_exhausted`). Otherwise the session's budget from now, a
    /// doubled budget never more than half of what is left of the pass, so
    /// one slow session cannot take a whole pass outside the grant.
    pub(crate) fn landed_proof_session_deadline(
        &self,
        session_id: i64,
        pass: Option<std::time::Instant>,
    ) -> Option<std::time::Instant> {
        let budget = self.landed_proof_session_budget(session_id);
        if budget == std::time::Duration::MAX {
            return pass.map(|pass| {
                let remaining = pass.saturating_duration_since(std::time::Instant::now());
                pass.checked_sub((remaining / 10).min(std::time::Duration::from_secs(1)))
                    .unwrap_or(pass)
            });
        }
        let doubled = budget > landed_proof_base_budget(session_id);
        let budget = match pass {
            Some(pass) if doubled => {
                budget.min(pass.saturating_duration_since(std::time::Instant::now()) / 2)
            }
            _ => budget,
        };
        session_deadline_within(pass, budget)
    }

    /// Of `candidates`, the session that has been timing out longest: the
    /// one a pass grants the rest of its share to.
    pub(crate) fn oldest_timed_out_session(&self, candidates: &[i64]) -> Option<i64> {
        self.landed_proof_timeout_streaks()
            .into_iter()
            .filter(|(session_id, _)| candidates.contains(session_id))
            .min_by_key(|(session_id, (_, first))| (*first, *session_id))
            .map(|(session_id, _)| session_id)
    }
}
