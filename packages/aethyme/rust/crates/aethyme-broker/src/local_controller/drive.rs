//! One bounded, explicitly appointed Local execution. Persisted dispatch is
//! never retried automatically, including after a lost response or restart.

use super::*;
use crate::collaboration_archive::{CommitOid, ObjectDigest};
use crate::execution_resources::{build_envelope, verify_envelope};
use crate::execution_snapshot::{self as snapshot, ExecutionSpec};
use crate::execution_supervisor::{DockerExecutor, Outcome};
use crate::execution_verifier::{self as verifier, ProducerPermit, VerificationOutcome};
use crate::local_budget::{self as budget, AdmissionRoute, WorkKind};
use crate::local_source_transport as transport;
use crate::native_gates;
use crate::resolution::FailedCheck;
use rusqlite::OptionalExtension;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

mod accounting;
mod deadline;
mod entry;
mod failed_checks;
mod gate_stage;
#[cfg(test)]
#[path = "drive_resolution_tests.rs"]
mod resolution_tests;
mod run;
#[cfg(all(test, unix))]
#[path = "drive_tests.rs"]
pub(crate) mod tests;

use accounting::canonical;
use accounting::close;
use accounting::reserve;
use deadline::admit_before_deadline;
use deadline::check;
use deadline::clock;
use deadline::dispatch_deadline;
pub use entry::drive;
pub(super) use entry::drive_until;
use failed_checks::FailedCheckRequestContext;
use failed_checks::raise_failed_check_request;
use failed_checks::trusted_native_failed_checks;
pub(super) use gate_stage::NativeStage;
use gate_stage::dispatch_succeeded;
pub(super) use gate_stage::native_stage;
#[cfg(all(test, unix))]
use gate_stage::require_fresh_native;
use run::run;

const RUN_SCHEMA: RecordSchema = RecordSchema {
    name: "aethyme.local-controller-run/experimental-v1",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

/// Operator-selected execution profile, never supplied by candidate source.
/// The candidate source field is replaced with the actual frozen wave subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrivePolicy {
    pub execution: ExecutionSpec,
    pub wave_policy: wave::WavePolicy,
    pub max_wall_ms: i64,
    /// Explicit permission for the repository's no-command native policy.
    /// Only consulted when `native_gates` is `required`.
    pub allow_empty_native_gates: bool,
    /// Whether candidate code also runs through the repository's native gate
    /// commands before the Docker build. Absent means `off`.
    #[serde(default)]
    pub native_gates: NativeGateMode,
}

/// Native gate commands execute candidate-controlled code (build scripts,
/// tests, binaries built from the candidate tree) with the operator's full
/// host authority: inherited environment and credentials, the operator's
/// filesystem, and the network. They are not a sandbox. Local acceptance
/// always rests on the confined Docker build and the independent verifier,
/// so native gates stay off unless an operator explicitly opts in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeGateMode {
    /// Freeze the native job for the record, abandon it before dispatch, and
    /// run no native command. The Docker build and verifier still gate.
    #[default]
    Off,
    /// Run native gates with host authority; a failure holds the wave.
    Required,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Dispatching,
    Completed,
    Held,
    Unknown,
}

#[derive(Debug)]
pub enum DriveResult {
    Waiting(Box<wave::Admission>),
    Completed {
        completion: Box<CompletionSpec>,
        historical: bool,
    },
    Held {
        wave: RecordId,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunSpec {
    target: String,
    revision: String,
    epoch: String,
    wave: String,
    policy: DrivePolicy,
    deadline_ms: i64,
}
