//! Recording a submission and requesting review.

use super::*;

impl Broker {
    pub(crate) fn record_review_submission(
        &mut self,
        entry: &MergeQueueEntry,
    ) -> Result<(), BrokerOpError> {
        let policy = ReviewPolicy::load(&self.main_root_path())?;
        if !policy.enabled {
            return Ok(());
        }
        let Some(current) = self
            .store()
            .review_lifecycle_for_session(entry.session_id)?
        else {
            return Ok(());
        };
        let next = match current.state {
            ReviewLifecycleState::DraftOpened => ReviewLifecycleState::LocalSubmissionVerified,
            ReviewLifecycleState::ChangesRequested if current.commit_sha == entry.head_commit => {
                return Ok(());
            }
            ReviewLifecycleState::ChangesRequested => {
                ReviewLifecycleState::ReplacementCommitSubmitted
            }
            _ if current.commit_sha == entry.head_commit => return Ok(()),
            _ => {
                return review_error(&format!(
                    "session {} has review state {} at {}; a new submission is allowed only after changes_requested",
                    entry.session_id,
                    current.state.as_str(),
                    current.commit_sha
                ));
            }
        };
        self.store().transition_review_lifecycle(
            current.id,
            current.state,
            next,
            Some(entry.id),
            &entry.head_commit,
            None,
            None,
            now_ms(),
        )?;
        Ok(())
    }

    pub fn request_review(
        &mut self,
        session_id: i64,
        snapshot: &ReviewProviderSnapshot,
        now: i64,
    ) -> Result<ReviewLifecycleReport, BrokerOpError> {
        let policy = ReviewPolicy::load(&self.main_root_path())?;
        require_enabled(&policy)?;
        let current = required_live_lifecycle(self, session_id)?;
        if matches!(
            current.state,
            ReviewLifecycleState::ReviewRequested
                | ReviewLifecycleState::ReviewSatisfied
                | ReviewLifecycleState::ValidationUnlocked
        ) {
            validate_snapshot_identity(&current, snapshot)?;
            return Ok(report(policy, current, false, None));
        }
        if !matches!(
            current.state,
            ReviewLifecycleState::LocalSubmissionVerified
                | ReviewLifecycleState::ReplacementCommitSubmitted
        ) {
            return review_error(
                "review cannot be requested before a successful broker submission",
            );
        }
        validate_snapshot_identity(&current, snapshot)?;
        let operation_id = if current.state == ReviewLifecycleState::LocalSubmissionVerified {
            if !snapshot.is_draft {
                return review_error(
                    "initial ready transition requires the pull request to still be draft",
                );
            }
            let operation = self.run_coordinated_operation(CoordinatedCommand {
                session_id,
                provider: OperationProvider::Github,
                repository: Some(display_slug(&current.repository)),
                resolved_target: None,
                scope: Some(format!("pull_request:{}", current.pr_number)),
                declared_effect: Some(OperationEffect::Write),
                destructive_confirmed: false,
                cross_session: None,
                ref_write_acknowledged: false,
                authorization_reason: Some("explicit review lifecycle request transition".into()),
                args: vec!["pr".into(), "ready".into(), current.pr_number.to_string()],
            })?;
            if operation.operation.status != OperationStatus::Succeeded {
                return review_error(
                    "GitHub ready-for-review transition was not proven successful",
                );
            }
            Some(operation.operation.id)
        } else {
            if snapshot.is_draft {
                return review_error(
                    "replacement review restart requires the pull request to remain non-draft",
                );
            }
            None
        };
        let lifecycle = self.store().transition_review_lifecycle(
            current.id,
            current.state,
            ReviewLifecycleState::ReviewRequested,
            current.queue_entry_id,
            &current.commit_sha,
            Some(&snapshot_digest(snapshot)),
            operation_id,
            now,
        )?;
        Ok(report(policy, lifecycle, true, operation_id))
    }
}
