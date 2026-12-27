//! Reserving a session checkout and removing a rolled-back one.

use super::*;

impl Broker {
    /// Reap start reservations whose process died. Runs under the
    /// repository lifecycle claim (`crate::start_reservation` invariant 3).
    pub(super) fn reap_stale_start_reservations(&self) -> crate::start_reservation::ReapReport {
        let report = crate::start_reservation::reap_stale(
            &self.main_root,
            |branch| self.repo.resolve_ref(&format!("refs/heads/{branch}")),
            |branch, base| {
                self.repo
                    .delete_branch_ref_checked(branch, base)
                    .map_err(|error| error.to_string())
            },
        );
        for _ in 0..report.reaped {
            crate::phase_telemetry::add("start_reservation_reaped", std::time::Duration::ZERO);
        }
        for reason in &report.retained {
            eprintln!("warning: {reason}");
        }
        report
    }

    /// Choose a unique slug and reserve its destination and branch. Runs under
    /// the repository lifecycle claim.
    pub(super) fn reserve_session_checkout(
        &self,
        task: &str,
        short_name: Option<&str>,
        root: &Path,
        base: &str,
    ) -> Result<
        (
            String,
            PathBuf,
            String,
            crate::start_reservation::StartReservation,
        ),
        BrokerOpError,
    > {
        // Slug selection skips existing paths, branches and reservations, so a
        // `Taken` here means a directory appeared in between; try the next.
        for _ in 0..8 {
            let slug = self.next_worktree_slug(task, root);
            let worktree_path = self.next_worktree_path(&slug, short_name, root);
            refuse_nested_pool_destination(root, &worktree_path)?;
            let branch = format!("agent/{slug}");
            match crate::start_reservation::reserve(
                &self.main_root,
                &slug,
                &worktree_path,
                &branch,
                base,
            ) {
                Ok(crate::start_reservation::Reserve::Reserved(reservation)) => {
                    return Ok((slug, worktree_path, branch, reservation));
                }
                Ok(crate::start_reservation::Reserve::Taken) => continue,
                Err(source) => {
                    return Err(BrokerOpError::WorktreeRootUnavailable {
                        path: worktree_path,
                        reason: format!("cannot reserve the session checkout: {source}"),
                    });
                }
            }
        }
        Err(BrokerOpError::WorktreeRootUnavailable {
            path: root.to_path_buf(),
            reason: "could not reserve a unique session checkout name".into(),
        })
    }

    /// Undo a reserved checkout whose `git worktree add` failed, then release
    /// the reservation. Takes the repository lifecycle claim (failure only),
    /// so a start of an older binary, which holds the claim until its row is
    /// committed, can never be mid-flight on this path: a row for the path
    /// means it is not ours, and everything is retained.
    pub(super) fn rollback_reserved_session_checkout(
        &self,
        worktree_path: &Path,
        branch: &str,
        base: &str,
        reservation: crate::start_reservation::StartReservation,
    ) -> Vec<String> {
        crate::phase_telemetry::add("start_reservation_rollback", std::time::Duration::ZERO);
        let _claim = match self.claim_worktree_lifecycle() {
            Ok(claim) => claim,
            Err(error) => {
                // Dropping the reservation leaves the leftovers to the next
                // start's reaper, which removes only empty ones.
                return vec![format!(
                    "could not claim the lifecycle lock to roll back {}: {error}; the next start reaps what is safe to remove",
                    worktree_path.display()
                )];
            }
        };
        let recovery = match self
            .store
            .session_for_worktree(&worktree_path.to_string_lossy())
        {
            Ok(Some(session)) => vec![format!(
                "session {} owns {}; retained it and branch {branch}",
                session.id,
                worktree_path.display()
            )],
            Err(error) => vec![format!(
                "could not check whether a session owns {}: {error}; retained it and branch {branch}",
                worktree_path.display()
            )],
            Ok(None) if worktree_path.join(".git").exists() => {
                // Git registered part of the checkout before failing.
                rollback_unregistered_start(&self.repo, worktree_path, branch, base, None)
            }
            Ok(None) => {
                let mut recovery = Vec::new();
                let forgot_jj_workspace = match crate::vcs::VcsBackend::JjColocated
                    .forget_session_workspace(self.main_root(), branch, worktree_path)
                {
                    Ok(()) => true,
                    Err(error) => {
                        recovery.push(format!(
                            "could not forget JJ workspace before removing reserved directory {}: {error}; retained it and branch {branch}",
                            worktree_path.display()
                        ));
                        false
                    }
                };
                if forgot_jj_workspace {
                    match std::fs::remove_dir(worktree_path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => recovery.push(format!(
                            "could not remove reserved directory {}: {error}; retained it",
                            worktree_path.display()
                        )),
                    }
                }
                if forgot_jj_workspace {
                    match self.repo.resolve_ref(&format!("refs/heads/{branch}")) {
                        None => {}
                        Some(tip) if tip == base => {
                            if let Err(error) = self.repo.delete_branch_ref_checked(branch, base) {
                                recovery.push(format!(
                                    "could not delete branch {branch} at its base {base}: {error}"
                                ));
                            }
                        }
                        Some(tip) => recovery.push(format!(
                            "branch {branch} names {tip}, not the base {base}; retained it"
                        )),
                    }
                }
                recovery
            }
        };
        reservation.release();
        recovery
    }
}
