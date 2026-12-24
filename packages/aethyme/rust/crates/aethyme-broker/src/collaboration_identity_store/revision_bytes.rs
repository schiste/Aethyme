//! Validating revision bytes under the guard.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn validate_bound_contribution_revision_bytes_locked(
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
    validate_binding_store(store, binding)?;
    require_schema(store)?;
    if !base_state.belongs_to(binding) {
        return Err(IdentityStoreError::ForeignStore);
    }

    let selected_base_proofs: Vec<_> = provenance_ids(base_state.provenance())
        .into_iter()
        .collect();
    let replay = replay_history(store, binding, &selected_base_proofs)?;
    validate_cached_maps(store, &replay)?;
    let trusted_base = unique_state(&replay, base_state.snapshot_id())?;
    if trusted_base.state != *base_state.state() {
        return Err(IdentityStoreError::Corrupt(
            "received revision base state differs from replay-verified local history".into(),
        ));
    }
    let verified_base = resolved_state(binding, base_state.snapshot_id(), trusted_base);

    if ObjectDigest::of(revision_bytes) != expected_object_digest {
        return Err(IdentityStoreError::Corrupt(
            "received revision bytes differ from the pinned object digest".into(),
        ));
    }
    let (revision, observed_record_id) = ContributionRevision::from_record(revision_bytes)?;
    if observed_record_id != *expected_record_id
        || revision.project_id() != binding.project_id()
        || revision.contribution_id() != expected_contribution
        || expected_capture_lineage.is_some_and(|lineage| revision.capture_record_id() != lineage)
    {
        return Err(IdentityStoreError::Corrupt(
            "received revision differs from its pinned record, project, contribution, or lineage"
                .into(),
        ));
    }
    if revision.base() != base_state.snapshot_id() {
        return Err(IdentityStoreError::Corrupt(
            "received revision base snapshot differs from the trusted identity state".into(),
        ));
    }

    let (brief_object_digest, brief, brief_record_bytes) = match (revision.brief(), brief_bytes) {
        (None, None) => (None, None, None),
        (Some(reference), Some(bytes)) => {
            let digest = ObjectDigest::of(bytes);
            if digest.hex().as_str() != reference.object_sha256.as_str() {
                return Err(IdentityStoreError::Corrupt(
                    "received brief bytes differ from the immutable revision digest".into(),
                ));
            }
            let (brief, observed_brief_id) = Brief::from_record(bytes)?;
            if observed_brief_id.as_str() != reference.record_id.as_str() {
                return Err(IdentityStoreError::Corrupt(
                    "received brief bytes differ from the immutable revision RecordId".into(),
                ));
            }
            (Some(digest), Some(brief), Some(bytes.to_vec()))
        }
        _ => {
            return Err(IdentityStoreError::Corrupt(
                "received revision brief reference and exact brief bytes disagree".into(),
            ));
        }
    };

    for snapshot in [revision.base(), revision.result()] {
        if archive::retained(store, snapshot)?.is_none() {
            return Err(IdentityStoreError::UnknownSnapshot {
                snapshot: snapshot.as_str().to_string(),
                reason: IdentityStateUnknownReason::SnapshotNotRetained,
            });
        }
    }
    let base = read_retained_snapshot(store, revision.base())?;
    let result = read_retained_snapshot(store, revision.result())?;
    let operations = explicit_operations(&revision, verified_base.state())?;
    let transition = advance_file_identities(
        binding.project_id(),
        verified_base.state(),
        revision.contribution_id().as_str(),
        &base,
        &result,
        &operations,
    )
    .map_err(|error| IdentityStoreError::Corrupt(error.to_string()))?;
    let computed: Vec<_> = transition
        .changes()
        .iter()
        .map(|change| change.to_value())
        .collect();
    if computed.as_slice() != revision.source_changes() {
        return Err(IdentityStoreError::Corrupt(
            "received source changes or FileIds differ from the validated transition".into(),
        ));
    }

    let base_revision_record_ids: Vec<_> = provenance_ids(verified_base.provenance())
        .into_iter()
        .collect();
    let result_state = ResolvedProjectFileIdentityState {
        store_project: binding.store_project.clone(),
        store_dir: binding.store_dir.clone(),
        descriptor_record_id: binding.descriptor_record_id.clone(),
        snapshot: revision.result().clone(),
        state: transition.result_identity_state(),
        provenance: IdentityStateProvenance::RevisionTransition {
            revision_record_id: observed_record_id.clone(),
            base_revision_record_ids,
        },
    };
    let (identity_proof_revision_ids, identity_proof_object_digests) = identity_proof_artifacts(
        &replay,
        &verified_base,
        &observed_record_id,
        expected_object_digest,
        brief_object_digest,
    )?;
    let capture_record_id = revision.capture_record_id().clone();
    Ok(ResolvedContributionRevision {
        revision,
        record_id: observed_record_id,
        operation_id: None,
        object_digest: expected_object_digest,
        brief_object_digest,
        brief,
        brief_record_bytes,
        capture_record_id,
        base_state: verified_base,
        result_state,
        identity_transition: transition,
        identity_proof_revision_ids,
        identity_proof_object_digests,
    })
}
