//! Fresh accepted-source workspaces (#677). A prepared generation is an offer,
//! not an executor acknowledgment. Old workspaces are never written or retired.

use crate::Broker;
use crate::collaboration_archive::{self as archive, ObjectDigest};
use crate::collaboration_gc;
use crate::collaboration_state::CollaborationStore;
use crate::local_acceptance::{self as acceptance, QualifiedAcceptance};
use crate::local_source_transport::GitCarrier;
use crate::local_target::{self as target, ControllerOwner};
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshot, SourceSnapshotId,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

mod directories;
mod durability;
mod inspection;
mod preparation;
mod receipts;
mod records;
mod state;
#[cfg(test)]
pub(crate) mod tests;
mod values;

use directories::check_generation_path;
pub(crate) use directories::check_private_directory;
use directories::directory;
pub(crate) use directories::private_directory;
pub(crate) use durability::sync_tree;
pub(crate) use durability::write_sync;
use inspection::inspect_prepared;
pub use inspection::load_prepared;
use inspection::verify_checkout;
#[cfg(test)]
use preparation::Stage;
pub use preparation::prepare;
#[cfg(test)]
use preparation::prepare_with;
use records::decode;
use records::record;
use records::schema;
use state::current;
use state::roots;
use state::snapshot;
use state::unchanged_old;
use values::id;
use values::invalid;
use values::token;

pub const PROFILE: &str = "aethyme.generation.raw-standalone-git/provisional-v0";

static INTENT: RecordSchema = schema("aethyme.generation-intent/provisional-v0");

static PREPARED: RecordSchema = schema("aethyme.generation-prepared/provisional-v0");

#[derive(Debug, thiserror::Error)]
pub enum GenerationError {
    #[error("invalid generation: {0}")]
    Invalid(String),
    #[error("generation is missing")]
    Missing,
    #[error("generation is incomplete or has changed; old and partial workspaces remain intact")]
    Incomplete,
    #[error("generation is not current for this controller target")]
    Stale,
    #[error(transparent)]
    Acceptance(#[from] acceptance::AcceptanceError),
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    SensitiveResponse(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Compose(#[from] crate::composer::ComposeError),
    #[error(transparent)]
    Snapshot(#[from] crate::execution_snapshot::SnapshotError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Observation only. Retained pending contributions are explicit; this neither
/// snapshots ignored files nor prevents later writers changing the old root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OldWorkspace {
    pub session: String,
    pub absolute_root: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<String>,
    pub pending_contributions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntentSpec {
    pub profile: String,
    pub operation: String,
    pub target: String,
    pub revision: String,
    pub epoch: String,
    pub qualification: String,
    pub acceptance_receipt: String,
    pub acceptance_binding: String,
    pub source: String,
    pub accepted_commit: String,
    pub accepted_tree: String,
    pub old: OldWorkspace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedSpec {
    pub profile: String,
    pub generation: String,
    pub source: String,
    pub provider_commit: String,
    pub tree: String,
    pub local_commit: String,
    pub git_metadata: String,
}

/// Historical preparation data. It has no authority to run code, change another
/// session's root, or acknowledge adoption. #678 supplies that separate boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedGeneration {
    id: RecordId,
    intent: IntentSpec,
    receipt: RecordId,
    mapping: PreparedSpec,
    root: PathBuf,
}

impl PreparedGeneration {
    pub fn absolute_root(&self) -> &Path {
        &self.root
    }
}
