//! When a kept group needs no new judgement.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct PriorityMemoEntry {
    pub(super) judged_at_ms: i64,
    pub(super) merged: bool,
    /// Not judged ahead of the lap again before this time.
    #[serde(default)]
    pub(super) retry_at_ms: i64,
    /// `selected`, `kept` or `deferred` at selection.
    #[serde(default)]
    pub(super) outcome: String,
    /// The keep code apply recorded when it kept a selected group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) apply_code: Option<String>,
    /// Set when selection kept the group for a reason only a change of its
    /// state can lift ([`stable_priority_keep_code`]): the group is not
    /// judged ahead of the lap again until that state differs. The lap
    /// still judges it on every pass over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) stable: Option<StablePriorityKeep>,
}

/// The state a stable priority keep depended on. A difference in any part
/// makes the group a priority candidate again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct StablePriorityKeep {
    /// The keep code selection gave.
    pub(super) code: String,
    /// Each session of the group: id, origin, status and cleanup state.
    pub(super) sessions: Vec<String>,
    /// With code `ignored_content`: the ignored roots that kept it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) blockers: Vec<String>,
    /// Modification times of the checkout root and of each blocker and its
    /// parent (`-` for a path that does not exist), as the keep memo takes
    /// them: no Git, no walk.
    pub(super) fingerprint: Vec<String>,
}

impl StablePriorityKeep {
    /// The stable keep for a group selection kept with `code`, or `None`
    /// when the code can lift without a state change (a running gate, the
    /// grace period, a held lease, an open file...).
    pub(super) fn for_kept_group(
        group: &AutoCleanupCheckoutGroup,
        code: &str,
        blockers: &[String],
    ) -> Option<Self> {
        if !stable_priority_keep_code(code) || (code == "ignored_content" && blockers.is_empty()) {
            return None;
        }
        Some(Self {
            code: code.to_string(),
            sessions: priority_group_signature(&group.sessions),
            blockers: blockers.to_vec(),
            fingerprint: keep_memo_fingerprint(&group.worktree, blockers),
        })
    }

    /// Whether the state this keep depended on is unchanged for `worktree`
    /// and its current `sessions`.
    pub(super) fn still_holds(&self, worktree: &Path, sessions: &[Session]) -> bool {
        self.sessions == priority_group_signature(sessions)
            && keep_memo_fingerprint(worktree, &self.blockers) == self.fingerprint
    }
}

/// Keep codes that no running process, timer or lock can lift: ownership
/// that cannot be proved (adopted only, a legacy or missing spawn witness,
/// an unreadable or foreign checkout), a checkout directory that is gone, and
/// ignored leftovers. Each lifts only when the group's sessions or the
/// checkout's files change, which [`StablePriorityKeep`] fingerprints.
fn stable_priority_keep_code(code: &str) -> bool {
    matches!(
        code,
        "ownership_adopted_only"
            | "ownership_witness_legacy"
            | "ownership_witness_missing"
            | "ownership_unproven"
            | "checkout_missing"
            | "ignored_content"
    )
}

/// The part of a group's session rows a stable keep depends on.
fn priority_group_signature(sessions: &[Session]) -> Vec<String> {
    sessions
        .iter()
        .map(|session| {
            format!(
                "{}:{:?}:{:?}:{:?}",
                session.id, session.origin, session.status, session.cleanup_state
            )
        })
        .collect()
}
