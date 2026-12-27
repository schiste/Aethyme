//! Removing registered and orphan checkouts, and JJ workspaces.

use super::*;

impl Broker {
    /// Move the checkout of an orphaned session (its Git registration is
    /// gone) into its pool's trash, for the retirement decision: the
    /// snapshot, taken with the repository's Git directory standing in for
    /// the registration, holds its work. Without a broker-owned pool to
    /// hold the move nothing is removed. The trash move looks up no
    /// registration and the preparation does not read an operation state
    /// that only the registration held.
    pub(crate) fn remove_orphan_checkout_through_trash(
        &self,
        session: &Session,
        worktree: &Path,
    ) -> Result<(), BrokerOpError> {
        let refuse = |reason: String| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason,
        };
        let Some(pool) = self.trash_pool_for(session, worktree) else {
            crate::phase_telemetry::add(
                "checkout_trash_orphan_outside_pool",
                std::time::Duration::ZERO,
            );
            return Err(refuse(
                "the orphaned checkout is not inside a broker-owned pool".into(),
            ));
        };
        let _orphan = super::super::retire::OrphanRemovalScope::enter();
        self.prepare_checkout_for_trash(session, worktree)?;
        let jj_workspace =
            session.origin == SessionOrigin::Spawned && worktree.join(".jj").exists();
        let moved = self
            .main_git_common_dir()
            .map_err(|error| error.to_string())
            .and_then(|common_dir| {
                crate::checkout_trash::move_orphan_worktree_to_trash(
                    &self.repo,
                    &common_dir,
                    &pool,
                    worktree,
                    session.id,
                    &mut |trash_dir, entry, row| {
                        self.record_checkout_trash_row(trash_dir, entry, row)
                    },
                )
            });
        match moved {
            Ok(trashed) => {
                if jj_workspace {
                    self.forget_moved_jj_workspace(session);
                }
                self.note_checkout_trashed(&trashed);
                crate::phase_telemetry::add(
                    "checkout_retirement_orphan_trashed",
                    std::time::Duration::ZERO,
                );
                Ok(())
            }
            Err(reason) => {
                crate::phase_telemetry::add("checkout_trash_refused", std::time::Duration::ZERO);
                Err(refuse(reason))
            }
        }
    }

    /// Forget the JJ workspace of a spawned checkout that was just moved out
    /// of its place. The retirement lane never waits for the workspace lock
    /// (it holds the lifecycle claim); a busy lock or a failed forget is
    /// recorded and left to the orphan lane, never a reason to keep anything.
    fn forget_moved_jj_workspace(&self, session: &Session) {
        let forgot = if super::super::retire::in_retirement_lane() {
            crate::vcs::WorkspaceForget::try_retirement(self.main_root(), &session.branch)
                .and_then(crate::vcs::WorkspaceForget::forget)
        } else {
            crate::vcs::VcsBackend::JjColocated
                .forget_session_workspace_by_branch(self.main_root(), &session.branch)
        };
        if let Err(reason) = forgot {
            crate::vcs::record_forget_failure(
                self.main_root(),
                &format!("session {}", session.id),
                &reason,
            );
        }
    }

    pub(super) fn forget_jj_workspace_before_cleanup(
        &self,
        session: &Session,
        worktree: &Path,
    ) -> Result<(), BrokerOpError> {
        if session.origin != SessionOrigin::Spawned || !worktree.join(".jj").exists() {
            return Ok(());
        }
        // Never a reason to keep the checkout: the failure is recorded and
        // the orphan lane forgets the workspace once the directory is gone.
        if let Err(reason) = crate::vcs::VcsBackend::JjColocated.forget_session_workspace(
            self.main_root(),
            &session.branch,
            worktree,
        ) {
            crate::vcs::record_forget_failure(
                self.main_root(),
                &format!("session {}", session.id),
                &reason,
            );
        }
        Ok(())
    }

    pub(super) fn remove_registered_checkout(
        &self,
        session: &Session,
        worktree: &Path,
        force: bool,
    ) -> Result<(), BrokerOpError> {
        if session.origin == SessionOrigin::Spawned {
            self.repo.worktree_remove_registered(worktree, force)?;
        } else {
            self.repo
                .worktree_remove_registered_without_jj_forget(worktree, force)?;
        }
        Ok(())
    }
}
