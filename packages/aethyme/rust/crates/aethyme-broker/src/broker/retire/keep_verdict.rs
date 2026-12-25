//! Whether a remembered keep still holds, and remembering one.

use super::*;

impl Broker {
    /// Whether the checkout retirement lane owns `session_id`: it kept it on
    /// purpose (running out of time is not) or moved its checkout into the trash. The old removal lanes
    /// skip such sessions, so old and new never act on one checkout.
    pub(crate) fn checkout_retirement_owns(&self, session_id: i64) -> bool {
        self.checkout_retirement_keeps()
            .get(&session_id)
            .is_some_and(|keep| keep.reason != "out_of_time")
            || self.checkout_in_trash(session_id)
    }

    /// Whether a remembered keep still holds for `session` (same HEAD and
    /// index, backoff not elapsed).
    pub(super) fn remembered_keep_holds(&self, session: &Session, now_ms: i64) -> bool {
        let Some(keep) = self.checkout_retirement_keeps().remove(&session.id) else {
            return false;
        };
        let backoff = if keep.reason == "workspace_lock_busy" {
            WORKSPACE_LOCK_BUSY_BACKOFF_MS
        } else {
            RETIRE_KEEP_BACKOFF_MS[usize::try_from(keep.attempts.saturating_sub(1))
                .unwrap_or(2)
                .min(2)]
        };
        let holds = checkout_keep_key(Path::new(&session.worktree_path)).as_deref()
            == Some(keep.key.as_str())
            && now_ms.saturating_sub(keep.at_ms) < backoff;
        if holds && !self.remembered_keep_condition_holds(session.id, &keep.reason) {
            // Its lease was released or its operation reconciled: judged
            // again now, not after the back-off.
            crate::phase_telemetry::add(
                "checkout_retirement_keep_condition_cleared",
                std::time::Duration::ZERO,
            );
            self.forget_keep(session.id);
            return false;
        }
        holds
    }

    /// Whether the condition a remembered `lease_held` or
    /// `operation_unresolved` keep stands for still holds (one database
    /// read); other reasons are left to the key and the back-off.
    fn remembered_keep_condition_holds(&self, session_id: i64, reason: &str) -> bool {
        match reason {
            "lease_held" => !matches!(
                self.store_ref().unreleased_unexpired_leases_for_sessions_at(
                    &[session_id],
                    crate::clock::epoch_ms(),
                ),
                Ok(leases) if leases.is_empty()
            ),
            "operation_unresolved" => self
                .session_operations_unresolved_ignoring_dead_receipts(session_id)
                .unwrap_or(true),
            _ => true,
        }
    }

    pub(super) fn remember_keep(
        &self,
        session: &Session,
        reason: &'static str,
        detail: Option<String>,
    ) {
        let key = checkout_keep_key(Path::new(&session.worktree_path));
        let detail = detail.as_deref().map(bounded_detail);
        crate::warn_unrecorded(
            "remember a checkout retirement keep",
            self.update_meta_json(
                CHECKOUT_RETIREMENT_KEEPS_KEY,
                |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| match key.as_ref() {
                    Some(key) => {
                        let previous = keeps.get(&session.id).filter(|keep| {
                            keep_is_current(keep) && &keep.key == key && keep.reason == reason
                        });
                        let attempts = previous.map_or(1, |keep| keep.attempts.saturating_add(1));
                        let out_of_time = reason == "out_of_time"
                            || previous.is_some_and(|keep| keep.out_of_time);
                        keeps.insert(
                            session.id,
                            RetireKeep {
                                key: key.clone(),
                                reason: reason.to_string(),
                                at_ms: crate::clock::epoch_ms(),
                                attempts,
                                out_of_time,
                                detail: detail.clone(),
                                version: KEEP_DECISION_VERSION,
                            },
                        );
                        while keeps.len() > RETIRE_KEEPS_MAX {
                            let Some((&oldest, _)) =
                                keeps.iter().min_by_key(|(_, keep)| keep.at_ms)
                            else {
                                break;
                            };
                            keeps.remove(&oldest);
                        }
                    }
                    None => {
                        keeps.remove(&session.id);
                    }
                },
            ),
        );
    }
}
