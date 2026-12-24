//! Local exact Git source transport (#674). Publication is availability, never
//! provider acceptance. Uses the existing broker write journal and Git service.
//! One intent dispatches at most once, including after a lost response. Observing
//! an absent or changed ref does not establish that a previous write had no effect.

use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_state::CollaborationStore;
use crate::local_target::{self as target, ControllerOwner};
use crate::local_wave::{self as wave, WavePhase};
use crate::{Broker, CoordinatedCommand, GitRepo, OperationProvider, OperationStatus, QueueWait};
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshotId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::time::Duration;

mod carrier;
mod preparation;
mod publishing;
mod receipts;
mod routing;
#[cfg(test)]
mod tests;
mod values;

pub use preparation::load;
pub use preparation::prepare;
pub use publishing::inspect;
pub use publishing::publish;
use publishing::push_args;
use receipts::find_operation;
pub use receipts::last_receipt;
use routing::current;
pub(crate) use routing::route;
use routing::source;
use values::canonical;
use values::parse_id;
use values::remote_binding;
use values::scope;

pub const PROFILE: &str = "aethyme.source-transport.git/provisional-v0";

const INTENT_SCHEMA: RecordSchema = RecordSchema {
    name: "aethyme.source-transport-intent/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

const RECEIPT_SCHEMA: RecordSchema = RecordSchema {
    name: "aethyme.source-transport-receipt/provisional-v0",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("invalid or mismatched source transport: {0}")]
    Invalid(String),
    #[error("source transport is missing")]
    Missing,
    #[error("this intent has already dispatched; inspect it, never blindly repeat it")]
    AlreadyDispatched,
    #[error("an uncertain write on this route must be inspected first")]
    Unresolved,
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Wave(#[from] wave::WaveError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Git(#[from] crate::GitError),
    #[error(transparent)]
    Remote(#[from] crate::RemoteTargetError),
    #[error(transparent)]
    Broker(#[from] crate::BrokerOpError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Constructed by the native operator, not decoded from incoming records.
/// Ordinary publication policy and cross-session ref guards remain in force.
pub struct GitCarrier {
    pub(crate) session: i64,
    pub(crate) repo: GitRepo,
    pub(crate) remote: String,
    pub(crate) destination: String,
    pub(crate) identity: crate::ResolvedRemoteTarget,
    repository_binding: String,
    pub(crate) timeout: u64,
    reason: String,
    destructive_authorized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntentSpec {
    pub profile: String,
    pub nonce: String,
    pub project: String,
    pub target: String,
    pub issuer: String,
    pub epoch: String,
    pub revision: String,
    pub wave: String,
    pub source: String,
    pub commit: String,
    pub tree: String,
    pub peer: String,
    pub remote_binding: String,
    pub repository_binding: String,
    pub destination: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_old: Option<String>,
    pub session: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub id: RecordId,
    pub spec: IntentSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    Available,
    Absent,
    Other,
    Unavailable,
}

/// Historical observation, with no API that can authorize acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptSpec {
    pub profile: String,
    pub intent: String,
    pub source: String,
    pub commit: String,
    pub tree: String,
    pub peer: String,
    pub destination: String,
    pub observation: Observation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_oid: Option<String>,
    pub content_checked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_operation: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_operation: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_outcome: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub id: RecordId,
    pub spec: ReceiptSpec,
}

/// Dispatch once through the existing broker. A durable dispatched mark is
/// committed first; a crash in the inter-store gap remains uncertain. Local
/// control mutations wait for this bounded operation to finish. A nonzero Git
/// response still requires inspection, because the remote may have written.
#[derive(Debug)]
pub struct Dispatch {
    pub operation: i64,
    pub outcome: OperationStatus,
}
