//! Why `finish` left a checkout in the pool.

use super::*;

/// Meta key: why `finish` left a session's checkout in the pool (JSON:
/// session id to [`FinishKeep`]), read by the retirement lane.
pub(crate) const FINISH_KEEPS_KEY: &str = "checkout_retirement.finish_keeps";

/// Recorded finish keeps at most; the lowest ids go first.
const FINISH_KEEPS_MAX: usize = 16_384;

/// Why `finish` did not retire a checkout, recorded on the session.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FinishKeep {
    /// `keep_worktree`, `dirty`, `not_proven_safe`, `not_broker_owned`,
    /// `policy_disabled`, `cleanup_plan_unsafe` or `removal_failed`.
    pub reason: String,
    pub at_ms: i64,
}

impl Broker {
    /// Record why `finish` left `session_id`'s checkout in the pool, and
    /// count it (`finish_retire_kept_<reason>`).
    pub(in super::super) fn record_finish_keep(&self, session_id: i64, reason: &'static str) {
        crate::phase_telemetry::add(
            match reason {
                "keep_worktree" => "finish_retire_kept_keep_worktree",
                "dirty" => "finish_retire_kept_dirty",
                "not_proven_safe" => "finish_retire_kept_not_proven_safe",
                "not_broker_owned" => "finish_retire_kept_not_broker_owned",
                "policy_disabled" => "finish_retire_kept_policy_disabled",
                "cleanup_plan_unsafe" => "finish_retire_kept_cleanup_plan_unsafe",
                "removal_failed" => "finish_retire_kept_removal_failed",
                _ => "finish_retire_kept_other",
            },
            std::time::Duration::ZERO,
        );
        let at_ms = crate::clock::epoch_ms();
        crate::warn_unrecorded(
            "record why finish kept a checkout",
            self.update_meta_json(
                FINISH_KEEPS_KEY,
                |stored: &mut std::collections::BTreeMap<i64, FinishKeep>| {
                    stored.insert(
                        session_id,
                        FinishKeep {
                            reason: reason.to_string(),
                            at_ms,
                        },
                    );
                    while stored.len() > FINISH_KEEPS_MAX {
                        stored.pop_first();
                    }
                },
            ),
        );
    }

    /// Why `finish` left `session_id`'s checkout in the pool, if recorded.
    pub(crate) fn finish_keep(&self, session_id: i64) -> Option<FinishKeep> {
        self.meta_json::<std::collections::BTreeMap<i64, FinishKeep>>(FINISH_KEEPS_KEY)
            .remove(&session_id)
    }
}

/// `text` cut to [`RETIRE_KEEP_DETAIL_MAX`] bytes on a character boundary.
pub(super) fn bounded_detail(text: &str) -> String {
    let mut end = text.len().min(RETIRE_KEEP_DETAIL_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}
