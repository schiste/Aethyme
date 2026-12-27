//! Independent offline CLI assertions (#672), checked outside candidate authority.
//! The first profile observes sealed executable artifacts through fresh sandbox
//! invocations. Uploaded descriptors/result files never create TrustedEvidence.

use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_capture::{self as capture, CaptureReceipt, OperationId};
use crate::collaboration_state::CollaborationStore;
use crate::execution_snapshot::{self as snapshot, CommandSpec, ExecutionSnapshot};
use crate::execution_supervisor::{DockerExecutor, SealedArtifact, SupervisorError};
use crate::local_target::{self as target, ControllerOwner};
use aethyme_contracts::experimental_v0::source_snapshot::{EntryKind, SourceSnapshotId};
use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec, Record, RecordId, RecordSchema};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

mod applicable;
mod classify;
mod evidence;
mod evidence_types;
mod harness;
mod inventory;
mod inventory_reads;
mod inventory_types;
mod permits;
mod prepare;
mod producer;
mod retain;
mod subject;
#[cfg(test)]
pub(crate) mod tests;
mod verify;
mod verify_body;

pub(crate) use applicable::acceptance_guard;
pub use applicable::applicable;
#[cfg(test)]
use applicable::applicable_at;
use classify::classify;
pub use classify::load_evidence;
use evidence_types::AssertionObservation;
use evidence_types::EvidenceBody;
pub use evidence_types::EvidenceRef;
pub use evidence_types::TrustedEvidence;
pub use evidence_types::VerificationOutcome;
pub use harness::configure;
pub use harness::revoke;
pub use inventory_types::AssertionInventory;
use inventory_types::decode_record;
use inventory_types::digest;
use inventory_types::hex_bytes;
pub(crate) use permits::VerificationGuard;
pub use permits::existing_permit;
use permits::producer_guard;
use permits::producer_lock;
use prepare::ensure_supported_inventory;
pub use prepare::prepare;
pub use producer::ProducerPermit;
use producer::valid_name;
use retain::expected_body;
use retain::retain_evidence;
use subject::complete_pass;
use subject::inventory_from_inputs;
use subject::now;
use subject::subject_guard;
#[cfg(test)]
#[cfg(test)]
use verify::test_verify;
pub use verify::verify;
use verify_body::verify_body;

pub const PROFILE: &str = "aethyme.verify.offline-cli/provisional-v0";

pub const INVENTORY_SCHEMA: &str = "aethyme.assertion-inventory/provisional-v0";

pub const POLICY_SCHEMA: &str = "aethyme.verifier-policy/provisional-v0";

pub const EVIDENCE_SCHEMA: &str = "aethyme.verification-evidence/provisional-v0";

const NONZERO_EXIT_UNSUPPORTED: &str =
    "nonzero exit assertions require a separate stream-completion witness";

static INVENTORY: RecordSchema = RecordSchema {
    name: INVENTORY_SCHEMA,
    fields: &[FieldSpec {
        name: "cases",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

static POLICY: RecordSchema = RecordSchema {
    name: POLICY_SCHEMA,
    fields: &[FieldSpec {
        name: "policy",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

static EVIDENCE: RecordSchema = RecordSchema {
    name: EVIDENCE_SCHEMA,
    fields: &[FieldSpec {
        name: "observation",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Debug, thiserror::Error)]
pub enum VerificationError {
    #[error("unsupported verification profile: {0}")]
    Unsupported(String),
    #[error("invalid assertion inventory: {0}")]
    Inventory(String),
    #[error("verification subject or policy does not match")]
    Mismatch,
    #[error("verification producer is missing, revoked or stale")]
    Producer,
    #[error("verification evidence is missing, expired or not a complete pass")]
    Unfulfilled,
    #[error("verification catalogue changed")]
    Stale,
    #[error("verifier harness capture is incomplete ({code}): {detail}")]
    CaptureIncomplete { code: String, detail: String },
    #[error(transparent)]
    Supervisor(#[from] SupervisorError),
    #[error(transparent)]
    Resources(#[from] crate::execution_resources::ResourceError),
    #[error(transparent)]
    Budget(#[from] crate::local_budget::BudgetError),
    #[error(transparent)]
    Snapshot(#[from] snapshot::SnapshotError),
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Capture(#[from] capture::CaptureError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Controlled inventory: stdin/arguments are trials, not candidate reports.
/// Expected digests are checked by this native supervisor, not by the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertionCase {
    pub id: String,
    pub arguments: Vec<String>,
    pub stdin_hex: String,
    pub exit_code: u8,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifierPolicy {
    pub profile: String,
    pub runtime: String,
    pub image: String,
    pub harness: String,
    pub inventory: String,
    pub command: CommandSpec,
    pub max_age_ms: u64,
}

/// Inputs that can be chosen before the retained harness and canonical
/// inventory identities are known. The runtime profile is derived from the
/// explicitly probed Docker endpoint; the profile name is fixed by this
/// adapter rather than accepted from an operator file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifierPlan {
    pub image: String,
    pub command: CommandSpec,
    pub max_age_ms: u64,
}

/// Durable result of preparing a verifier policy. The capture receipt roots
/// the exact harness tree until the selected target revision takes its own
/// root during configure/freeze.
#[derive(Debug, Clone)]
pub struct PreparedVerifier {
    pub policy: VerifierPolicy,
    pub policy_id: RecordId,
    pub runtime: crate::execution_supervisor::RuntimeDescription,
    pub capture: CaptureReceipt,
    pub inventory_cases: usize,
    pub inventory_sha256: String,
}

/// Inputs for retaining an exact offline verifier input set.
pub struct VerifierPreparationRequest<'a> {
    pub operation_id: OperationId,
    pub harness_repository: &'a Path,
    pub harness_commit: &'a str,
    pub inventory_bytes: &'a [u8],
    pub plan: VerifierPlan,
    pub docker_cli: PathBuf,
    pub endpoint: &'a str,
}

#[cfg(test)]
mod prepare_preflight_tests {
    use super::*;

    #[test]
    fn prepare_rejects_nonzero_exit_before_runtime_or_capture_side_effects() {
        let mut fixture = crate::local_target::tests::Fixture::new();
        let inventory = AssertionInventory::new(vec![AssertionCase {
            id: "expected-failure".into(),
            arguments: vec![],
            stdin_hex: String::new(),
            exit_code: 2,
            stdout: format!("sha256:{}", ObjectDigest::of(b"").hex()),
            stderr: format!("sha256:{}", ObjectDigest::of(b"").hex()),
        }])
        .unwrap();
        let before = {
            let connection = fixture.store.connection();
            (
                connection
                    .query_row("SELECT count(*) FROM capture_operations", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap(),
                connection
                    .query_row("SELECT count(*) FROM retention_roots", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap(),
                connection
                    .query_row("SELECT count(*) FROM outbox", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap(),
            )
        };

        let result = prepare(
            &mut fixture.store,
            VerifierPreparationRequest {
                operation_id: OperationId::mint().unwrap(),
                harness_repository: Path::new("/no-such-harness"),
                harness_commit: "not-a-commit",
                inventory_bytes: &inventory.canonical_bytes(),
                plan: VerifierPlan {
                    image: "not-an-image".into(),
                    command: CommandSpec {
                        program: "/bin/sh".into(),
                        arguments: vec![],
                        environment: Default::default(),
                    },
                    max_age_ms: 1000,
                },
                docker_cli: PathBuf::from("/no-such-docker"),
                endpoint: "unix:///no-such-endpoint",
            },
        );
        assert!(matches!(
            result,
            Err(VerificationError::Unsupported(detail))
                if detail == NONZERO_EXIT_UNSUPPORTED
        ));

        let after = {
            let connection = fixture.store.connection();
            (
                connection
                    .query_row("SELECT count(*) FROM capture_operations", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap(),
                connection
                    .query_row("SELECT count(*) FROM retention_roots", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap(),
                connection
                    .query_row("SELECT count(*) FROM outbox", [], |row| {
                        row.get::<_, i64>(0)
                    })
                    .unwrap(),
            )
        };
        assert_eq!(after, before);
    }
}
