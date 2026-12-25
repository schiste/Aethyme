//! The plan of one pass.

use super::*;

/// Group all extant retained rows by canonical checkout path. This pass is
/// intentionally complete: a partial cohort is never deletion authority.
#[cfg(test)]
pub(super) fn group_closed_checkout_sessions(
    closed: Vec<Session>,
    deadline: Option<Instant>,
) -> Option<Vec<AutoCleanupCheckoutGroup>> {
    let canonical =
        |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut by_path: std::collections::BTreeMap<PathBuf, Vec<Session>> =
        std::collections::BTreeMap::new();
    for session in closed {
        if deadline_expired(deadline) {
            return None;
        }
        if session.cleanup_state == SessionCleanupState::Cleaned {
            continue;
        }
        let path = PathBuf::from(&session.worktree_path);
        if !path.is_dir() {
            if deadline_expired(deadline) {
                return None;
            }
            continue;
        }
        let canonical_path = canonical(&path);
        if deadline_expired(deadline) {
            return None;
        }
        by_path.entry(canonical_path).or_default().push(session);
    }
    if deadline_expired(deadline) {
        return None;
    }
    Some(
        by_path
            .into_iter()
            .map(|(worktree, sessions)| AutoCleanupCheckoutGroup {
                worktree,
                cursor_session_id: sessions.iter().map(|session| session.id).min().unwrap_or(0),
                sessions,
                complete: true,
            })
            .collect(),
    )
}

/// Checkouts selected for removal, not yet removed.
#[derive(Debug, Clone)]
pub struct AutoCleanupPlan {
    pub(super) report: AutoCleanupReport,
    pub(super) policy: AutoCleanupPolicy,
    pub(super) upstream: Option<(String, String)>,
    pub(super) selected: Vec<(AutoCleanupCandidate, ContainmentProof)>,
    /// The selection's deadline, which removal honors too: a pass inside a
    /// broker open must not pay unbounded removals after a bounded selection.
    pub(super) deadline: Option<Instant>,
    /// The complete filesystem alias lap used for selection.
    pub(super) alias_refresh_generation: Option<i64>,
    /// Revalidation before removal honors `deadline` too: a selected
    /// checkout that cannot be revalidated in time is deferred, not removed.
    /// Set for the background worker's capacity passes; elsewhere the first
    /// selected checkout is revalidated without a deadline so a pass whose
    /// selection spent its budget still converges.
    pub(super) bound_revalidation: bool,
}

impl AutoCleanupPlan {
    pub(super) fn nothing(report: AutoCleanupReport) -> Self {
        Self {
            report,
            policy: AutoCleanupPolicy::default(),
            upstream: None,
            selected: Vec::new(),
            deadline: None,
            alias_refresh_generation: None,
            bound_revalidation: false,
        }
    }

    /// The worktrees this plan would remove if nothing changes.
    pub fn selected_worktrees(&self) -> Vec<String> {
        self.selected
            .iter()
            .map(|(candidate, _)| candidate.worktree.to_string_lossy().into_owned())
            .collect()
    }

    /// Replace the deadline removal honors.
    ///
    /// Production plans carry the selection's deadline. This hook lets tests
    /// put removal past its budget without racing the wall clock.
    #[doc(hidden)]
    pub fn with_deadline(mut self, deadline: Option<Instant>) -> Self {
        self.deadline = deadline;
        self
    }
}
