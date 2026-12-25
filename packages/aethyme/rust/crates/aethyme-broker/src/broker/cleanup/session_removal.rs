//! Removing the checkouts of one or many cleaned sessions.

use super::*;

impl Broker {
    /// Remove every currently eligible worktree from a read-only cleanup
    /// plan. Apply revalidates each worktree independently and never forces a
    /// dirty, adopted, symlinked, or unrepresented checkout.
    pub fn cleanup_cleaned_worktrees(
        &mut self,
        apply: bool,
        confirm: Option<&str>,
    ) -> Result<CleanupSweepReport, BrokerOpError> {
        self.cleanup_cleaned_worktrees_scoped(apply, confirm, None)
    }

    /// Plan and apply a fixed, explicitly bounded set of old closed sessions.
    pub fn cleanup_cleaned_worktrees_scoped(
        &mut self,
        apply: bool,
        confirm: Option<&str>,
        scope: Option<(i64, i64, u32)>,
    ) -> Result<CleanupSweepReport, BrokerOpError> {
        let plan = if let Some((before, after, limit)) = scope {
            if before <= 0 || after < 0 || limit == 0 || limit > 1000 {
                return Err(BrokerOpError::CleanupInvalidScope);
            }
            self.cleanup_plan_scanned_core(
                crate::SizeScan::Measure,
                None,
                None,
                &mut crate::representation::LandingVerdictCache::default(),
                crate::measurement::load_size_records(&self.main_root),
                true,
                scope,
            )?
        } else {
            self.cleanup_plan()?
        };
        let mut removed_session_ids = Vec::new();
        let mut failures = Vec::new();
        let mut artifact_directories_reclaimed = 0usize;
        let mut artifact_bytes_reclaimed = 0u64;
        if apply {
            let confirm = confirm.ok_or(BrokerOpError::CleanupConfirmationNotSha256)?;
            if confirm.len() != 64 || !confirm.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(BrokerOpError::CleanupConfirmationNotSha256);
            }
            if confirm != plan.digest {
                return Err(BrokerOpError::CleanupConfirmationMismatch {
                    actual: confirm.into(),
                });
            }
            for item in plan.worktrees.iter().filter(|item| item.eligible()) {
                match self.cleanup_scoped(item.session_id, scope.map(|s| s.0)) {
                    Ok(()) => removed_session_ids.push(item.session_id),
                    Err(error) => failures.push(CleanupSweepFailure {
                        session_id: item.session_id,
                        reason: error.to_string(),
                    }),
                }
            }
            // A checkout that must stay still loses its rebuildable build
            // output, through the same guarded lane `finish` uses.
            let _span = crate::phase_telemetry::span("cleanup_kept_worktree_artifact_reclaim");
            for item in plan.worktrees.iter().filter(|item| {
                item.worktree_present && !removed_session_ids.contains(&item.session_id)
            }) {
                match self.reclaim_closed_session_artifacts(item.session_id) {
                    Ok(outcome) => {
                        artifact_directories_reclaimed += outcome.directories_reclaimed;
                        artifact_bytes_reclaimed += outcome.observed_logical_file_bytes;
                    }
                    Err(error) => failures.push(CleanupSweepFailure {
                        session_id: item.session_id,
                        reason: format!("build output was not reclaimed: {error}"),
                    }),
                }
            }
        }
        Ok(CleanupSweepReport {
            applied: apply,
            plan,
            removed_session_ids,
            failures,
            artifact_directories_reclaimed,
            artifact_bytes_reclaimed,
        })
    }

    fn cleanup_scoped(
        &mut self,
        session_id: i64,
        before: Option<i64>,
    ) -> Result<(), BrokerOpError> {
        if before.is_none() {
            return self.cleanup(session_id, false);
        }
        let initial_session = self.store.session(session_id)?;
        let _lifecycle_claim = self.claim_worktree_lifecycle()?;
        let session = self.store.session(session_id)?;
        ensure_lifecycle_session_unchanged(session_id, &initial_session, &session)?;
        let before = before.expect("scoped cutoff is present");
        if session.closed_at.is_none_or(|closed| closed >= before)
            || self
                .store
                .cleaned_sessions()?
                .iter()
                .any(|other| other.worktree_path == session.worktree_path && other.id > session.id)
        {
            return Err(BrokerOpError::DirtyWorktree {
                id: session_id,
                reason: "checkout was reused or its closure no longer meets the cutoff; review a new cleanup plan".into(),
            });
        }
        self.cleanup_under_lifecycle_claim(&session, false, None)
    }

    pub fn cleanup(&mut self, session_id: i64, force: bool) -> Result<(), BrokerOpError> {
        let initial_session = self.store.session(session_id)?;
        // Adoption and checkout creation take the same repository-wide claim
        // before changing ownership. Hold it from the final proof/live-session
        // checks through Git removal and the terminal database update.
        let _lifecycle_claim = self.claim_worktree_lifecycle()?;
        let session = self.store.session(session_id)?;
        ensure_lifecycle_session_unchanged(session_id, &initial_session, &session)?;
        // A session parked with unsaved work keeps its only copy in the
        // snapshot: cleanup refuses it unless forced, and a force is recorded.
        let discard = self.guard_dirty_parked_close(
            &session,
            force.then_some("cleanup --force of a session parked with unsaved work"),
        )?;
        // Preserve the idempotent success case, but never reinterpret a path
        // that reappeared after recorded cleanup as belonging to this row.
        if session.cleanup_state == crate::SessionCleanupState::Cleaned
            && session.status == SessionStatus::Cleaned
        {
            let worktree_path = Path::new(&session.worktree_path);
            match std::fs::symlink_metadata(worktree_path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.mark_removed_checkout_sessions_cleaned(&[session_id], session_id)?;
                }
                Ok(_) => {
                    return Err(BrokerOpError::CleanupSessionNotTerminal {
                        id: session_id,
                        state: "cleaned; the recorded worktree path has since been recreated"
                            .into(),
                    });
                }
                Err(source) => {
                    return Err(BrokerError::Io {
                        path: worktree_path.to_path_buf(),
                        source,
                    }
                    .into());
                }
            }
            return Ok(());
        }
        self.cleanup_under_lifecycle_claim(&session, force, None)?;
        self.record_dirty_park_discard(&session, discard)
    }
}
