//! Removing a proven orphan worktree and its branch.

use super::*;

impl Broker {
    pub(super) fn remove_proven_orphan_worktree(
        &self,
        session: &Session,
        item: Option<&CleanupWorktreePlan>,
        worktree_path: &Path,
        force: bool,
    ) -> Result<(String, String), BrokerOpError> {
        let current = self.store.session(session.id)?;
        let Some(item) = item else {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason:
                    "the orphaned worktree has no current cleanup plan; preserved it for inspection"
                        .into(),
            });
        };
        let expected_branch_ref = format!("refs/heads/{}", session.branch);
        if current.cleanup_state != crate::SessionCleanupState::Closed
            || current.origin != SessionOrigin::Spawned
            || current.worktree_path != session.worktree_path
            || current.branch != session.branch
            || item.session_id != session.id
            || item.origin != SessionOrigin::Spawned
            || item.worktree_path != session.worktree_path
            || !item.worktree_present
            || (!force && !item.eligible())
            || item.branch_ref != expected_branch_ref
            || (!force
                && item.provenance.as_ref().is_none_or(|provenance| {
                    provenance.representation != CleanupRepresentation::Represented
                }))
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the orphaned checkout lacks a current represented cleanup proof; preserved it for inspection".into(),
            });
        }
        let branch_tip =
            item.branch_tip
                .as_deref()
                .ok_or_else(|| {
                    BrokerOpError::DirtyWorktree {
                id: session.id,
                reason:
                    "the orphaned checkout has no branch tip to preserve; left it for inspection"
                        .into(),
            }
                })?;
        if self.repo.resolve_ref(&expected_branch_ref).as_deref() != Some(branch_tip) {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the orphaned checkout branch moved after its cleanup plan; preserved it for inspection".into(),
            });
        }
        if !force
            && self
                .interrupted_finish_orphan_cleanup_proof(session)
                .is_none()
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "non-force orphan removal requires the matching unfinished finish-cleanup proof; preserved the checkout for inspection".into(),
            });
        }
        if !self.is_broker_owned_worktree_checked(&current, worktree_path)?
            || !self.is_orphaned_worktree_of_this_repository_checked(worktree_path)?
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the worktree is not a positively identified orphan of this repository; preserved it for inspection".into(),
            });
        }
        let canonical_path = worktree_path
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: worktree_path.to_path_buf(),
                source,
            })?;
        self.ensure_orphan_branch_not_checked_out(
            session.id,
            &expected_branch_ref,
            branch_tip,
            Some(&canonical_path),
        )?;
        self.refuse_live_checkout(session.id, worktree_path)?;

        // This path is no longer registered, so Git cannot remove it. Reach
        // this filesystem removal only with the current represented branch,
        // a same-repository `.git` pointer whose admin entry is explicitly
        // absent, and the session/path ownership checks above. In particular,
        // a Git discovery error alone never authorizes recursive removal.
        if !self.is_orphaned_worktree_of_this_repository_checked(worktree_path)? {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: "the orphan identity changed before removal; preserved the checkout".into(),
            });
        }
        // A recursive removal never rests on a cached Git probe verdict.
        crate::git::ensure_fresh_git_verdict()?;
        self.forget_jj_workspace_before_cleanup(session, worktree_path)?;
        let outcome = crate::removal::remove_tree(worktree_path);
        if !outcome.removed {
            return Err(BrokerOpError::DirtyWorktree {
                id: session.id,
                reason: format!(
                    "orphan removal stopped after {} attempt(s); preserved the branch and session for retry: {}",
                    outcome.attempts,
                    outcome.error.as_deref().unwrap_or("the path remains")
                ),
            });
        }
        Ok((expected_branch_ref, branch_tip.to_owned()))
    }
}
