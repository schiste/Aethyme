//! Severity of an event kind and the authorization digest.

use super::*;

/// SHA-256 authorization digest over every normalized field except the digest
/// itself. Typed field order makes this byte-stable across adapters.
pub fn external_event_digest(event: &ExternalEventEnvelope) -> String {
    let fields = ExternalEventDigestFields {
        schema_version: event.schema_version,
        provider: event.provider,
        provider_event_id: &event.provider_event_id,
        event_type: &event.event_type,
        repository: &event.repository,
        target_branch: &event.target_branch,
        pr_number: event.pr_number,
        commit_sha: &event.commit_sha,
        occurred_at: event.occurred_at,
        verified_source: &event.verified_source,
    };
    let bytes = serde_json::to_vec(&fields).expect("external event digest fields serialize");
    format!("{:x}", Sha256::digest(bytes))
}

impl ExternalEventKind {
    pub fn severity(self) -> AdvisorySeverity {
        match self {
            Self::ReviewApproved => AdvisorySeverity::Info,
            Self::ReviewChangesRequested | Self::QueueEjected | Self::ValidationFailed => {
                AdvisorySeverity::Warning
            }
        }
    }
}
