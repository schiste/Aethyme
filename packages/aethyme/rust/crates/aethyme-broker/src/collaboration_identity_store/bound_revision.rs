//! Resolving bound contribution revisions.

use super::*;

/// Resolve a target-pinned immutable revision only after validating the exact
/// archive object, brief reference, capture lineage, project binding,
/// ContributionId seed, and the base-to-result identity transition.
pub fn resolve_bound_contribution_revision(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    revision_record_id: &RecordId,
    expected_revision_object: ObjectDigest,
    expected_contribution: &ContributionId,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    let archive_use = acquire_archive_use(store)?;
    resolve_bound_contribution_revision_with_archive_use(
        store,
        binding,
        revision_record_id,
        expected_revision_object,
        expected_contribution,
        &archive_use,
    )
}

/// Resolve one exact target-pinned revision while the caller retains the
/// shared archive barrier.
pub(crate) fn resolve_bound_contribution_revision_with_archive_use(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    revision_record_id: &RecordId,
    expected_revision_object: ObjectDigest,
    expected_contribution: &ContributionId,
    archive_use: &ArchiveUse,
) -> Result<ResolvedContributionRevision, IdentityStoreError> {
    let pin = ContributionRevisionPin {
        revision_record_id,
        object_digest: expected_revision_object,
        contribution_id: expected_contribution,
    };
    let mut rows =
        resolve_bound_contribution_revisions_with_archive_use(store, binding, &[pin], archive_use)?;
    rows.remove(revision_record_id)
        .ok_or_else(|| IdentityStoreError::UnknownRevision(revision_record_id.as_str().into()))
}

/// Resolve a bounded set of target/context revision pins using one validated
/// history replay. The result is keyed by immutable revision RecordId.
pub fn resolve_bound_contribution_revisions(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    pins: &[ContributionRevisionPin<'_>],
) -> Result<BTreeMap<RecordId, ResolvedContributionRevision>, IdentityStoreError> {
    let archive_use = acquire_archive_use(store)?;
    resolve_bound_contribution_revisions_with_archive_use(store, binding, pins, &archive_use)
}

/// Resolve revision pins while the caller retains the shared archive barrier.
pub(crate) fn resolve_bound_contribution_revisions_with_archive_use(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    pins: &[ContributionRevisionPin<'_>],
    archive_use: &ArchiveUse,
) -> Result<BTreeMap<RecordId, ResolvedContributionRevision>, IdentityStoreError> {
    validate_archive_use(store, archive_use)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    validate_binding_store(store, binding)?;
    require_schema(store)?;

    if pins.len() > MAX_REPLAY_REVISIONS {
        return Err(IdentityStoreError::ReplayLimit);
    }
    let mut seen = BTreeSet::new();
    for pin in pins {
        if !seen.insert(pin.revision_record_id.clone()) {
            return Err(IdentityStoreError::DuplicateRevisionPin(
                pin.revision_record_id.as_str().to_string(),
            ));
        }
    }
    if pins.is_empty() {
        return Ok(BTreeMap::new());
    }

    let selected_revision_ids: Vec<_> = pins
        .iter()
        .map(|pin| pin.revision_record_id.clone())
        .collect();
    let replay = replay_history(store, binding, &selected_revision_ids)?;
    validate_cached_maps(store, &replay)?;
    let mut resolved = BTreeMap::new();
    for pin in pins {
        let item = resolve_bound_contribution_revision_from_replay(
            store,
            binding,
            &replay,
            pin.revision_record_id,
            pin.object_digest,
            pin.contribution_id,
        )?;
        resolved.insert(pin.revision_record_id.clone(), item);
    }
    Ok(resolved)
}
