//! Lifecycle reports, digests and errors.

use super::*;

pub(super) fn snapshot_digest(snapshot: &ReviewProviderSnapshot) -> String {
    let evidence = serde_json::to_vec(&snapshot.satisfaction_evidence)
        .expect("review satisfaction evidence is serializable");
    let mut bytes = format!(
        "{}\0{}\0{}\0{}\0{}\0{}\0{}\0",
        snapshot.repository,
        snapshot.pr_number,
        snapshot.target_branch,
        snapshot.head_sha,
        snapshot.state,
        snapshot.is_draft,
        snapshot.review_decision.as_deref().unwrap_or("")
    )
    .into_bytes();
    bytes.extend(evidence);
    crate::sha256_bytes(&bytes)
}

pub(super) fn display_slug(repository: &str) -> String {
    repository
        .strip_prefix("github.com/")
        .unwrap_or(repository)
        .to_string()
}

pub(super) fn report(
    policy: ReviewPolicy,
    lifecycle: ReviewLifecycle,
    changed: bool,
    operation_id: Option<i64>,
) -> ReviewLifecycleReport {
    let next_action = match lifecycle.state {
        ReviewLifecycleState::DraftOpened => {
            format!("aethyme broker submit --session {}", lifecycle.session_id)
        }
        ReviewLifecycleState::LocalSubmissionVerified
        | ReviewLifecycleState::ReplacementCommitSubmitted => {
            format!(
                "aethyme broker advanced review request --session {}",
                lifecycle.session_id
            )
        }
        ReviewLifecycleState::ReviewRequested => {
            format!(
                "aethyme broker advanced review show --session {}",
                lifecycle.session_id
            )
        }
        ReviewLifecycleState::ChangesRequested => {
            "commit the replacement through the accepted session, then submit it".into()
        }
        ReviewLifecycleState::ReviewSatisfied => {
            format!(
                "aethyme broker advanced review unlock --session {}",
                lifecycle.session_id
            )
        }
        ReviewLifecycleState::ValidationUnlocked => "validation is explicitly unlocked".into(),
    };
    ReviewLifecycleReport {
        policy,
        lifecycle,
        changed,
        operation_id,
        non_blocking_feedback: true,
        next_action,
    }
}

pub(super) fn review_error<T>(reason: &str) -> Result<T, BrokerOpError> {
    Err(BrokerOpError::ReviewLifecycle {
        reason: reason.into(),
    })
}
