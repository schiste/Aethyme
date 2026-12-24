//! Stored names of delivery policy and status.

use super::*;

impl DeliveryPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::Resume => "resume",
            Self::ReviewAndPush => "review_and_push",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, crate::BrokerError> {
        match value {
            "notify" => Ok(Self::Notify),
            "resume" => Ok(Self::Resume),
            "review_and_push" => Ok(Self::ReviewAndPush),
            _ => Err(crate::BrokerError::InvalidEnumValue {
                field: "delivery_subscriptions.policy",
                value: value.into(),
            }),
        }
    }
}

impl DeliveryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Claimed => "claimed",
            Self::Delivered => "delivered",
            Self::Failed => "failed",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, crate::BrokerError> {
        match value {
            "pending" => Ok(Self::Pending),
            "claimed" => Ok(Self::Claimed),
            "delivered" => Ok(Self::Delivered),
            "failed" => Ok(Self::Failed),
            _ => Err(crate::BrokerError::InvalidEnumValue {
                field: "delivery_outbox.status",
                value: value.into(),
            }),
        }
    }
}
