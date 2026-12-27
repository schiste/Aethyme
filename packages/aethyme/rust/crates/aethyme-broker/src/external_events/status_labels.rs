//! Event status and kind names.

use super::*;

impl ExternalEventKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "review_changes_requested" => Some(Self::ReviewChangesRequested),
            "review_approved" => Some(Self::ReviewApproved),
            "queue_ejected" => Some(Self::QueueEjected),
            "validation_failed" => Some(Self::ValidationFailed),
            _ => None,
        }
    }
}

impl ExternalEventStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PendingAdvisory => "pending_advisory",
            Self::AdvisoryCreated => "advisory_created",
            Self::UnknownEventType => "unknown_event_type",
            Self::UnknownPullRequest => "unknown_pull_request",
            Self::OwnerNotFound => "owner_not_found",
            Self::AmbiguousOwner => "ambiguous_owner",
            Self::RepositoryMismatch => "repository_mismatch",
            Self::Stale => "stale",
            Self::Ignored => "ignored",
        }
    }

    pub fn parse(value: &str) -> Result<Self, BrokerError> {
        match value {
            "pending_advisory" => Ok(Self::PendingAdvisory),
            "advisory_created" => Ok(Self::AdvisoryCreated),
            "unknown_event_type" => Ok(Self::UnknownEventType),
            "unknown_pull_request" => Ok(Self::UnknownPullRequest),
            "owner_not_found" => Ok(Self::OwnerNotFound),
            "ambiguous_owner" => Ok(Self::AmbiguousOwner),
            "repository_mismatch" => Ok(Self::RepositoryMismatch),
            "stale" => Ok(Self::Stale),
            "ignored" => Ok(Self::Ignored),
            other => Err(BrokerError::InvalidEnumValue {
                field: "external_coordination_events.status",
                value: other.into(),
            }),
        }
    }

    pub fn is_unresolved(self) -> bool {
        !matches!(self, Self::AdvisoryCreated | Self::Ignored)
    }
}
