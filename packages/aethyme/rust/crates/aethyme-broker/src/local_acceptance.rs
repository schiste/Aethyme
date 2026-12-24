//! Exact Local source acceptance (#675). Native provider reads are observations;
//! canonical receipts are historical data. Current permission also requires the
//! appointed verifier's private evidence. No merge or policy change is performed.

use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_state::CollaborationStore;
use crate::execution_snapshot::ExecutionSnapshot;
use crate::execution_supervisor::SealedArtifact;
use crate::execution_verifier::{self as verifier, ProducerPermit, TrustedEvidence};
use crate::local_source_transport::{self as transport, GitCarrier, Intent};
use crate::local_target::{self as target, ControllerOwner};
use crate::{Broker, QueueWait};
use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec, Record, RecordId, RecordSchema};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

mod binding;
mod checks;
mod decisions;
mod guard;
mod history;
mod history_objects;
mod observation;
mod policy_refs;
mod provider;
mod qualification;
mod qualified;
mod reader;
#[cfg(test)]
mod tests;
mod values;

pub use binding::appoint;
pub use binding::load;
use checks::schema;
use checks::sha;
use checks::token;
use decisions::provider_decision;
use decisions::review_pass;
pub use guard::current_guard;
pub(crate) use history::verify_historical_completion;
use history_objects::HistoricalEvidenceBody;
use history_objects::completion_rooted;
use history_objects::historical_object_digest;
use history_objects::inventory_object_for_execution;
use history_objects::lower_hex;
pub use observation::observe;
#[cfg(test)]
use observation::observe_with;
use observation::receipt_spec;
use policy_refs::check_owner;
use policy_refs::fetch;
use policy_refs::policies;
use policy_refs::query_ref;
use provider::ProviderFixture;
use provider::read_provider;
pub use qualification::last_receipt;
pub use qualification::qualify;
#[cfg(test)]
use qualification::qualify_receipt;
use reader::NativeReader;
use reader::pr_subject;
use reader::str_at;
use values::canonical;
use values::id;
use values::invalid;
use values::now;

pub const PROFILE: &str = "aethyme.acceptance.exact-source/provisional-v0";

static BINDING: RecordSchema = schema("aethyme.acceptance-binding/provisional-v0");

static RECEIPT: RecordSchema = schema("aethyme.acceptance-receipt/provisional-v0");

static QUALIFICATION: RecordSchema = schema("aethyme.acceptance-qualification/provisional-v0");

static HISTORICAL_EVIDENCE: RecordSchema = RecordSchema {
    name: "aethyme.verification-evidence/provisional-v0",
    fields: &[FieldSpec {
        name: "observation",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

static HISTORICAL_ARTIFACT: RecordSchema = RecordSchema {
    name: crate::execution_supervisor::ARTIFACT_SCHEMA,
    fields: &[
        FieldSpec {
            name: "execution",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "target_revision",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "output",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "packaging",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "runtime",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
        FieldSpec {
            name: "generation",
            required: true,
            kind: FieldKind::String,
            capability: None,
        },
    ],
    capabilities: &[],
};

#[derive(Debug, thiserror::Error)]
pub enum AcceptanceError {
    #[error("invalid acceptance binding or provider subject: {0}")]
    Invalid(String),
    #[error("acceptance binding is missing")]
    Missing,
    #[error(
        "historical qualification has no exact {0} object identity; legacy proof cannot be reused"
    )]
    MissingHistoricalObjectIdentity(&'static str),
    #[error("finite provider observation allowance exhausted; explicit new decision required")]
    Exhausted,
    #[error("provider is unavailable or its response is incomplete")]
    Unavailable,
    #[error("provider has not accepted this exact source")]
    NotAccepted,
    #[error(transparent)]
    Transport(#[from] transport::TransportError),
    #[error(transparent)]
    Wave(#[from] crate::local_wave::WaveError),
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Verification(#[from] verifier::VerificationError),
    #[error(transparent)]
    Snapshot(#[from] crate::execution_snapshot::SnapshotError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Broker(#[from] crate::BrokerOpError),
    #[error(transparent)]
    Git(#[from] crate::GitError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Operator-appointed routes. Generic Git is only an explicitly authorized ref
/// route; it cannot represent mandatory review or Mergify semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum ProviderRoute {
    GenericGit,
    Github { pull_request: u64 },
    Mergify { pull_request: u64, merger: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingSpec {
    pub profile: String,
    pub intent: String,
    pub revision: String,
    pub epoch: String,
    pub route: ProviderRoute,
    pub base_ref: String,
    pub policy_commit: String,
    pub config_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mergify_digest: Option<String>,
    pub verifier_policy: String,
    pub max_observations: u8,
}

/// Constructed by appointment or checked native journal load, never by decoding
/// an incoming canonical record. Loading grants no acceptance permission.
#[derive(Debug)]
pub struct AcceptanceBinding {
    id: RecordId,
    spec: BindingSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderDecision {
    Waiting,
    Rejected,
    MissingReview,
    TargetDrift,
    Unavailable,
    Accepted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptSpec {
    pub profile: String,
    pub binding: String,
    pub intent: String,
    pub revision: String,
    pub source: String,
    pub candidate_commit: String,
    pub candidate_tree: String,
    pub policy_commit: String,
    pub config_digest: String,
    pub route: ProviderRoute,
    pub peer: String,
    pub base_ref: String,
    pub decision: ProviderDecision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted_tree: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_digest: Option<String>,
    pub observed_ms: i64,
    pub sequence: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceReceipt {
    pub id: RecordId,
    pub spec: ReceiptSpec,
}

/// The exact historical identities a Local completion froze when it consumed
/// a private acceptance grant. This record validates provenance for baseline
/// reuse only; it is not a current acceptance grant or a producer permit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoricalCompletionIdentity {
    pub(crate) completion: String,
    pub(crate) target: String,
    pub(crate) issuer: String,
    pub(crate) revision: String,
    pub(crate) epoch: String,
    pub(crate) wave: String,
    pub(crate) source: String,
    pub(crate) candidate_commit: String,
    pub(crate) candidate_tree: String,
    pub(crate) qualification: String,
    pub(crate) receipt: String,
    pub(crate) accepted_commit: String,
    pub(crate) accepted_tree: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoricalQualificationSpec {
    binding: String,
    receipt: String,
    evidence: String,
    execution: String,
    // `default` keeps old persisted specs readable for diagnostics. Historical
    // verification refuses them when these raw CAS identities are absent; a
    // domain-separated RecordId is not an object digest.
    #[serde(default)]
    execution_object_sha256: Option<String>,
    #[serde(default)]
    inventory_object_sha256: Option<String>,
    #[serde(default)]
    artifact_object_sha256: Option<String>,
    epoch: String,
    expires_ms: i64,
}

/// A grant is private, current, epoch-bound, and non-deserializable. Its public
/// representation is a receipt, which cannot be imported as present authority.
pub struct QualifiedAcceptance<'a> {
    id: RecordId,
    receipt: AcceptanceReceipt,
    evidence: &'a TrustedEvidence,
    execution: &'a ExecutionSnapshot,
    artifact: &'a SealedArtifact,
    permit: &'a ProducerPermit,
}

/// Native current permission guard. Hold through a bounded generation commit;
/// keeping a serialized receipt never preserves producer or epoch authority.
pub struct CurrentAcceptanceGuard {
    _verification: verifier::VerificationGuard,
    expires_ms: i64,
}
