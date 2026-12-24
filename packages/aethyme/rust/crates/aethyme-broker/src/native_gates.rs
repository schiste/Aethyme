//! Actual native gate execution for an exact Local composed candidate.
//! Jobs are outside the legacy session promotion queue. Observations confer no
//! TrustedEvidence, provider acceptance or authority to move an integration ref.

use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_state::CollaborationStore;
use crate::local_target::{self as target, ControllerOwner};
use crate::local_wave::{self as wave, WavePhase};
use crate::{Broker, BrokerOpError, GitRepo};
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceEntry, SourceSnapshot,
    SourceSnapshotId, source_snapshot::EntryKind,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

mod bindings;
mod checkout;
mod checkout_guards;
mod physical;
mod policy;
mod prepare;
mod recipe;
mod records;
mod release;
mod retention;
mod run;
#[cfg(all(test, unix))]
mod run_child;
mod source_reads;
mod stored;
#[cfg(all(test, unix))]
#[path = "native_gates/tests.rs"]
mod tests;
mod validate;

use bindings::record;
use bindings::repository_binding;
use checkout::Checkout;
#[cfg(test)]
use checkout::reconstruct_checkout_source;
use checkout_guards::bounded_git;
use checkout_guards::checked_checkout_placement;
use checkout_guards::refuse_git_redirects;
use checkout_guards::require_explicit_trust;
#[cfg(not(unix))]
use physical::physical_snapshot;
#[cfg(unix)]
use physical::physical_snapshot_with_limits;
use policy::policy;
pub use prepare::prepare;
use recipe::recipe_inputs;
use records::commit;
use records::digest;
use records::id;
use records::snapshot;
pub use release::release_roots;
pub use retention::list_retention;
use retention::retention_status;
pub use retention::retention_status_for;
pub use run::run;
pub use run::run_fresh;
#[cfg(all(test, unix))]
pub(crate) use run_child::run_in_clean_git_child;
#[cfg(unix)]
use source_reads::physical_snapshot;
#[cfg(unix)]
#[cfg(test)]
use source_reads::read_source_bytes;
#[cfg(unix)]
use source_reads::read_source_file;
pub use stored::load;
use stored::load_exact_spec;
use validate::current;
pub(crate) use validate::validate_source;

pub const PROFILE: &str = "aethyme.native-local-gates/experimental-v1";

const SCHEMA_NAME: &str = "aethyme.native-gate-job/experimental-v1";

static SCHEMA: RecordSchema = RecordSchema {
    name: SCHEMA_NAME,
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Debug, thiserror::Error)]
pub enum NativeGateError {
    #[error("native gate job does not match the retained current wave")]
    Mismatch,
    #[error("native gate binding refused: {0}")]
    Binding(&'static str),
    #[error("native gate canonical record refused: {0}")]
    Canonical(String),
    #[error("native gate profile is unsupported: {0}")]
    Unsupported(String),
    #[error("native gate outcome is unknown; reconcile before further dispatch")]
    Unknown,
    #[error("native gate roots were released; this history cannot be dispatched")]
    RootsReleased,
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Wave(#[from] wave::WaveError),
    #[error(transparent)]
    Broker(#[from] BrokerOpError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Git(#[from] crate::git::GitError),
    #[error(transparent)]
    Gates(#[from] crate::gates::GateConfigError),
    #[error(transparent)]
    Preparation(#[from] crate::preparation::PreparationError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub profile: String,
    pub repository_root: String,
    pub repository_common_dir: String,
    pub target: String,
    pub revision: String,
    pub epoch: String,
    pub wave: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthesized_group: Option<wave::SynthesizedGroupProvenance>,
    pub baseline: String,
    pub subject: String,
    pub base_commit: String,
    pub tree: String,
    pub commit: String,
    pub inputs: Vec<String>,
    pub policy_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_config_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph_config_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preparation_sha256: Option<String>,
    pub max_dispatches: u32,
    pub execution_allowance_seconds: u64,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: RecordId,
    pub spec: Spec,
    pub state: String,
    pub observation: Option<Value>,
    /// An irreversible retention-release witness. The job row remains
    /// readable, while its source edges no longer participate in GC.
    pub roots_released_ms: Option<i64>,
}

const RETENTION_LIST_LIMIT: i64 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RootReleaseStatus {
    Released,
    AlreadyReleased,
    UnknownHeld,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetentionStatus {
    pub id: String,
    pub target: String,
    pub state: String,
    pub roots_released_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetentionListing {
    pub jobs: Vec<RetentionStatus>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RootRelease {
    pub status: RootReleaseStatus,
    pub job: RetentionStatus,
}
