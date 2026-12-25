//! Provider and verification method names.

use super::*;

impl ExternalEventProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Github => "github",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, BrokerError> {
        match value {
            "github" => Ok(Self::Github),
            other => Err(BrokerError::InvalidEnumValue {
                field: "external_coordination_events.provider",
                value: other.into(),
            }),
        }
    }
}

impl ExternalVerificationMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WebhookSignature => "webhook_signature",
            Self::AuthenticatedPoll => "authenticated_poll",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, BrokerError> {
        match value {
            "webhook_signature" => Ok(Self::WebhookSignature),
            "authenticated_poll" => Ok(Self::AuthenticatedPoll),
            other => Err(BrokerError::InvalidEnumValue {
                field: "external_coordination_events.verification_method",
                value: other.into(),
            }),
        }
    }
}
