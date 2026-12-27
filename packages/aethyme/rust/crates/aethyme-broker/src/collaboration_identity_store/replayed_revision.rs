//! Taking a bound revision from a replay.

use super::*;

pub(super) fn resolve_bound_contribution_revision_from_replay(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    replay: &ReplayIndex,
    revision_record_id: &RecordId,
    expected_revision_object: ObjectDigest,
    expected_contribution: &ContributionId,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    let Some(row) = replay.rows.get(revision_record_id) else {
        return Err(IdentityStoreError::UnknownRevision(
            revision_record_id.as_str().to_string(),
        ));
    };
    if row.object_digest != expected_revision_object
        || row.revision.contribution_id() != expected_contribution
    {
        return Err(IdentityStoreError::Corrupt(
            "target revision pin differs from the retained revision object".into(),
        ));
    }
    let base = unique_state(replay, row.revision.base())?;
    if !row.source_retained
        || archive::retained(store, row.revision.base())?.is_none()
        || archive::retained(store, row.revision.result())?.is_none()
    {
        return Err(IdentityStoreError::UnknownSnapshot {
            snapshot: row.revision.result().as_str().to_string(),
            reason: IdentityStateUnknownReason::SnapshotNotRetained,
        });
    }
    let transition = replay
        .transitions
        .get(revision_record_id)
        .cloned()
        .ok_or_else(|| IdentityStoreError::UnknownSnapshot {
            snapshot: row.revision.result().as_str().to_string(),
            reason: if replay.blocked_by_unretained.contains(row.revision.result()) {
                IdentityStateUnknownReason::HistoryDependsOnUnretainedCapture
            } else {
                IdentityStateUnknownReason::NoValidatedHistory
            },
        })?;
    let base_state = resolved_state(binding, row.revision.base(), base);
    let (identity_proof_revision_ids, identity_proof_object_digests) = identity_proof_artifacts(
        replay,
        &base_state,
        &row.record_id,
        row.object_digest,
        row.brief_object_digest,
    )?;
    let base_revision_record_ids = base.provenance.iter().cloned().collect();
    let result_state = ResolvedProjectFileIdentityState {
        store_project: binding.store_project.clone(),
        store_dir: binding.store_dir.clone(),
        descriptor_record_id: binding.descriptor_record_id.clone(),
        snapshot: row.revision.result().clone(),
        state: transition.result_identity_state(),
        provenance: IdentityStateProvenance::RevisionTransition {
            revision_record_id: row.record_id.clone(),
            base_revision_record_ids,
        },
    };
    Ok(ResolvedContributionRevision {
        revision: row.revision.clone(),
        record_id: row.record_id.clone(),
        operation_id: Some(row.operation_id.clone()),
        object_digest: row.object_digest,
        brief_object_digest: row.brief_object_digest,
        brief: row.brief.clone(),
        brief_record_bytes: row.brief_record_bytes.clone(),
        capture_record_id: row.lineage_record_id.clone(),
        base_state,
        result_state,
        identity_transition: transition,
        identity_proof_revision_ids,
        identity_proof_object_digests,
    })
}

/// Validate exact received revision bytes without requiring a local
/// `contribution_revisions` row. The base state must first be resolved from
/// this store's approved descriptor/history; both source snapshots must be
/// retained in this store. This is suitable for validating an imported D10
/// packet before indexing its immutable revision record.
#[allow(clippy::too_many_arguments)]
pub fn validate_bound_contribution_revision_bytes(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    base_state: &ResolvedProjectFileIdentityState,
    expected_record_id: &RecordId,
    expected_object_digest: ObjectDigest,
    expected_contribution: &ContributionId,
    expected_capture_lineage: Option<&RecordId>,
    revision_bytes: &[u8],
    brief_bytes: Option<&[u8]>,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    let archive_use = acquire_archive_use(store)?;
    validate_bound_contribution_revision_bytes_with_archive_use(
        store,
        binding,
        base_state,
        expected_record_id,
        expected_object_digest,
        expected_contribution,
        expected_capture_lineage,
        revision_bytes,
        brief_bytes,
        &archive_use,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_bound_contribution_revision_bytes_with_archive_use(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    base_state: &ResolvedProjectFileIdentityState,
    expected_record_id: &RecordId,
    expected_object_digest: ObjectDigest,
    expected_contribution: &ContributionId,
    expected_capture_lineage: Option<&RecordId>,
    revision_bytes: &[u8],
    brief_bytes: Option<&[u8]>,
    archive_use: &ArchiveUse,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    validate_archive_use(store, archive_use)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    validate_bound_contribution_revision_bytes_locked(
        store,
        binding,
        base_state,
        expected_record_id,
        expected_object_digest,
        expected_contribution,
        expected_capture_lineage,
        revision_bytes,
        brief_bytes,
    )
}
