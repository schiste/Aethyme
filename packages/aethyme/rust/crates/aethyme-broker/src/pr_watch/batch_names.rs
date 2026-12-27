//! Names of batch states and acknowledgement outcomes.

use super::*;

impl PullRequestBatchStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Acknowledged => "acknowledged",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, crate::BrokerError> {
        match value {
            "pending" => Ok(Self::Pending),
            "acknowledged" => Ok(Self::Acknowledged),
            _ => Err(crate::BrokerError::InvalidEnumValue {
                field: "pull_request_activity_batches.status",
                value: value.into(),
            }),
        }
    }
}

impl PullRequestBatchAckOutcome {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Addressed => "addressed",
            Self::Stale => "stale",
            Self::NonActionable => "non_actionable",
            Self::Superseded => "superseded",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, crate::BrokerError> {
        match value {
            "addressed" => Ok(Self::Addressed),
            "stale" => Ok(Self::Stale),
            "non_actionable" => Ok(Self::NonActionable),
            "superseded" => Ok(Self::Superseded),
            _ => Err(crate::BrokerError::InvalidEnumValue {
                field: "pull_request_activity_batches.ack_outcome",
                value: value.into(),
            }),
        }
    }
}
