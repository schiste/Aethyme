//! Removing one reconciled marker and reporting what happened.

use super::*;

impl ArtifactUseReconcileAttemptError {
    pub(super) fn into_stop_and_outcome(
        self,
    ) -> (
        ArtifactUseReconcileApplyStopKind,
        ArtifactUseReconcileOutcomeKind,
        String,
    ) {
        match self {
            Self::InventoryChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::InventoryChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::MarkerChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::MarkerChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::ProducerStillActive(reason) => (
                ArtifactUseReconcileApplyStopKind::ProducerStillActive,
                ArtifactUseReconcileOutcomeKind::Retained {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::ProcessProofUnknown(reason) => (
                ArtifactUseReconcileApplyStopKind::ProcessProofUnknown,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::RegistryChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::RegistryChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::LayoutChanged(reason) => (
                ArtifactUseReconcileApplyStopKind::LayoutChanged,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::MarkerRemovalFailed(reason) => (
                ArtifactUseReconcileApplyStopKind::MarkerRemovalFailed,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
            Self::MarkerDirectorySyncFailed(reason) => (
                ArtifactUseReconcileApplyStopKind::MarkerDirectorySyncFailed,
                ArtifactUseReconcileOutcomeKind::Unknown {
                    reason: reason.clone(),
                },
                reason,
            ),
        }
    }
}

pub(super) fn attempt_reconcile_marker_removal<F>(
    claim: &ArtifactUseReconcileClaim,
    selected_session_id: i64,
    cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
    registry: &crate::worktree_registry::ArtifactUsePrimaryRootWitnessGuard,
    expected_remaining: &[ReconcileMarkerRecord],
    filename: &str,
    after_unlink: &mut F,
) -> Result<(), ArtifactUseReconcileAttemptError>
where
    F: FnMut(&Path, &str),
{
    claim
        .verify_inventory(expected_remaining)
        .map_err(|error| ArtifactUseReconcileAttemptError::InventoryChanged(error.to_string()))?;
    let record = expected_remaining
        .iter()
        .find(|record| record.filename == filename)
        .ok_or_else(|| {
            ArtifactUseReconcileAttemptError::InventoryChanged(
                "planned marker disappeared before removal".into(),
            )
        })?;
    let (current, mut current_file) =
        read_reconcile_marker_file_with_handle(&claim.locations.marker_dir, filename)
            .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    if &current != record {
        return Err(ArtifactUseReconcileAttemptError::MarkerChanged(
            "artifact-use marker bytes or file identity changed before removal".into(),
        ));
    }
    match reconciliation_disposition(
        &claim.locations,
        selected_session_id,
        cohort,
        registry,
        &current,
    ) {
        ArtifactUseReconcileDisposition::RemoveIfConfirmed => {}
        ArtifactUseReconcileDisposition::Retain { reason } => {
            return Err(ArtifactUseReconcileAttemptError::ProducerStillActive(
                reason,
            ));
        }
        ArtifactUseReconcileDisposition::Unknown { reason } => {
            return Err(ArtifactUseReconcileAttemptError::ProcessProofUnknown(
                reason,
            ));
        }
    }
    registry
        .revalidate()
        .map_err(|error| ArtifactUseReconcileAttemptError::RegistryChanged(error.to_string()))?;
    claim
        .locations
        .require_existing_unchanged()
        .map_err(|error| ArtifactUseReconcileAttemptError::LayoutChanged(error.to_string()))?;
    super::super::verify_named_lock_file(&claim.locations.lock_path, &claim.checkout_lock_file)
        .map_err(|error| ArtifactUseReconcileAttemptError::LayoutChanged(error.to_string()))?;
    super::super::verify_named_lock_file(
        &claim.locations.layout_lock_path,
        &claim.layout_lock_file,
    )
    .map_err(|error| ArtifactUseReconcileAttemptError::LayoutChanged(error.to_string()))?;
    let marker_path = claim.locations.marker_dir.join(filename);
    let before_recheck = current_file
        .metadata()
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    if metadata_identity(&before_recheck)
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?
        != current.file_identity
    {
        return Err(ArtifactUseReconcileAttemptError::MarkerChanged(
            "artifact-use marker file identity changed before removal".into(),
        ));
    }
    current_file
        .seek(SeekFrom::Start(0))
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    let mut rechecked_bytes = Vec::new();
    (&mut current_file)
        .take(MAX_MARKER_BYTES + 1)
        .read_to_end(&mut rechecked_bytes)
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    super::super::verify_named_lock_file(&marker_path, &current_file)
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?;
    if rechecked_bytes != record.bytes
        || metadata_identity(
            &current_file.metadata().map_err(|error| {
                ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string())
            })?,
        )
        .map_err(|error| ArtifactUseReconcileAttemptError::MarkerChanged(error.to_string()))?
            != current.file_identity
    {
        return Err(ArtifactUseReconcileAttemptError::MarkerChanged(
            "artifact-use marker bytes changed immediately before removal".into(),
        ));
    }
    fs::remove_file(&marker_path).map_err(|error| {
        ArtifactUseReconcileAttemptError::MarkerRemovalFailed(error.to_string())
    })?;
    after_unlink(&claim.locations.marker_dir, filename);
    sync_directory(&claim.locations.marker_dir).map_err(|error| {
        ArtifactUseReconcileAttemptError::MarkerDirectorySyncFailed(error.to_string())
    })?;
    Ok(())
}
