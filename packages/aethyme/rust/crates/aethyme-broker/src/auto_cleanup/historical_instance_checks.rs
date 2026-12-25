//! Whether an earlier instance of a checkout was provably removed.

use super::*;

pub(super) fn proves_removed_historical_instance(
    alias: &Session,
    owner: &Session,
    old: &crate::events::SpawnedWorktreeInstanceWitness,
    current: &crate::events::SpawnedWorktreeInstanceWitness,
    handoff: &crate::SessionHandoffReport,
) -> bool {
    let valid_generation = |value: &Option<String>| {
        value.as_ref().is_some_and(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    };
    alias.id != owner.id
        && alias.origin == SessionOrigin::Spawned
        && owner.origin == SessionOrigin::Spawned
        && alias.status == crate::types::SessionStatus::Cleaned
        && alias.cleanup_state == SessionCleanupState::Cleaned
        && handoff.handoff.session_id == alias.id
        && matches!(
            handoff.handoff.status,
            crate::FinishStatus::Cleaned | crate::FinishStatus::AlreadyCleaned
        )
        && handoff.handoff.cleanup.completed
        && handoff.handoff.cleanup.worktree_removed
        && !handoff.handoff.cleanup.kept
        && handoff.handoff.cleanup.recovery_action.is_none()
        && alias
            .cleanup_completed_at
            .is_some_and(|at| at >= alias.created_at && at <= handoff.recorded_at)
        && handoff.recorded_at < owner.created_at
        && old.is_supported()
        && current.is_supported()
        && old.worktree_path == current.worktree_path
        && old.worktree_path == alias.worktree_path
        && current.worktree_path == owner.worktree_path
        && old.same_git_common(current)
        && valid_generation(&old.root_generation_sha256)
        && valid_generation(&current.root_generation_sha256)
        && old.root_generation_sha256 != current.root_generation_sha256
        && !old.same_checkout_objects(current)
}

pub(super) struct AutoCleanupGroupScan {
    pub(super) groups: Vec<AutoCleanupCheckoutGroup>,
    pub(super) live: Vec<Session>,
    pub(super) live_worktrees: Vec<ResolvedWorktreePath>,
    pub(super) unresolved_rows: i64,
    pub(super) alias_refresh_generation: i64,
}

pub(super) enum AutoCleanupGroupInspection {
    Candidate(Box<AutoCleanupCandidate>),
    Kept(AutoKeptCheckout),
    Deferred,
}

impl AutoCleanupCandidate {
    pub(super) fn session_ids(&self) -> Vec<i64> {
        self.sessions.iter().map(|session| session.id).collect()
    }

    pub(super) fn branch(&self) -> &str {
        self.spawned_owner.branch.as_str()
    }
}
