//! Resolving the identity state of project files.

use super::*;

/// Resolve the exact identity map for a retained snapshot by replaying
/// immutable D10 revisions from the approved descriptor anchor. Ambiguous
/// competing maps and histories that depend on released captures remain
/// explicit Unknown results.
pub fn resolve_project_file_identity_state(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    snapshot: &SourceSnapshotId,
) -> Result<IdentityStateResolution, IdentityStoreError> {
    let archive_use = acquire_archive_use(store)?;
    resolve_project_file_identity_state_with_archive_use(store, binding, snapshot, &archive_use)
}

pub(crate) fn resolve_project_file_identity_state_with_archive_use(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    snapshot: &SourceSnapshotId,
    archive_use: &ArchiveUse,
) -> Result<IdentityStateResolution, IdentityStoreError> {
    validate_archive_use(store, archive_use)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    resolve_project_file_identity_state_locked(store, binding, snapshot)
}

fn resolve_project_file_identity_state_locked(
    store: &CollaborationStore,
    binding: &ApprovedProjectBinding,
    snapshot: &SourceSnapshotId,
) -> Result<IdentityStateResolution, IdentityStoreError> {
    validate_binding_store(store, binding)?;
    require_schema(store)?;
    if archive::retained(store, snapshot)?.is_none() {
        return Ok(IdentityStateResolution::Unknown {
            snapshot: snapshot.clone(),
            reason: IdentityStateUnknownReason::SnapshotNotRetained,
        });
    }
    let replay = replay_history(store, binding, &[])?;
    validate_cached_maps(store, &replay)?;
    if replay.conflicts.contains(snapshot) {
        return Ok(IdentityStateResolution::Unknown {
            snapshot: snapshot.clone(),
            reason: if replay.blocked_by_unretained.contains(snapshot) {
                IdentityStateUnknownReason::HistoryDependsOnUnretainedCapture
            } else {
                IdentityStateUnknownReason::CompetingHistories
            },
        });
    }
    let Some(state) = replay.states.get(snapshot) else {
        return Ok(IdentityStateResolution::Unknown {
            snapshot: snapshot.clone(),
            reason: IdentityStateUnknownReason::NoValidatedHistory,
        });
    };
    let resolved = resolved_state(binding, snapshot, state);
    if snapshot == binding.descriptor.anchor_snapshot() {
        Ok(IdentityStateResolution::Anchor(resolved))
    } else if snapshot == binding.bootstrap_snapshot() {
        Ok(IdentityStateResolution::Bootstrap(resolved))
    } else {
        Ok(IdentityStateResolution::Replayed(resolved))
    }
}
