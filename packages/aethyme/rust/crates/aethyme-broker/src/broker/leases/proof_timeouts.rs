//! Recording how often each session's landed proof timed out.

use super::*;

impl Broker {
    /// The consecutive `proof_timed_out` streaks, by session id, as
    /// `(streak, first timed out at)`. Unreadable state reads as none.
    pub(crate) fn landed_proof_timeout_streaks(
        &self,
    ) -> std::collections::BTreeMap<i64, (u32, i64)> {
        self.store_ref()
            .meta_get(LANDED_PROOF_TIMEOUTS_KEY)
            .ok()
            .flatten()
            .and_then(|value| {
                serde_json::from_str::<std::collections::BTreeMap<i64, (u32, i64)>>(&value).ok()
            })
            .unwrap_or_default()
    }

    /// This session's budget for one landed judgement: the base budget
    /// doubled once per consecutive `proof_timed_out`, or (a long-budget
    /// grant) unbounded but for the pass deadline.
    pub(crate) fn landed_proof_session_budget(&self, session_id: i64) -> std::time::Duration {
        if LONG_PROOF_GRANT.with(std::cell::Cell::get) == Some(session_id) {
            return std::time::Duration::MAX;
        }
        let streak = self
            .landed_proof_timeout_streaks()
            .get(&session_id)
            .map_or(0, |(streak, _)| *streak);
        let budget = doubled_proof_budget(landed_proof_base_budget(session_id), streak);
        if streak > 0 {
            crate::phase_telemetry::value("landed_proof_session_budget_doubled", budget);
        }
        budget
    }

    /// Record how one landed judgement of `session_id` ended: a
    /// `proof_timed_out` extends its streak, any conclusive outcome (a close
    /// included, `decline` `None`) ends it.
    pub(crate) fn record_landed_proof_outcome(
        &self,
        session_id: i64,
        decline: Option<LandedSessionDecline>,
    ) {
        let mut streaks = self.landed_proof_timeout_streaks();
        let changed = match decline {
            Some(LandedSessionDecline::ProofTimedOut) => {
                let entry = streaks
                    .entry(session_id)
                    .or_insert((0, crate::clock::epoch_ms()));
                entry.0 = entry.0.saturating_add(1);
                crate::phase_telemetry::add(
                    proof_timeout_streak_counter(entry.0),
                    std::time::Duration::ZERO,
                );
                true
            }
            Some(reason) if !reason.is_conclusive() => false,
            _ => {
                let ended = streaks.remove(&session_id);
                if ended.is_some() {
                    crate::phase_telemetry::add(
                        "landed_proof_timeout_streak_ended",
                        std::time::Duration::ZERO,
                    );
                }
                ended.is_some()
            }
        };
        if decline.is_none_or(LandedSessionDecline::is_conclusive) {
            self.forget_landed_proof_unprovable(&[session_id]);
        }
        if changed {
            self.store_landed_proof_timeout_streaks(streaks);
        }
    }

    pub(super) fn store_landed_proof_timeout_streaks(
        &self,
        mut streaks: std::collections::BTreeMap<i64, (u32, i64)>,
    ) {
        while streaks.len() > LANDED_PROOF_TIMEOUTS_MAX {
            let Some((&oldest, _)) = streaks
                .iter()
                .min_by_key(|(session_id, (_, first))| (*first, **session_id))
            else {
                break;
            };
            streaks.remove(&oldest);
        }
        crate::warn_unrecorded(
            "remember landed-proof timeout streaks",
            self.store_ref().meta_set(
                LANDED_PROOF_TIMEOUTS_KEY,
                &serde_json::to_string(&streaks).unwrap_or_default(),
            ),
        );
    }
}
