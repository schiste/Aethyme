//! Removing a checkout through the trash pool.

use super::*;

impl Broker {
    /// The broker-owned pool holding `worktree`, proved by the broker's own
    /// records (the legacy root or a root whose marker names this
    /// repository), when `session` was spawned by the broker, or when the
    /// retirement judgement or verified archive on this thread admitted exactly
    /// this adopted checkout ([`super::retire::adopted_move_admitted`]). `None` for any
    /// other adopted checkout or anything outside a pool: those are never
    /// renamed into a trash.
    pub(crate) fn trash_pool_for(&self, session: &Session, worktree: &Path) -> Option<PathBuf> {
        let owned = match session.origin {
            SessionOrigin::Spawned => self.is_broker_owned_worktree_root_checked(session, worktree),
            SessionOrigin::Adopted => {
                let common_dir = self.main_git_common_dir().ok()?;
                if !super::super::retire::adopted_move_admitted(
                    &self.repo,
                    &common_dir,
                    session.id,
                    worktree,
                ) {
                    return None;
                }
                self.is_broker_pool_child_checked(worktree)
            }
        };
        if !owned.unwrap_or(false) {
            return None;
        }
        worktree.parent().map(Path::to_path_buf)
    }

    /// Remove a checkout whose content the caller's proofs cover (every byte
    /// in Git, in a verified archive, or catalogued regenerable output; or a
    /// `force` discard) by moving it into its pool's trash, O(1), and
    /// dropping its Git registration; the host deleter unlinks it later.
    ///
    /// Immediately before the rename, under the caller's claims: a merge,
    /// rebase, cherry-pick, revert or bisect in progress, or unmerged index
    /// entries, refuse (that state lives in the registration); a fresh
    /// process-use observation must show nobody in the checkout; and commits
    /// only the checkout's reflog still reaches are pinned under
    /// `refs/aethyme/retired/<session>/` so removing the registration loses
    /// none. Without `force`, Git's own refusal stays the last word for a
    /// checkout that gained uncommitted or untracked content. A checkout
    /// outside a broker-owned pool, an adopted one, or one the move refuses is
    /// removed by Git as before, except inside the retirement lane, which
    /// never removes synchronously: it keeps the checkout instead.
    pub(crate) fn remove_checkout_through_trash(
        &self,
        session: &Session,
        worktree: &Path,
        force: bool,
    ) -> Result<(), BrokerOpError> {
        self.remove_checkout_through_trash_classified(session, worktree, force)
            .map_err(|failure| failure.error)
    }

    /// [`Self::remove_checkout_through_trash`], saying whether a failure may
    /// be answered by Git's removal. A refusal of the preparation (an
    /// operation in progress, a process in the checkout, reflog commits that
    /// could not be pinned) and of a JJ checkout's unsaved content may not:
    /// the registration the removal drops is what holds that state. Only the
    /// move itself failing (or being unavailable) may.
    pub(in super::super) fn remove_checkout_through_trash_classified(
        &self,
        session: &Session,
        worktree: &Path,
        force: bool,
    ) -> Result<(), TrashRemoveFailure> {
        let fallback = |error: BrokerOpError| TrashRemoveFailure {
            error,
            git_fallback: true,
        };
        let preserved = |error: BrokerOpError| TrashRemoveFailure {
            error,
            git_fallback: false,
        };
        // The retirement lane keeps what the move refuses, and `finish`
        // falls back to Git's removal itself (counted once there): neither
        // gets a fallback here.
        let no_fallback = super::super::retire::in_retirement_lane()
            || super::super::retire::in_finish_retirement(session.id);
        let jj_workspace =
            session.origin == SessionOrigin::Spawned && worktree.join(".jj").exists();
        let refuse = |reason: String| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason,
        };
        if !force {
            let clean = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root())
                .ok()
                .and_then(|policy| {
                    crate::auto_cleanup::uncommitted_reason(
                        worktree,
                        None,
                        self.main_root(),
                        &policy,
                    )
                    .ok()
                })
                .is_some_and(|reason| reason.is_none());
            if !clean {
                crate::phase_telemetry::add(
                    "checkout_trash_declined_unclean",
                    std::time::Duration::ZERO,
                );
                if jj_workspace {
                    return Err(preserved(refuse(
                        "the JJ checkout has uncommitted content; preserved the workspace and its metadata".into(),
                    )));
                }
                if no_fallback {
                    return Err(fallback(refuse(
                        "the checkout changed since it was judged".into(),
                    )));
                }
                self.remove_registered_checkout(session, worktree, false)
                    .map_err(fallback)?;
                return Ok(());
            }
        }
        let Some(pool) = self.trash_pool_for(session, worktree) else {
            crate::phase_telemetry::add("checkout_trash_outside_pool", std::time::Duration::ZERO);
            if no_fallback {
                return Err(fallback(refuse(
                    "the checkout is not inside a broker-owned pool".into(),
                )));
            }
            self.remove_registered_checkout(session, worktree, force)
                .map_err(fallback)?;
            return Ok(());
        };
        // An operation in progress, a process in the checkout, or reflog
        // commits that cannot be pinned keep it: never a Git fallback.
        self.prepare_checkout_for_trash(session, worktree)
            .map_err(preserved)?;
        // Retirement already holds the repository lifecycle claim. Wait only
        // a moment behind a workspace add, and never move a checkout before
        // admission.
        let retirement_forget = if jj_workspace && super::super::retire::in_retirement_lane() {
            Some(
                crate::vcs::WorkspaceForget::try_retirement(self.main_root(), &session.branch)
                    .map_err(|reason| {
                        crate::phase_telemetry::add(
                            "checkout_retirement_jj_deferred",
                            std::time::Duration::ZERO,
                        );
                        preserved(refuse(reason))
                    })?,
            )
        } else {
            None
        };
        let moved = self
            .main_git_common_dir()
            .map_err(|error| error.to_string())
            .and_then(|common_dir| {
                crate::checkout_trash::move_worktree_to_trash(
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
                    // The checkout already left its place: a failed forget
                    // is recorded, and the orphan lane forgets it later.
                    let forgot = match retirement_forget {
                        Some(guard) => guard.forget(),
                        None => crate::vcs::VcsBackend::JjColocated
                            .forget_session_workspace_by_branch(self.main_root(), &session.branch),
                    };
                    if let Err(reason) = forgot {
                        crate::vcs::record_forget_failure(
                            self.main_root(),
                            &format!("session {}", session.id),
                            &reason,
                        );
                    }
                }
                self.note_checkout_trashed(&trashed);
                if super::super::retire::in_finish_retirement(session.id) {
                    crate::phase_telemetry::add("finish_retire_trashed", std::time::Duration::ZERO);
                }
                Ok(())
            }
            Err(reason) => {
                crate::phase_telemetry::add("checkout_trash_refused", std::time::Duration::ZERO);
                if no_fallback {
                    return Err(fallback(refuse(reason)));
                }
                crate::phase_telemetry::add(
                    "checkout_trash_fell_back_to_git",
                    std::time::Duration::ZERO,
                );
                self.remove_registered_checkout(session, worktree, force)
                    .map_err(fallback)?;
                Ok(())
            }
        }
    }
}
