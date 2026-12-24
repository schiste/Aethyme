//! Appointed Local controller integration. Only a private, freshly rechecked
//! acceptance grant can finish a wave. Receipts remain historical data.

use crate::Broker;
use crate::collaboration_archive as archive;
use crate::collaboration_gc::archive_use;
use crate::collaboration_state::CollaborationStore;
use crate::local_acceptance::{self as acceptance, QualifiedAcceptance};
use crate::local_source_transport::GitCarrier;
use crate::local_target::{self as target, ControllerOwner, Phase};
use crate::local_wave::{self as wave, WavePhase};
use aethyme_contracts::experimental_v0::{FieldKind, FieldSpec, Record, RecordId, RecordSchema};
pub use drive::{DrivePolicy, DriveResult, NativeGateMode, drive};
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
pub use service::{ServiceOutcome, ServicePolicy, ServiceReport, serve};
use std::path::Path;

pub mod bare_destination;
mod completion;
pub mod drive;
pub mod service;

pub use completion::complete;
use completion::complete_inner;

const SCHEMA: RecordSchema = RecordSchema {
    name: "aethyme.local-controller-completion/experimental-v1",
    fields: &[FieldSpec {
        name: "spec",
        required: true,
        kind: FieldKind::Opaque,
        capability: None,
    }],
    capabilities: &[],
};

#[derive(Debug, thiserror::Error)]
pub enum ControllerError {
    #[error("controller completion does not match the exact current wave")]
    Mismatch,
    #[error("controller dispatch is held: {0}; explicit reconciliation is required")]
    DispatchHeld(String),
    #[error(transparent)]
    Snapshot(#[from] crate::execution_snapshot::SnapshotError),
    #[error(transparent)]
    Budget(#[from] crate::local_budget::BudgetError),
    #[error(transparent)]
    Supervisor(#[from] crate::execution_supervisor::SupervisorError),
    #[error(transparent)]
    Verification(#[from] crate::execution_verifier::VerificationError),
    #[error(transparent)]
    Resources(#[from] crate::execution_resources::ResourceError),
    #[error(transparent)]
    Native(#[from] crate::native_gates::NativeGateError),
    #[error("controller record is not canonical: {0}")]
    Canonical(String),
    #[error(transparent)]
    Target(#[from] target::TargetError),
    #[error(transparent)]
    Wave(#[from] wave::WaveError),
    #[error(transparent)]
    CaptureNotice(#[from] crate::local_capture_notice::NoticeError),
    #[error(transparent)]
    Sensitive(#[from] crate::collaboration_sensitive::SensitiveError),
    #[error(transparent)]
    Acceptance(#[from] acceptance::AcceptanceError),
    #[error(transparent)]
    Transport(#[from] crate::local_source_transport::TransportError),
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Historical statement of the private grant actually consumed. This value
/// confers no provider, verification, dispatch or future generation authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompletionSpec {
    pub target: String,
    pub revision: String,
    pub epoch: String,
    pub wave: String,
    pub source: String,
    pub candidate_commit: String,
    pub candidate_tree: String,
    pub qualification: String,
    pub acceptance_receipt: String,
    pub accepted_commit: String,
    pub accepted_tree: String,
}

fn control_check(
    control: Option<(i64, &std::sync::atomic::AtomicBool)>,
) -> Result<(), ControllerError> {
    if let Some((deadline, cancel)) = control {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| ControllerError::Canonical(e.to_string()))?
            .as_millis();
        if cancel.load(std::sync::atomic::Ordering::SeqCst)
            || deadline <= 0
            || now >= deadline as u128
        {
            return Err(ControllerError::Mismatch);
        }
    }
    Ok(())
}

/// Read a historical completion. Canonical records and their SQL projections
/// must agree; this function cannot return a current private acceptance grant.
pub fn load(store: &CollaborationStore, key: &RecordId) -> Result<CompletionSpec, ControllerError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let row: (Vec<u8>, String, String, String) = store.read_connection().query_row(
        "SELECT body,wave,revision,target FROM local_controller_completions WHERE id=?1",
        [key.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let record = Record::decode(&row.0, &[&SCHEMA])
        .map_err(|error| ControllerError::Canonical(error.to_string()))?;
    let spec: CompletionSpec = serde_json::from_value(
        serde_json::from_slice::<serde_json::Value>(&row.0)?["spec"].clone(),
    )?;
    if record.id() != *key
        || record.canonical_bytes() != row.0
        || (
            spec.wave.as_str(),
            spec.revision.as_str(),
            spec.target.as_str(),
        ) != (row.1.as_str(), row.2.as_str(), row.3.as_str())
    {
        return Err(ControllerError::Mismatch);
    }
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn historical_completion_encoding_binds_every_identity() {
        let id = |label: &str| {
            format!(
                "sha256:{}",
                archive::ObjectDigest::of(label.as_bytes()).hex()
            )
        };
        let spec = CompletionSpec {
            target: "playground".into(),
            revision: id("revision"),
            epoch: "e".repeat(64),
            wave: id("wave"),
            source: id("source"),
            candidate_commit: "c".repeat(40),
            candidate_tree: "d".repeat(40),
            qualification: id("private qualification"),
            acceptance_receipt: id("receipt"),
            accepted_commit: "c".repeat(40),
            accepted_tree: "d".repeat(40),
        };
        let record = spec.record().unwrap();
        assert_eq!(
            Record::decode(&record.canonical_bytes(), &[&SCHEMA])
                .unwrap()
                .id(),
            record.id()
        );
        for field in [
            "target",
            "revision",
            "epoch",
            "wave",
            "source",
            "candidate_commit",
            "candidate_tree",
            "qualification",
            "acceptance_receipt",
            "accepted_commit",
            "accepted_tree",
        ] {
            let mut changed = serde_json::to_value(&spec).unwrap();
            changed[field] = json!(format!("{}changed", changed[field].as_str().unwrap()));
            let changed: CompletionSpec = serde_json::from_value(changed).unwrap();
            assert_ne!(
                record.id(),
                changed.record().unwrap().id(),
                "unbound historical completion field {field}"
            );
        }
    }
    #[test]
    fn public_transition_cannot_manufacture_delivery() {
        let mut f = target::tests::Fixture::new();
        let owner = target::acquire_controller(&mut f.store, "completion", "appointed").unwrap();
        let spec = f.spec();
        let revision = target::propose_revision(&mut f.store, &owner, spec).unwrap();
        target::select_revision(&mut f.store, &owner, &revision.id).unwrap();
        for next in [
            Phase::Admitting,
            Phase::WaveFrozen,
            Phase::Composing,
            Phase::Verifying,
        ] {
            let state = target::status(&f.store, owner.target()).unwrap();
            target::transition(&mut f.store, &owner, state.version, next).unwrap();
        }
        let state = target::status(&f.store, owner.target()).unwrap();
        assert!(matches!(
            target::transition(
                &mut f.store,
                &owner,
                state.version,
                Phase::ReadyForAcceptance
            ),
            Err(target::TargetError::VerificationUnavailable)
        ));
        assert_eq!(target::status(&f.store, owner.target()).unwrap(), state);
        assert!(
            target::dispositions(&f.store, &revision.id)
                .unwrap()
                .iter()
                .all(|entry| entry.status != target::Disposition::Delivered)
        );
        let count: i64 = f
            .store
            .read_connection()
            .query_row(
                "SELECT COUNT(*) FROM local_controller_completions",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
}
