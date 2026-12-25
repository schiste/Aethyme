//! Stored names of event kinds and watch statuses.

use super::*;

impl RepositoryEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::ReadyForReview => "ready_for_review",
            Self::Reopened => "reopened",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().replace('-', "_").as_str() {
            "opened" => Ok(Self::Opened),
            "ready_for_review" | "ready" => Ok(Self::ReadyForReview),
            "reopened" => Ok(Self::Reopened),
            other => Err(format!(
                "unknown repository event {other:?}; expected opened, ready_for_review or reopened"
            )),
        }
    }
}

impl RepositoryWatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Stopped => "stopped",
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self, BrokerError> {
        match value {
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            "stopped" => Ok(Self::Stopped),
            _ => Err(BrokerError::InvalidEnumValue {
                field: "repository_watches.status",
                value: value.into(),
            }),
        }
    }
}
