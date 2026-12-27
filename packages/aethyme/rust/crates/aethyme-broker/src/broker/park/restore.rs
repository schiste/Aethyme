//! Restoring a parked checkout.

use super::*;

impl Broker {
    /// Recreate the checkout of the parked open session `session_id` at its
    /// recorded path: from the local branch, else the remote-tracking branch,
    /// else the recorded commit. Verifies the HEAD, flags the preparation
    /// stale and clears the parked record. `Ok(None)` when the session is not
    /// parked. A failure removes what the restore made (the checkout, and a branch it
    /// created), keeps the record and says how to retry.
    pub(crate) fn restore_parked_checkout(
        &self,
        session_id: i64,
    ) -> Result<Option<ParkRestore>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("checkout_park_restore");
        let Some(parked) = self.parked_checkout(session_id) else {
            return Ok(None);
        };
        let session = self.store_ref().session(session_id)?;
        let retry = self.parked_restore_command(session_id);
        let refuse = |reason: String| {
            crate::phase_telemetry::add("checkout_park_restore_failed", Duration::ZERO);
            BrokerOpError::DirtyWorktree {
                id: session_id,
                reason: format!("{reason}; next_action: run `{retry}` again once it is resolved"),
            }
        };
        if session.cleanup_state != crate::SessionCleanupState::Open {
            // Closed since: it closes without a checkout.
            self.forget_parked(session_id);
            return Ok(None);
        }
        let Some(_claim) = self.try_claim_worktree_lifecycle("retire")? else {
            return Err(refuse(
                "another checkout lifecycle operation is running (a retirement run or another restore); retry in a few seconds".into(),
            ));
        };
        let restored = self
            .recreate_parked_checkout(&session, &parked)
            .map_err(refuse)?;
        self.forget_parked(session_id);
        self.mark_session_in_set(
            super::super::retire::CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY,
            session_id,
            false,
        );
        crate::phase_telemetry::add("checkout_park_restored", Duration::ZERO);
        crate::phase_telemetry::add(
            match restored.source {
                "the local branch" => "checkout_park_restored_local",
                "the remote branch" => "checkout_park_restored_remote",
                "the recorded commit" => "checkout_park_restored_commit",
                "its snapshot" => "checkout_park_restored_snapshot",
                _ => "checkout_park_restored_already_present",
            },
            Duration::ZERO,
        );
        Ok(Some(restored))
    }

    /// Accept a checkout already at the recorded path: a registered worktree
    /// of the session branch whose HEAD is the parked commit or descends from
    /// it (a crash between the record and the move, or work done since).
    pub(super) fn accept_existing_checkout(
        &self,
        parked: &ParkedCheckout,
        path: &Path,
    ) -> Result<ParkRestore, String> {
        let refuse = || {
            crate::phase_telemetry::add(
                "checkout_park_restore_refused_path_exists",
                Duration::ZERO,
            );
            format!(
                "cannot restore the parked checkout: {} exists and is not a checkout of branch {} at or after {}",
                path.display(),
                parked.branch,
                parked.head
            )
        };
        if neutered(ParkCheck::AcceptExisting) {
            return Err(refuse());
        }
        let repo = self.repo_handle();
        let registered = repo
            .worktree_paths()
            .map(|paths| paths.iter().any(|known| same_path(known, path)))
            .unwrap_or(false);
        let checkout = crate::git::GitRepo::discover(path).map_err(|_| refuse())?;
        let on_branch = checkout.current_branch().ok().as_deref() == Some(parked.branch.as_str());
        let head = checkout.head_commit().map_err(|_| refuse())?;
        let descends = head == parked.head
            || matches!(repo.is_ancestor_checked(&parked.head, &head), Ok(true));
        if !registered || !on_branch || !descends {
            return Err(refuse());
        }
        Ok(ParkRestore {
            path: path.to_path_buf(),
            head,
            source: "the checkout already there",
            next_action: None,
            snapshot: None,
        })
    }

    /// Recreate the checkout of a park that held unsaved work: the session
    /// branch (or its saved HEAD, on a `<branch>-restored` branch, when the
    /// branch does not hold it) checked out at `path`, then the snapshot
    /// applied with `git stash apply --index` and verified, exactly as a
    /// retired checkout's reuse does it. A restore that conflicts or does not
    /// verify leaves the checkout as it is, says so in `restore.snapshot`, and
    /// keeps the snapshot ref.
    pub(super) fn recreate_parked_checkout_from_snapshot(
        &self,
        session: &Session,
        parked: &ParkedCheckout,
        path: &Path,
    ) -> Result<ParkRestore, String> {
        // The record names the snapshot that holds the work: the live ref must
        // still be that one, or nothing is created and the record stays.
        let live = self
            .repo_handle()
            .resolve_ref(&super::super::snapshot::snapshot_ref(session.id));
        if live.as_deref() != parked.snapshot.as_deref() {
            crate::phase_telemetry::add("checkout_park_restore_snapshot_missing", Duration::ZERO);
            return Err(format!(
                "cannot restore the parked checkout: its snapshot {} is {} (the park recorded {}); nothing was changed",
                super::super::snapshot::snapshot_ref(session.id),
                live.as_deref()
                    .map_or("gone".to_string(), |oid| format!("now {oid}")),
                parked.snapshot.as_deref().unwrap_or("none"),
            ));
        }
        let stale_registration = self
            .repo_handle()
            .worktree_paths()
            .map(|paths| paths.iter().any(|known| same_path(known, path)))
            .unwrap_or(false);
        if stale_registration {
            crate::phase_telemetry::add("checkout_park_restore_stale_registration", Duration::ZERO);
            self.repo
                .worktree_remove_registered(path, true)
                .map_err(|error| {
                    format!(
                        "cannot restore the parked checkout: the registration left for the missing folder could not be removed ({error})"
                    )
                })?;
        }
        drop(super::super::retire::take_last_checkout_restore());
        self.recreate_checkout_from_snapshot(session, path)
            .map_err(|reason| format!("cannot restore the parked checkout: {reason}"))?;
        let report = super::super::retire::peek_last_checkout_restore();
        // A restore that applied nothing (the snapshot could not be read or
        // applied at all) leaves no checkout and keeps the record; one that
        // applied (restored, moved base) or conflicted has put the work back
        // or into the checkout, and the ref is kept.
        if report
            .as_ref()
            .and_then(|report| report.snapshot.as_ref())
            .is_some_and(|snapshot| snapshot.status == "snapshot_restore_failed")
        {
            let removed = self.repo.worktree_remove_registered(path, true);
            // The branch the failed restore created goes with its checkout (a
            // branch left behind would make the next restore believe it
            // existed); one that was there before is never touched.
            let created = report
                .as_ref()
                .and_then(|report| report.snapshot.as_ref())
                .and_then(|snapshot| snapshot.created_branch.clone());
            let mut left_behind = removed.err().map_or(String::new(), |error| {
                format!("; the checkout it made could not be removed ({error})")
            });
            if let Some(branch) = created
                && !neutered(ParkCheck::BranchCleanup)
            {
                match super::super::retire::run_git_text(
                    self.main_root(),
                    &["branch", "-D", &branch],
                ) {
                    Ok(_) => crate::phase_telemetry::add(
                        "checkout_park_restore_branch_removed",
                        Duration::ZERO,
                    ),
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "checkout_park_restore_cleanup_failed",
                            Duration::ZERO,
                        );
                        left_behind.push_str(&format!(
                            "; the branch it created could not be removed ({error})"
                        ));
                    }
                }
            }
            return Err(format!(
                "cannot restore the parked checkout: snapshot_restore_failed for {}; the parked record and the snapshot are kept{left_behind}",
                super::super::snapshot::snapshot_ref(session.id),
            ));
        }
        let head = crate::git::GitRepo::discover(path)
            .ok()
            .and_then(|checkout| checkout.head_commit().ok())
            .unwrap_or_default();
        Ok(ParkRestore {
            path: path.to_path_buf(),
            head,
            source: "its snapshot",
            next_action: report
                .as_ref()
                .and_then(|report| report.next_action.clone()),
            snapshot: report,
        })
    }
}
