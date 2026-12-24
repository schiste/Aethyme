//! Bounded historical Local export and restore (#679). Import never recreates
//! native authority, a current context cache, an assignment or acceptance.

use crate::collaboration_archive::{self as archive, ObjectDigest};
use crate::collaboration_capture as capture;
use crate::collaboration_context as context;
use crate::collaboration_gc as gc;
use crate::collaboration_state::CollaborationStore;
use crate::local_target::{self as target, ControllerOwner};
use aethyme_contracts::experimental_v0::{Record, RecordId, RecordSchema, SourceSnapshotId};
use aethyme_contracts::experimental_v0::{brief, canonical_json};
pub use manager::{HistoricalImport, ReceivingBinding, bind_receiver, import, rehearse, show};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

mod bundle;
mod checks;
mod exporting;
mod graph;
mod manager;
mod output;
#[cfg(test)]
mod tests;
mod values;
mod verification;

use checks::canonical;
use checks::invalid;
use checks::token;
pub use exporting::export;
use exporting::export_inner;
use graph::check_graph;
pub use output::export_to_path;
use values::record_value;
#[cfg(test)]
use values::schema;
use values::sorted;
use values::text;
use verification::read_bounded;
pub use verification::verify;

pub const PROFILE: &str = "aethyme.restore.source-history/provisional-v0";

const MAGIC: &[u8] = b"AETHYME-LOCAL-EXPORT-v0\n";

const MAX_WIRE: usize = 32 * 1024 * 1024;

const MAX_CONTENT: usize = 16 * 1024 * 1024;

const MAX_OBJECT: usize = 8 * 1024 * 1024;

const MAX_OBJECTS: usize = 4096;

const MAX_RECORDS: usize = 128;

const MAX_SOURCES: usize = 64;

const LIMITATIONS: &[&str] = &[
    "source_and_advisory_history_only",
    "no_current_authority_or_lease",
    "original_git_commit_is_provenance_only",
    "context_cache_and_visibility_are_historical",
];

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("invalid historical bundle: {0}")]
    Invalid(String),
    #[error("unsupported historical schema or reconstruction: {0}")]
    Unsupported(String),
    #[error("missing retained object or record: {0}")]
    Missing(String),
    #[error("historical bundle scope or digest differs from receiver policy")]
    Binding,
    #[error("reconstruction has unknown completion; inspect retained bytes")]
    Unknown,
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Gc(#[from] gc::GcError),
    #[error(transparent)]
    Record(#[from] aethyme_contracts::experimental_v0::RecordError),
    #[error(transparent)]
    Canonical(#[from] canonical_json::CanonicalJsonError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    State(#[from] crate::collaboration_state::CollaborationStateError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Generation(#[from] crate::local_generation::GenerationError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub origin: String,
    pub visibility: String,
    pub audience: String,
}

#[derive(Debug, Clone)]
pub struct RecordRef {
    pub id: RecordId,
    pub object: ObjectDigest,
}

#[derive(Debug, Clone)]
pub struct Selection {
    pub sources: Vec<SourceSnapshotId>,
    pub records: Vec<RecordRef>,
}

/// Trusted receiving configuration, selected independently of the wire.
#[derive(Debug, Clone)]
pub struct ReceiverPolicy {
    pub bundle: ObjectDigest,
    pub scope: Scope,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ObjectRef {
    digest: String,
    bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct HistoricalRef {
    id: String,
    object: String,
    schema: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Header {
    profile: String,
    scope: Scope,
    sources: Vec<String>,
    records: Vec<HistoricalRef>,
    objects: Vec<ObjectRef>,
    limitations: Vec<String>,
}

/// Private validated data, deliberately not Deserialize. It grants no import
/// permission; fresh native receiving authority is still required.
pub struct VerifiedBundle {
    digest: ObjectDigest,
    header: Header,
    objects: BTreeMap<String, Vec<u8>>,
}
