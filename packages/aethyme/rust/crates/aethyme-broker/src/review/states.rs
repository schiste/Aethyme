//! Names of lifecycle states, and satisfied evidence.

use super::*;

pub(super) fn validate_policy_token(name: &str, value: Option<&str>) -> Result<(), BrokerOpError> {
    let Some(value) = value else {
        return review_error(&format!("{name} is required"));
    };
    if value.is_empty() || value.len() > 100 || value.chars().any(char::is_control) {
        return review_error(&format!(
            "{name} must contain 1..=100 non-control characters"
        ));
    }
    Ok(())
}

impl ReviewLifecycleState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DraftOpened => "draft_opened",
            Self::LocalSubmissionVerified => "local_submission_verified",
            Self::ReviewRequested => "review_requested",
            Self::ChangesRequested => "changes_requested",
            Self::ReplacementCommitSubmitted => "replacement_commit_submitted",
            Self::ReviewSatisfied => "review_satisfied",
            Self::ValidationUnlocked => "validation_unlocked",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, crate::BrokerError> {
        match value {
            "draft_opened" => Ok(Self::DraftOpened),
            "local_submission_verified" => Ok(Self::LocalSubmissionVerified),
            "review_requested" => Ok(Self::ReviewRequested),
            "changes_requested" => Ok(Self::ChangesRequested),
            "replacement_commit_submitted" => Ok(Self::ReplacementCommitSubmitted),
            "review_satisfied" => Ok(Self::ReviewSatisfied),
            "validation_unlocked" => Ok(Self::ValidationUnlocked),
            other => Err(crate::BrokerError::InvalidReviewLifecycleState(
                other.into(),
            )),
        }
    }
}

impl ReviewSatisfactionEvidence {
    pub fn is_satisfied(&self) -> bool {
        match self {
            Self::GithubApproval { satisfied, .. } | Self::GithubCheckRun { satisfied, .. } => {
                *satisfied
            }
        }
    }
}
