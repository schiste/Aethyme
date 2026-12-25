//! Recreating or restoring a retired checkout.

use super::*;

impl Broker {
    /// Recreate the checkout of a session whose checkout was retired, at its
    /// recorded `path`, so `start --reuse` can go on there: from its recovery
    /// archive, or from the session branch when there is proven to be none.
    /// `Ok(false)` when no retired session names `path`. When it cannot be
    /// told whether an archive holds leftovers of that session, nothing
    /// changes and the error says what to do; a restore that fails puts the
    /// tombstone back.
    pub(crate) fn recreate_retired_checkout(&self, path: &Path) -> Result<bool, BrokerOpError> {
        let Some(session) = self
            .store_ref()
            .latest_session_for_worktree_any_state(&path.to_string_lossy())?
        else {
            return Ok(false);
        };
        // A parked session is open: its checkout comes back from its pushed
        // branch (see `park`), not from a retirement archive.
        if session.cleanup_state == crate::SessionCleanupState::Open
            && self.parked_checkout(session.id).is_some()
        {
            return self
                .restore_parked_checkout(session.id)
                .map(|restored| restored.is_some());
        }
        let refuse = |reason: String| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason,
        };
        // A restore that neither completed nor cleaned up after itself:
        // nothing is adopted or recreated at the path until it is resolved.
        if crate::cleanup_resolve::restore_incomplete(path) {
            return Err(refuse(restore_incomplete_reason(path)));
        }
        // An adopted checkout comes back only when the retirement lane took
        // it: its snapshot says so. Any other missing adopted checkout was
        // removed by somebody else.
        if session.cleanup_state != crate::SessionCleanupState::Cleaned
            || (session.origin != crate::SessionOrigin::Spawned
                && self
                    .repo_handle()
                    .resolve_ref(&super::super::snapshot::snapshot_ref(session.id))
                    .is_none())
        {
            return Ok(false);
        }
        let retry = super::super::tombstone::restore_command(path);
        let tombstone = super::super::tombstone::read_checkout_tombstone(path).map_err(|error| {
            refuse(format!(
                "cannot read what is at {} ({error}); nothing was changed: once it is readable, run `{retry}` again",
                path.display()
            ))
        })?;
        // What a command killed while it removed or wrote the tombstone left:
        // nothing but an empty directory (or an empty note).
        let leftover = tombstone.is_none() && super::super::tombstone::is_tombstone_leftover(path);
        if tombstone.is_none() && path.exists() && !leftover {
            return Ok(false);
        }
        let Some(_claim) = self.try_claim_worktree_lifecycle("retire")? else {
            return Err(refuse(
                "another checkout lifecycle operation is running; retry in a moment".into(),
            ));
        };
        let branch_exists = || {
            self.repo_handle()
                .resolve_ref(&format!("refs/heads/{}", session.branch))
                .is_some()
        };
        // Which archive, before anything changes: the tombstone may be the
        // only thing that names it.
        let named = tombstone
            .as_deref()
            .and_then(super::super::tombstone::note_archive);
        let archive = match self.lookup_recovery_archive(session.id, named.as_deref()) {
            ArchiveLookup::Found(archive) => Some(archive),
            ArchiveLookup::NoneProven => None,
            ArchiveLookup::Unknown(unknown) => {
                crate::phase_telemetry::add(
                    "checkout_restore_refused_archive_unknown",
                    std::time::Duration::ZERO,
                );
                let committed = if branch_exists() {
                    format!(
                        "For the committed work alone, meanwhile: `git worktree add --detach <new path> {}`",
                        session.branch
                    )
                } else {
                    format!(
                        "Its branch {} is not there: its commits may be in that archive too",
                        session.branch
                    )
                };
                return Err(refuse(format!(
                    "cannot tell whether a recovery archive holds uncommitted work of this session: {}; nothing was changed. {}, then run `{retry}` again. {committed}",
                    unknown.reason, unknown.next
                )));
            }
        };
        let snapshot_exists = archive.is_none()
            && self
                .repo_handle()
                .resolve_ref(&super::super::snapshot::snapshot_ref(session.id))
                .is_some();
        if archive.is_none() && !snapshot_exists && !branch_exists() {
            return Err(refuse(format!(
                "the checkout was retired and its branch {} no longer exists",
                session.branch
            )));
        }
        // A leftover has no note to put back if the restore fails.
        if leftover && !super::super::tombstone::remove_tombstone_leftover(path) {
            return Err(refuse(format!(
                "cannot remove the empty directory at {} to restore the checkout there",
                path.display()
            )));
        }
        // The tombstone goes now, under the claim, so the checkout comes back
        // at the same path (Git's registration was removed when it was
        // retired).
        if let Some(note) = tombstone.as_deref()
            && !super::super::tombstone::remove_checkout_tombstone_holding(path, note)
        {
            return Err(refuse(format!(
                "cannot remove the tombstone at {} to restore the checkout there",
                path.display()
            )));
        }
        let restored = match archive.as_deref() {
            Some(archive) => self.restore_retired_checkout(&session, archive, path),
            None if snapshot_exists => self.recreate_checkout_from_snapshot(&session, path),
            None => self.recreate_checkout_from_branch(&session, path),
        };
        // Nothing came back: the tombstone goes back, as it was.
        restored.map(|()| true).map_err(|reason| {
            let Some(note) = tombstone.as_deref() else {
                return refuse(reason);
            };
            match super::super::tombstone::write_tombstone_note(path, note) {
                Ok(()) => refuse(reason),
                Err(error) => {
                    crate::phase_telemetry::add(
                        "checkout_restore_tombstone_lost",
                        std::time::Duration::ZERO,
                    );
                    refuse(format!(
                        "{reason}; the tombstone at {} could not be put back ({error}); it said:\n{note}",
                        path.display()
                    ))
                }
            }
        })
    }

    /// Bring a checkout retired with a recovery archive back from it: the
    /// same commits, staged and unstaged changes, untracked and protected
    /// ignored files, each checked against the manifest. A failed restore
    /// removes the partial checkout and keeps the archive.
    fn restore_retired_checkout(
        &self,
        session: &Session,
        archive: &Path,
        path: &Path,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        let restored = crate::cleanup_resolve::restore_recovery_archive(
            self.main_root(),
            archive,
            path,
            &session.branch,
        )
        .map_err(|reason| {
            format!(
                "the checkout was retired with a recovery archive and restoring it failed ({reason}); the archive is kept: restore it as {} describes",
                archive.join("README.md").display()
            )
        })?;
        crate::phase_telemetry::add("checkout_retirement_restored_for_reuse", started.elapsed());
        // Regenerable directories are never archived: the restored
        // checkout's preparation reads stale, with the same loud notice and
        // next action as an idle strip.
        let next_action = self.flag_restored_dependencies(path, session.id);
        LAST_CHECKOUT_RESTORE.with(|cell| {
            let mut report = CheckoutRestored::new(path, archive, &session.branch, &restored);
            report.next_action = next_action;
            *cell.borrow_mut() = Some(report);
        });
        crate::phase_telemetry::attach(
            "checkout_restore",
            serde_json::json!({
                "session_id": session.id,
                "head": restored.head,
                "bundle_used": restored.bundle_used,
                "branch_recreated": restored.branch_recreated,
                "staged_patch_bytes": restored.staged_patch_bytes,
                "unstaged_patch_bytes": restored.unstaged_patch_bytes,
                "untracked_files": restored.untracked_files,
                "ignored_files": restored.ignored_files,
                "detached_branch_tip": restored.detached_branch_tip,
            }),
        );
        Ok(())
    }

    /// Whether the snapshot's HEAD commit is missing from the session
    /// branch (a detached HEAD with local commits, or a branch force-moved
    /// away from it), or, with the branch gone, from the default branch: the
    /// work is then in H alone, which only the snapshot keeps in view.
    pub(in super::super) fn snapshot_head_off_branch(
        &self,
        session: &Session,
        snapshot: &super::super::snapshot::Snapshot,
    ) -> bool {
        if snapshot.unborn {
            return false;
        }
        let repo = self.repo_handle();
        let branch_ref = format!("refs/heads/{}", session.branch);
        let contained = |reference: &str| {
            repo.is_ancestor_checked(&snapshot.head, reference)
                .unwrap_or(false)
        };
        if repo.resolve_ref(&branch_ref).is_some() {
            return !contained(&branch_ref);
        }
        match self.default_branch_tip() {
            Ok((_, local_ref, _)) => !contained(&local_ref),
            Err(_) => true,
        }
    }
}
