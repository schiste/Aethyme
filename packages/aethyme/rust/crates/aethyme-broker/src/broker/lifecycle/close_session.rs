//! Closing a session row and what it holds.

use super::*;

impl Broker {
    pub(super) fn close_with_duplicate(
        &mut self,
        session_id: i64,
        duplicate_of: Option<i64>,
    ) -> Result<(), BrokerOpError> {
        let should_wake_checkout_cleanup = {
            let initial_session = self.store.session(session_id)?;
            let _lifecycle_claim = self.claim_worktree_lifecycle()?;
            let session = self.store.session(session_id)?;
            super::super::cleanup::ensure_lifecycle_session_unchanged(
                session_id,
                &initial_session,
                &session,
            )?;
            if session.cleanup_state == crate::SessionCleanupState::Cleaned
                && session.status == SessionStatus::Cleaned
            {
                return Ok(());
            }
            if let Some(other_session_id) = duplicate_of {
                if session.status.is_closed() {
                    return Ok(());
                }
                if !self.duplicate_work_for(&session).iter().any(|candidate| {
                    candidate.session_id == other_session_id
                        && matches!(
                            candidate.status,
                            SessionStatus::Active | SessionStatus::Idle
                        )
                }) {
                    return Err(BrokerOpError::InvalidSessionNote {
                        reason:
                            "the named live session is absent from the broker's duplicate-work evidence"
                                .into(),
                    });
                }
                if let Some((head, unpushed_commits)) = self.unpushed_close_check(&session) {
                    return Err(BrokerOpError::UnpushedSessionWork {
                        session_id,
                        branch: session.branch,
                        head,
                        unpushed_commits,
                    });
                }
                let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
                if checkout.root() != Path::new(&session.worktree_path)
                    || checkout.main_root()? != self.main_root()
                    || checkout.current_branch()? != session.branch
                    || !checkout.uncommitted_summary()?.is_empty()
                    || session.diff_base.as_deref() != Some(checkout.head_commit()?.as_str())
                {
                    return Err(BrokerOpError::InvalidSessionNote {
                        reason:
                            "recording duplicate work avoided requires an unchanged registered checkout"
                                .into(),
                    });
                }
            }
            let cleanup_request = self.checkout_cleanup_request_policy(&session);
            if session.cleanup_state != crate::SessionCleanupState::Closed
                || !session.status.is_closed()
                || (session.origin == crate::SessionOrigin::Spawned && cleanup_request.is_some())
            {
                // The store variant is idempotent for an already-closed
                // Spawned row: it repairs an older missing outbox without
                // moving the original close timestamp or emitting a second
                // status transition.
                self.store.set_session_status_with_cleanup_and_duplicate(
                    session_id,
                    SessionStatus::Closed,
                    None,
                    cleanup_request.map(|request| request.grace_hours),
                    cleanup_request.is_some_and(|request| request.compact_checkout),
                    duplicate_of,
                )?;
            }
            session.origin == crate::SessionOrigin::Spawned && cleanup_request.is_some()
        };
        // The terminal row and owed cleanup request commit together. Waking
        // the global worker happens only after releasing the lifecycle claim;
        // the per-session not-before time and fresh proofs still gate removal.
        if should_wake_checkout_cleanup {
            crate::warn_unrecorded(
                "wake post-close checkout cleanup",
                self.request_checkout_cleanup_after_close(session_id)
                    .map(|_| ()),
            );
        }
        // Closing must not fail because a best-effort artifact sweep did;
        // report the failure instead of discarding it.
        crate::warn_unrecorded(
            "reclaim a closed session's build artifacts",
            self.reclaim_closed_session_artifacts(session_id),
        );
        self.note_session_scratch_closed(session_id);
        Ok(())
    }

    /// Ordinary starts are intentionally anchored to integration. A caller
    /// that explicitly identifies a pull request must use the routed review
    /// adapter, which provisions and verifies that pull request's exact head.
    pub(crate) fn reject_integration_based_review_task(
        pull_request: Option<i64>,
    ) -> Result<(), BrokerOpError> {
        if let Some(pull_request) = pull_request {
            return Err(BrokerOpError::ReviewRequiresPullRequestHead { pull_request });
        }
        Ok(())
    }
}
