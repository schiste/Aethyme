//! One concrete disposable Linux Docker profile (#671). The daemon and host
//! supervisor are trusted; the candidate receives no daemon socket/credentials.
//! Build exits are observations, never independent behavioral evidence.

use crate::collaboration_archive::{self as archive, ObjectDigest};
use crate::collaboration_state::CollaborationStore;
use crate::execution_snapshot::{self as snapshot, ExecutionSnapshot, MaterializedInputs};
use crate::local_target::{self as target, ControllerOwner};
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshot,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(crate) mod artifact;
mod authority;
mod build_finish;
mod docker;
mod executor;
#[cfg(all(test, unix))]
#[path = "execution_supervisor/fake_docker_tests.rs"]
pub(crate) mod fake_docker;
mod observation;
mod observation_detail;
mod observe;
mod runtime;
mod sandbox_build;
mod sealed;
mod sealed_record;
#[cfg(test)]
mod tests;

use authority::active;
use authority::require_active;
pub use observation::BuildObservation;
#[cfg(test)]
pub(crate) use observation_detail::BuildObservationWitness;
#[cfg(test)]
pub(crate) use observation_detail::BuildObservationWitnessKind;
pub(crate) use observe::ObservedCommand;
#[cfg(test)]
use observe::reconstruct_artifact_output;
pub use sealed::SealedArtifact;

pub const PROFILE: &str = "aethyme.docker-linux/offline-v0";

pub const ARTIFACT_SCHEMA: &str = "aethyme.build-artifact/provisional-v0";

static SCHEMA: RecordSchema = RecordSchema {
    name: ARTIFACT_SCHEMA,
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
pub enum SupervisorError {
    #[error("unsupported executor: {0}")]
    Unsupported(String),
    #[error("infrastructure deferred: {0}")]
    Infrastructure(String),
    #[error("inconclusive execution: {0}")]
    Inconclusive(String),
    #[error("tampering detected: {0}")]
    Tampered(String),
    #[error("execution resource limit exceeded")]
    Limit,
    #[error("execution cancelled")]
    Cancelled,
    #[error("execution timed out")]
    TimedOut,
    #[error(transparent)]
    Resources(#[from] crate::execution_resources::ResourceError),
    #[error(transparent)]
    Budget(#[from] crate::local_budget::BudgetError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Snapshot(#[from] snapshot::SnapshotError),
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Built,
    CodeFailed,
    InfrastructureDeferred,
    Cancelled,
    TimedOut,
    Inconclusive,
    TamperingDetected,
}

/// Exact configured daemon/runtime identity observed outside the workload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDescription {
    pub native: String,
    pub client: String,
    pub profile: String,
    pub endpoint: String,
    pub daemon_id: String,
    pub engine: String,
    pub api: String,
    pub kernel: String,
    pub architecture: String,
    pub components: serde_json::Value,
    pub policy: String,
}

#[derive(Debug)]
pub struct DockerExecutor {
    cli: docker::Connection,
    runtime: RuntimeDescription,
    resources: Option<crate::execution_resources::ResourcePolicy>,
}
