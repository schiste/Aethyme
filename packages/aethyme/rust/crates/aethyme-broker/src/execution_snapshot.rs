//! Exact Local execution inputs (#670). Descriptors are not verification.
//! All source comes from the retained CAS; materialization uses raw bytes and
//! executes no Git hook/filter, preparation, build or candidate code. #671
//! enforces the read-only workload mount and supervises output writers.

use crate::collaboration_archive::{self as archive, ObjectDigest};
use crate::collaboration_state::CollaborationStore;
use crate::local_target::{self as target, ControllerOwner};
use aethyme_contracts::experimental_v0::source_snapshot::EntryKind;
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshot, SourceSnapshotId,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

mod command;
mod current;
mod inspect;
mod load;
mod materialize;
mod materialize_inner;
mod materialized;
mod references;
mod roles;
mod schema;
#[cfg(test)]
mod tests;
mod validate;
mod verify;

use command::command;
use command::limits;
use command::record;
use current::current;
pub use current::freeze;
#[cfg(test)]
use current::freeze_bounded;
use inspect::inspect;
pub(crate) use inspect::portable;
use inspect::read_descriptor_object;
use inspect::require_completion_root;
pub use load::load;
pub(crate) use load::load_from_completion;
pub use materialize::materialize;
pub(crate) use materialize::materialize_in;
#[cfg(all(test, target_os = "macos"))]
pub(crate) use materialize::materialize_in_observed;
use materialize_inner::MaterializationPlan;
use materialize_inner::MaterializationRole;
use materialize_inner::materialize_in_inner;
#[cfg(test)]
use materialize_inner::with_materialization_plan;
pub use materialized::MaterializedInputs;
pub use references::ExecutionSnapshot;
pub use references::SnapshotRef;
use roles::inspect_roles;
use roles::validate_materialization_bounds;
pub use schema::CommandSpec;
pub use schema::ExecutionSpec;
pub use schema::LinuxProfile;
pub use schema::Preparation;
pub use schema::ResourceLimits;
use schema::SCHEMA;
use validate::reference;
use validate::source;
use validate::text;
use validate::validate;
use verify::unresolved_lfs;
use verify::verify_materialized;

pub const SCHEMA_NAME: &str = "aethyme.execution-snapshot/provisional-v0";

pub const MATERIALIZATION_PROFILE: &str = "aethyme.raw-linux-inputs/provisional-v0";

const MAX_DESCRIPTOR_BYTES: usize = 1024 * 1024;

pub(crate) const MAX_FILES: usize = 8192;

pub(crate) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) const MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;

// These bound broker-controlled logical output, not a physical disk quota.
// Adding them does not change descriptor identity or rewrite older profiles;
// portable-tree consumers refuse inputs over these limits before using them.
const MAX_MATERIALIZED_FILES: usize = 8192;

const MAX_MATERIALIZED_NODES: usize = 16_384;

const MAX_MATERIALIZED_PATH_DEPTH: usize = 64;

const MAX_MATERIALIZED_COMPONENT_BYTES: usize = 255;

pub(crate) const RECONSTRUCTION_LIMITS: archive::ReconstructionLimits =
    archive::ReconstructionLimits {
        max_manifest_bytes: MAX_FILE_BYTES as usize,
        max_file_bytes: MAX_FILE_BYTES as usize,
        max_output_bytes: MAX_INPUT_BYTES as usize,
        max_entries: MAX_MATERIALIZED_FILES,
        max_nodes: MAX_MATERIALIZED_NODES,
        max_path_depth: MAX_MATERIALIZED_PATH_DEPTH,
        max_component_bytes: MAX_MATERIALIZED_COMPONENT_BYTES,
    };

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("unsupported execution input: {0}")]
    Unsupported(String),
    #[error("invalid execution descriptor: {0}")]
    Invalid(String),
    #[error("execution inputs exceed the selected profile limit")]
    Limit,
    #[error("execution materialization limit exceeded: {0}")]
    MaterializationLimit(&'static str),
    #[error("execution descriptor or materialized bytes differ from their identity")]
    Tampered,
    #[error("execution snapshot belongs to another target or inactive revision")]
    Stale,
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Source(#[from] aethyme_contracts::experimental_v0::SourceSnapshotError),
}
