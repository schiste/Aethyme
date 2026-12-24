//! Peer specifications and source availability.

use super::*;

/// Operator configuration. Deserializing this input never appoints an adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerSpec {
    pub profile: String,
    pub service_id: String,
    pub project: String,
    pub audience: String,
    pub reader: String,
    pub scope: Scope,
    pub max_attempts: u8,
    pub deadline_seconds: u8,
}

impl PeerSpec {
    pub fn validate(&self) -> Result<(), ExchangeError> {
        if self.profile != PROFILE {
            return Err(ExchangeError::Unsupported);
        }
        if [
            &self.service_id,
            &self.project,
            &self.audience,
            &self.reader,
        ]
        .iter()
        .any(|s| !token(s))
        {
            return Err(invalid("peer subject"));
        }
        if self.max_attempts == 0
            || i64::from(self.max_attempts) > crate::outbox::MAX_DELIVERY_ATTEMPTS
            || !(1..=30).contains(&self.deadline_seconds)
        {
            return Err(invalid("finite peer limits"));
        }
        self.scope.validate()
    }
}

/// Attributed source availability only. None of these claims are a receiver's
/// native retained-source receipt or executable authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SourceAvailability {
    LocalOnly,
    ProviderReachable {
        provider: String,
        exact_commit: String,
    },
    RemoteRetentionClaim {
        service_id: String,
        audience: String,
        until_ms: i64,
    },
}

impl SourceAvailability {
    pub(super) fn validate(&self) -> Result<(), ExchangeError> {
        match self {
            Self::LocalOnly => Ok(()),
            Self::ProviderReachable {
                provider,
                exact_commit,
            } => {
                if !token(provider)
                    || crate::collaboration_archive::CommitOid::parse(exact_commit).is_err()
                {
                    return Err(invalid("provider source claim"));
                }
                Ok(())
            }
            Self::RemoteRetentionClaim {
                service_id,
                audience,
                until_ms,
            } => {
                if !token(service_id)
                    || !token(audience)
                    || *until_ms <= 0
                    || *until_ms > MAX_STREAM_POSITION as i64
                {
                    return Err(invalid("remote source claim"));
                }
                Ok(())
            }
        }
    }
}
