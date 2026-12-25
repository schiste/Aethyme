//! The sessions retirement keeps, by reason.

use super::*;

impl Broker {
    /// Sessions whose recovery archive would exceed the cap.
    pub(crate) fn checkout_retirement_too_large(&self) -> std::collections::BTreeSet<i64> {
        self.meta_json(CHECKOUT_RETIREMENT_TOO_LARGE_KEY)
    }

    /// Sessions kept for an operation in progress in their checkout.
    pub(crate) fn checkout_retirement_in_progress(&self) -> std::collections::BTreeSet<i64> {
        self.meta_json(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY)
    }

    pub(in super::super) fn mark_session_in_set(&self, key: &str, session_id: i64, member: bool) {
        let current: std::collections::BTreeSet<i64> = self.meta_json(key);
        if current.contains(&session_id) == member {
            return;
        }
        crate::warn_unrecorded(
            "remember a retirement keep by session",
            self.update_meta_json(key, |sessions: &mut std::collections::BTreeSet<i64>| {
                if member {
                    sessions.insert(session_id);
                } else {
                    sessions.remove(&session_id);
                }
                while sessions.len() > RETIRE_KEEPS_MAX {
                    sessions.pop_first();
                }
            }),
        );
    }

    /// The remembered keeps.
    pub(crate) fn checkout_retirement_keeps(&self) -> std::collections::BTreeMap<i64, RetireKeep> {
        let mut keeps: std::collections::BTreeMap<i64, RetireKeep> =
            self.meta_json(CHECKOUT_RETIREMENT_KEEPS_KEY);
        // Judged afresh, not replayed: a keep of an older decision neither
        // holds a checkout, nor shows in `gc plan`, nor makes the lane its
        // owner ([`Self::checkout_retirement_owns`]).
        keeps.retain(|_, keep| keep_is_current(keep));
        // A report-only verdict does not outlive the switch that produced it.
        if self.retirement_force_enabled() {
            keeps.retain(|_, keep| !keep_is_report_only(keep));
        }
        keeps
    }
}
