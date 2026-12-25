//! Authenticated external coordination events.
//!
//! Provider adapters verify transport authenticity and reduce the source event
//! to [`ExternalEventEnvelope`]. The broker validates its digest, resolves only
//! exact local provenance, and persists an allowlist projection. It never hosts
//! a listener and never stores provider payloads.

use crate::{
    Advisory, AdvisoryEvidence, AdvisorySeverity, Broker, BrokerError, NewAdvisory,
    RemoteTargetError,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

mod authorization;
mod ingest;
mod ownership;
mod reconcile;
mod source_labels;
mod status_labels;
mod validation;

pub use authorization::external_event_digest;
pub(crate) use ownership::aggregate_ownership_candidates;
use ownership::local_repository_identity;
use ownership::select_owner;
use validation::remediation;
use validation::validate_envelope;

pub const EXTERNAL_EVENT_SCHEMA_VERSION: u32 = 1;

pub const EXTERNAL_EVENT_MAX_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

const EXTERNAL_EVENT_MAX_FUTURE_SKEW_MS: i64 = 5 * 60 * 1_000;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEventProvider {
    Github,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalVerificationMethod {
    WebhookSignature,
    AuthenticatedPoll,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedExternalSource {
    pub method: ExternalVerificationMethod,
    pub verified_at: i64,
}

/// Strict provider-neutral input. Unknown fields are rejected so a caller
/// cannot smuggle webhook bodies or comments through a permissive parser.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalEventEnvelope {
    pub schema_version: u32,
    pub provider: ExternalEventProvider,
    pub provider_event_id: String,
    pub event_type: String,
    pub repository: String,
    pub target_branch: String,
    pub pr_number: i64,
    pub commit_sha: String,
    pub occurred_at: i64,
    pub verified_source: VerifiedExternalSource,
    pub normalized_digest: String,
}

#[derive(Debug, serde::Serialize)]
struct ExternalEventDigestFields<'a> {
    schema_version: u32,
    provider: ExternalEventProvider,
    provider_event_id: &'a str,
    event_type: &'a str,
    repository: &'a str,
    target_branch: &'a str,
    pr_number: i64,
    commit_sha: &'a str,
    occurred_at: i64,
    verified_source: &'a VerifiedExternalSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEventKind {
    ReviewChangesRequested,
    ReviewApproved,
    QueueEjected,
    ValidationFailed,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEventStatus {
    PendingAdvisory,
    AdvisoryCreated,
    UnknownEventType,
    UnknownPullRequest,
    OwnerNotFound,
    AmbiguousOwner,
    RepositoryMismatch,
    Stale,
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExternalEventRecord {
    pub id: i64,
    pub provider: ExternalEventProvider,
    pub provider_event_id: String,
    pub event_type: String,
    pub repository: String,
    pub target_branch: String,
    pub pr_number: i64,
    pub commit_sha: String,
    pub occurred_at: i64,
    pub verification_method: ExternalVerificationMethod,
    pub verified_at: i64,
    pub normalized_digest: String,
    pub status: ExternalEventStatus,
    pub session_id: Option<i64>,
    pub queue_entry_id: Option<i64>,
    pub advisory_id: Option<i64>,
    pub received_at: i64,
    pub reconciled_at: Option<i64>,
    pub reconciliation_kind: Option<String>,
    pub reconciliation_reason_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewExternalEventRecord {
    pub envelope: ExternalEventEnvelope,
    pub status: ExternalEventStatus,
    pub session_id: Option<i64>,
    pub queue_entry_id: Option<i64>,
    pub received_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExternalEventOwnershipCandidate {
    pub session_id: i64,
    pub queue_entry_ids: Vec<i64>,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExternalEventIngestReport {
    pub event: ExternalEventRecord,
    pub deduplicated: bool,
    pub ownership_candidates: Vec<ExternalEventOwnershipCandidate>,
    pub advisory: Option<Advisory>,
    pub non_blocking: bool,
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalEventReconciliation {
    Assign { session_id: i64 },
    Ignore,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ExternalEventReconcileReport {
    pub event: ExternalEventRecord,
    pub advisory: Option<Advisory>,
    pub non_blocking: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ExternalEventError {
    #[error(transparent)]
    Store(#[from] BrokerError),
    #[error(transparent)]
    Broker(#[from] crate::BrokerOpError),
    #[error(transparent)]
    Remote(#[from] RemoteTargetError),
    #[error("external event schema {found} is unsupported; expected {expected}")]
    UnsupportedSchema { found: u32, expected: u32 },
    #[error("invalid external event field {field}: {reason}")]
    InvalidField { field: &'static str, reason: String },
    #[error("external event normalized digest must be a full lowercase SHA-256")]
    InvalidDigest,
    #[error("external event normalized digest mismatch: expected {expected}, received {actual}")]
    DigestMismatch { expected: String, actual: String },
    #[error("cannot resolve the local canonical repository remote: {reason}")]
    RepositoryIdentity { reason: String },
    #[error("external event {event_id} is already terminal ({status})")]
    AlreadyTerminal { event_id: i64, status: &'static str },
    #[error("cannot assign event {event_id}: unsupported event type {event_type:?}")]
    CannotAssignUnknownType { event_id: i64, event_type: String },
    #[error("cannot assign event {event_id} from a different repository identity")]
    CannotAssignRepositoryMismatch { event_id: i64 },
    #[error("reconciliation reason must contain 1..=500 bytes")]
    InvalidReconciliationReason,
}

#[derive(Debug, Clone, Copy)]
enum OwnerSelection {
    None,
    One {
        session_id: i64,
        queue_entry_id: Option<i64>,
    },
    Ambiguous,
}
