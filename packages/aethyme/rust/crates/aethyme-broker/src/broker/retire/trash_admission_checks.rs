//! Whether a checkout may be moved into the trash.

use super::*;

impl Broker {
    /// What must hold immediately before a checkout is moved into the trash,
    /// checked under the caller's claims: no merge, rebase, cherry-pick,
    /// revert or bisect in progress and no unmerged index entry (that state
    /// lives in the registration the move removes), unless the retirement
    /// lane just archived exactly that state; no process in the checkout,
    /// by the retirement run's observation when one runs on this thread
    /// (a process arriving after it keeps a now-trashed directory, which the
    /// deleter never deletes while it is in use), otherwise by a fresh one;
    /// and commits only the checkout's reflog reaches are pinned under
    /// `refs/aethyme/retired/<session>/`.
    pub(in super::super) fn prepare_checkout_for_trash(
        &self,
        session: &Session,
        worktree: &Path,
    ) -> Result<(), BrokerOpError> {
        let refuse = |reason: String| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason,
        };
        let snapshot_covers = SNAPSHOT_COVERS
            .with(std::cell::Cell::get)
            .filter(|(id, _)| *id == session.id);
        // Inside the retirement lane the checkout was judged before this
        // claim: a `start --reuse` or a new session may have reopened or
        // recreated the path since. Ask again here, under the claim (the
        // holder too where the lane asked it: leftovers of cleaned sessions
        // and abandoned operations).
        if in_retirement_lane() {
            let check_holder = session.cleanup_state == crate::SessionCleanupState::Cleaned
                && !snapshot_covers.is_some_and(|(_, holder_overridden)| holder_overridden);
            let identity_proven =
                IDENTITY_PROVEN_BY_CALLER.with(std::cell::Cell::get) == Some(session.id);
            if let Some(code) =
                self.reused_path_keep_proven(session, worktree, check_holder, identity_proven)
            {
                crate::phase_telemetry::add(
                    "checkout_retirement_reused_path_kept",
                    std::time::Duration::ZERO,
                );
                return Err(refuse(format!(
                    "the checkout's path may have been reused since it was judged ({code})"
                )));
            }
        }
        let orphan = ORPHAN_REMOVAL.with(std::cell::Cell::get);
        match GitRepo::discover(worktree).and_then(|checkout| checkout.operation_in_progress()) {
            Ok(None) => {}
            // An orphan's registration, and the operation state it held, is
            // gone; the snapshot holds its head.
            Err(_) if orphan && snapshot_covers.is_some() => {}
            Ok(Some(_)) if snapshot_covers.is_some() => {}
            Ok(Some(_)) => {
                self.mark_session_in_set(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY, session.id, true);
                return Err(refuse(
                    "a merge, rebase, cherry-pick, revert or bisect is in progress or the index holds unmerged entries".into(),
                ));
            }
            Err(error) => return Err(refuse(format!("cannot read the operation state: {error}"))),
        }
        // `finish` removing its own proven checkout: the finishing caller's
        // shell is usually still in it, and `git worktree remove` deleted
        // the files from under any such process. The move keeps them whole
        // in the trash, and the deleter removes an entry only once no
        // process uses it, so no open-file observation (1 to 14 s) is taken
        // here and a holder does not refuse the move.
        if in_finish_retirement(session.id) {
            crate::phase_telemetry::add(
                "finish_retire_holder_check_deferred_to_deleter",
                std::time::Duration::ZERO,
            );
            return self
                .pin_reflog_only_commits(session.id, worktree)
                .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")));
        }
        if let Some(snapshot) = RUN_PROCESS_USE.with(|cell| cell.borrow().clone()) {
            if let Some(reason) =
                crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, worktree)
            {
                return Err(refuse(format!("a process uses the checkout: {reason}")));
            }
            crate::phase_telemetry::add(
                "checkout_trash_run_process_use_reused",
                std::time::Duration::ZERO,
            );
            return self
                .pin_reflog_only_commits(session.id, worktree)
                .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")));
        }
        // A lane judgement past its slice: refused only after the longer
        // limit, not to waste the archive just written.
        if in_retirement_lane() {
            let snapshot = crate::session_holder::retirement_run_process_use_snapshot_with_limit(
                RETIRE_PROCESS_USE_RETRY_LIMIT,
                RETIRE_PROCESS_USE_RETRY_LIMIT,
            );
            if let Some(reason) =
                crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, worktree)
            {
                return Err(refuse(format!("a process uses the checkout: {reason}")));
            }
            return self
                .pin_reflog_only_commits(session.id, worktree)
                .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")));
        }
        let mut fresh = crate::session_holder::RecordedHolderProcessTable::default();
        match fresh.process_use_snapshot_for_retirement(
            Path::new("/"),
            Some(Instant::now() + RETIRE_PROCESS_USE_BUDGET),
        ) {
            Some(snapshot) => {
                if let Some(reason) =
                    crate::reclaim::open_file_snapshot_blocker_for_worktree(snapshot, worktree)
                {
                    return Err(refuse(format!("a process uses the checkout: {reason}")));
                }
            }
            None => return Err(refuse("process use of the checkout is unknown".into())),
        }
        self.pin_reflog_only_commits(session.id, worktree)
            .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")))
    }
}
