//! Stored names of delivery policies.

use super::*;

impl RepositoryDeliveryPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Notify => "notify",
            Self::Review => "review",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "notify" => Ok(Self::Notify),
            "review" => Ok(Self::Review),
            other => Err(format!(
                "unknown repository delivery policy {other:?}; expected notify or review"
            )),
        }
    }
}
