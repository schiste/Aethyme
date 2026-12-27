//! Snapshots and proposals a revision must satisfy.

use super::*;

pub(super) fn require_snapshot(store: &CollaborationStore, value: &str) -> Result<(), TargetError> {
    require_snapshot_with_limits(
        store,
        value,
        crate::execution_snapshot::RECONSTRUCTION_LIMITS,
    )
}

pub(super) fn require_snapshot_with_limits(
    store: &CollaborationStore,
    value: &str,
    limits: archive::ReconstructionLimits,
) -> Result<(), TargetError> {
    let id = SourceSnapshotId::parse(value).map_err(|_| TargetError::Invalid("snapshot".into()))?;
    archive::validate_snapshot_bounded(store, &id, limits, |_| {})?;
    Ok(())
}

/// Validate operator input and retained subjects before a new appointment.
/// This is a bounded preflight observation; publication rechecks under guards.
pub(crate) fn validate_proposal(
    store: &CollaborationStore,
    spec: TargetSpec,
) -> Result<TargetSpec, TargetError> {
    validate_proposal_inner(store, spec, false)
}

pub(super) fn validate_d10_proposal(
    store: &CollaborationStore,
    spec: TargetSpec,
) -> Result<TargetSpec, TargetError> {
    validate_proposal_inner(store, spec, true)
}
