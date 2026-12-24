//! Unlocking validation and applying review events.

use super::*;

impl Broker {
    pub fn unlock_review_validation(
        &mut self,
        session_id: i64,
        snapshot: &ReviewProviderSnapshot,
        now: i64,
    ) -> Result<ReviewLifecycleReport, BrokerOpError> {
        let policy = ReviewPolicy::load(&self.main_root_path())?;
        require_enabled(&policy)?;
        let mut current = required_live_lifecycle(self, session_id)?;
        if current.state == ReviewLifecycleState::ValidationUnlocked {
            validate_snapshot(&current, snapshot, false)?;
            require_satisfied_evidence(snapshot)?;
            return Ok(report(policy, current, false, None));
        }
        if current.state == ReviewLifecycleState::ReviewRequested {
            validate_snapshot(&current, snapshot, false)?;
            require_satisfied_evidence(snapshot)?;
            current = self.store().transition_review_lifecycle(
                current.id,
                current.state,
                ReviewLifecycleState::ReviewSatisfied,
                current.queue_entry_id,
                &current.commit_sha,
                Some(&snapshot_digest(snapshot)),
                None,
                now,
            )?;
        } else if current.state != ReviewLifecycleState::ReviewSatisfied {
            return review_error(
                "validation unlock requires review_requested or review_satisfied state",
            );
        }
        validate_snapshot(&current, snapshot, false)?;
        require_satisfied_evidence(snapshot)?;
        let args = match policy.unlock_adapter {
            ValidationUnlockAdapter::GithubLabel => vec![
                "pr".into(),
                "edit".into(),
                current.pr_number.to_string(),
                "--add-label".into(),
                policy.unlock_label.clone(),
            ],
            ValidationUnlockAdapter::GithubWorkflow => vec![
                "workflow".into(),
                "run".into(),
                policy.workflow.clone().expect("validated workflow"),
                "--ref".into(),
                current.commit_sha.clone(),
            ],
            ValidationUnlockAdapter::CloudBuildManualTrigger => {
                return review_error(
                    "cloud_build_manual_trigger is provider-adapter planning only; configure an external adapter without adding GCP credentials to the broker",
                );
            }
        };
        let operation = self.run_coordinated_operation(CoordinatedCommand {
            session_id,
            provider: OperationProvider::Github,
            repository: Some(display_slug(&current.repository)),
            resolved_target: None,
            scope: Some(format!("validation_unlock:pr:{}", current.pr_number)),
            declared_effect: Some(OperationEffect::Write),
            destructive_confirmed: false,
            cross_session: None,
            ref_write_acknowledged: false,
            authorization_reason: Some("explicit review-satisfied validation unlock".into()),
            args,
        })?;
        if operation.operation.status != OperationStatus::Succeeded {
            return review_error("validation unlock outcome was not proven successful");
        }
        let lifecycle = self.store().transition_review_lifecycle(
            current.id,
            current.state,
            ReviewLifecycleState::ValidationUnlocked,
            current.queue_entry_id,
            &current.commit_sha,
            Some(&snapshot_digest(snapshot)),
            Some(operation.operation.id),
            now,
        )?;
        Ok(report(
            policy,
            lifecycle,
            true,
            Some(operation.operation.id),
        ))
    }

    pub(crate) fn apply_review_event(
        &mut self,
        repository: &str,
        pr_number: i64,
        commit_sha: &str,
        event_type: &str,
        evidence_digest: &str,
        now: i64,
    ) -> Result<(), BrokerOpError> {
        let policy = ReviewPolicy::load(&self.main_root_path())?;
        if !policy.enabled {
            return Ok(());
        }
        let Some(current) = self
            .store()
            .review_lifecycle_for_pr(repository, pr_number)?
        else {
            return Ok(());
        };
        if current.commit_sha != commit_sha {
            return Ok(());
        }
        let next = match event_type {
            "review_changes_requested"
                if matches!(
                    current.state,
                    ReviewLifecycleState::ReviewRequested | ReviewLifecycleState::ReviewSatisfied
                ) =>
            {
                ReviewLifecycleState::ChangesRequested
            }
            "review_approved"
                if policy.evidence_adapter == ReviewEvidenceAdapter::GithubApproval
                    && current.state == ReviewLifecycleState::ReviewRequested =>
            {
                ReviewLifecycleState::ReviewSatisfied
            }
            _ => return Ok(()),
        };
        self.store().transition_review_lifecycle(
            current.id,
            current.state,
            next,
            current.queue_entry_id,
            commit_sha,
            Some(evidence_digest),
            None,
            now,
        )?;
        Ok(())
    }
}
