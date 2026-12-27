//! Names of activity kinds and watch states.

use super::*;

impl PullRequestActivityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Review => "review",
            Self::Check => "check",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, crate::BrokerError> {
        match value {
            "comment" => Ok(Self::Comment),
            "review" => Ok(Self::Review),
            "check" => Ok(Self::Check),
            _ => Err(crate::BrokerError::InvalidEnumValue {
                field: "pull_request_activities.kind",
                value: value.into(),
            }),
        }
    }
}

impl PullRequestWatchStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Stopped => "stopped",
        }
    }

    pub(crate) fn parse(value: String) -> rusqlite::Result<Self> {
        match value.as_str() {
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "stopped" => Ok(Self::Stopped),
            _ => Err(rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                format!("invalid pull request watch status {value:?}").into(),
            )),
        }
    }
}
