//! Refusing overlap, a checked-out branch or a changed session.

use super::*;

impl Broker {
    pub(super) fn ensure_orphan_branch_not_checked_out(
        &self,
        session_id: i64,
        branch_ref: &str,
        expected_tip: &str,
        worktree_path: Option<&Path>,
    ) -> Result<(), BrokerOpError> {
        if self.repo.resolve_ref(branch_ref).as_deref() != Some(expected_tip) {
            return Err(BrokerOpError::DirtyWorktree {
                id: session_id,
                reason: "the orphan cleanup branch tip changed; preserved the branch and session for inspection".into(),
            });
        }
        let canonical_path =
            worktree_path.map(|path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf()));
        let inventory = self.repo.worktree_inventory()?;
        if inventory.iter().any(|entry| {
            entry.branch.as_deref() == Some(branch_ref)
                || canonical_path.as_ref().is_some_and(|canonical| {
                    entry.path == *canonical
                        || entry.path.canonicalize().ok().as_ref() == Some(canonical)
                })
        }) {
            return Err(BrokerOpError::DirtyWorktree {
                id: session_id,
                reason: "the orphan cleanup branch or path is registered by another worktree; preserved it for inspection".into(),
            });
        }
        Ok(())
    }

    pub(super) fn refuse_live_checkout_with_deadline(
        &self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<std::time::Instant>,
    ) -> Result<(), BrokerOpError> {
        let live_checkouts = self.cleanup_live_checkout_snapshot(deadline)?;
        let live_owner =
            overlapping_live_checkout(session_id, worktree, &live_checkouts).map_err(|reason| {
                BrokerOpError::DirtyWorktree {
                    id: session_id,
                    reason,
                }
            })?;
        if let Some(live_id) = live_owner {
            return Err(BrokerOpError::WorktreeInUseByLiveSession {
                id: session_id,
                live_id,
                path: worktree.to_string_lossy().into_owned(),
            });
        }
        Ok(())
    }
}

pub(super) fn overlapping_live_checkout(
    session_id: i64,
    worktree: &Path,
    live_checkouts: &[(i64, crate::auto_cleanup::ResolvedWorktreePath)],
) -> Result<Option<i64>, String> {
    use crate::auto_cleanup::{LiveOverlapEvidence, ResolvedWorktreePath};

    let candidate = ResolvedWorktreePath::resolve(worktree);
    for (live_id, path) in live_checkouts {
        if *live_id == session_id {
            continue;
        }
        match crate::auto_cleanup::live_worktree_overlap(&candidate, path) {
            LiveOverlapEvidence::Disjoint => {}
            LiveOverlapEvidence::Overlap => return Ok(Some(*live_id)),
            LiveOverlapEvidence::Unknown => {
                return Err(crate::auto_cleanup::overlap_resolution_error(
                    &candidate, path,
                ));
            }
        }
    }
    Ok(None)
}

pub(in super::super) fn ensure_lifecycle_session_unchanged(
    session_id: i64,
    before: &Session,
    after: &Session,
) -> Result<(), BrokerOpError> {
    if before.worktree_path != after.worktree_path
        || before.branch != after.branch
        || before.origin != after.origin
        || before.status != after.status
        || before.cleanup_state != after.cleanup_state
        || before.closed_at != after.closed_at
        || before.task != after.task
        || before.diff_base != after.diff_base
        || before.adoption_base != after.adoption_base
        || before.adopted_head != after.adopted_head
        || before.pid != after.pid
        || before.command != after.command
        || before.log_path != after.log_path
        || before.agent_identity != after.agent_identity
        || before.updated_at != after.updated_at
        || before.last_activity_at != after.last_activity_at
    {
        return Err(BrokerOpError::DirtyWorktree {
            id: session_id,
            reason: "the session owner, activity, or cleanup state changed while waiting for the worktree lifecycle claim".into(),
        });
    }
    Ok(())
}
