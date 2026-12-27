//! Keeping a checkout from database facts alone.

use super::*;

/// The keep the database alone decides for `group`, before any Git process
/// or worktree walk: an open session using its checkout (`session_open`, or
/// an overlap that could not be resolved), then a session inside the
/// closed-worktree grace (`in_grace`). The reasons are the ones the full
/// judgment gives, so the keep codes are unchanged. `None` when neither
/// applies; the group then goes through every proof.
pub(crate) fn database_keep(
    group: &AutoCleanupCheckoutGroup,
    live: &[Session],
    live_worktrees: &[ResolvedWorktreePath],
    retention: &crate::RetentionPolicy,
    now_ms: i64,
) -> Option<AutoKeptCheckout> {
    let keep = |reason: String| {
        let code = super::super::kept_reason_code(&reason).to_string();
        Some(AutoKeptCheckout {
            worktree: group.worktree.to_string_lossy().into_owned(),
            sessions: group.sessions.iter().map(|session| session.id).collect(),
            reason,
            code,
            ..Default::default()
        })
    };
    if !live_worktrees.is_empty() {
        let candidate = ResolvedWorktreePath::resolve(&group.worktree);
        if let Some((index, evidence)) = first_live_worktree_overlap(&candidate, live_worktrees)
            && let Some(open) = live.get(index)
        {
            return match evidence {
                LiveOverlapEvidence::Overlap => keep(format!(
                    "session {} is still open ({}) in this worktree",
                    open.id,
                    open.status.as_str()
                )),
                LiveOverlapEvidence::Unknown => keep(format!(
                    "session {} worktree overlap could not be resolved: {}",
                    open.id,
                    overlap_resolution_error(&candidate, &live_worktrees[index])
                )),
                LiveOverlapEvidence::Disjoint => None,
            };
        }
    }
    let in_grace = group
        .sessions
        .iter()
        .find(|session| retention.closed_worktree_in_grace(session, now_ms))?;
    keep(format!(
        "session {} is within the {} hour closed-worktree grace period",
        in_grace.id, retention.closed_worktree_grace_hours
    ))
}
