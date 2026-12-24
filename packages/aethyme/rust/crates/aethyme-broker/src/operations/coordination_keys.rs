//! Coordination keys and repository-wide writes.

use super::*;

/// Whether `checkout` has the canonical coordination key the lanes are keyed
/// by. Without one, coordinated writers cannot be ordered against at all, so a
/// `None` from [`try_acquire_local_repository_read_lanes`] means "not
/// applicable" rather than "busy".
pub(crate) fn local_repository_has_coordination_key(
    checkout: &crate::GitRepo,
) -> Result<bool, BrokerOpError> {
    Ok(local_repository_coordination_key(checkout, None)?.is_some())
}

/// Whether a coordinated repository-wide Git write may have run on
/// `repository` since `generation` was read: one queued after it, or one that
/// was queued but not started then (`pending_at_generation`) and has started
/// or settled since. Read with the shared lanes held at both ends, this proves
/// no such writer held the exclusive lane in between, without holding any lane
/// across that interval.
pub(crate) fn repository_wide_write_since(
    store: &crate::BrokerStore,
    repository: &str,
    generation: i64,
    pending_at_generation: &[i64],
) -> Result<bool, crate::BrokerError> {
    let wide = |operation: &CoordinatedOperation| {
        operation.provider == OperationProvider::Git && stored_resource_scope(operation).is_none()
    };
    if store
        .coordinated_writes_queued_after(repository, generation)?
        .iter()
        .any(wide)
    {
        return Ok(true);
    }
    for id in pending_at_generation {
        match store.coordinated_operation(*id)? {
            Some(operation) if operation.status == OperationStatus::Prepared => {}
            // Started, settled, or gone: it may have held the exclusive lane.
            _ => return Ok(true),
        }
    }
    Ok(false)
}

/// Ids of the repository-wide Git writes queued (`Prepared`) on `repository`:
/// they have not taken the exclusive lane yet, but may after this call.
pub(crate) fn pending_repository_wide_writes(
    store: &crate::BrokerStore,
    repository: &str,
) -> Result<Vec<i64>, crate::BrokerError> {
    Ok(store
        .unresolved_coordinated_operations(repository)?
        .into_iter()
        .filter(|operation| {
            operation.status == OperationStatus::Prepared
                && operation.provider == OperationProvider::Git
                && stored_resource_scope(operation).is_none()
        })
        .map(|operation| operation.id)
        .collect())
}

/// Whether a repo-wide mutating operation has an outcome that may still affect
/// the repository after its writer process lost the shared flock. Prepared
/// records can be queued before taking the lock, so they do not prove that a
/// child may have escaped; Running and OutcomeUnknown do.
pub(crate) fn has_unresolved_repository_wide_mutation(
    store: &crate::BrokerStore,
    repository: &str,
) -> Result<bool, crate::BrokerError> {
    Ok(store
        .unresolved_coordinated_operations(repository)?
        .iter()
        .any(|operation| {
            matches!(
                operation.status,
                OperationStatus::Running | OperationStatus::OutcomeUnknown
            ) && (stored_resource_scope(operation).is_none()
                // A session-branch commit holds only its branch lane, but it
                // moves a local branch a submission plan may be built from.
                || session_commit_scope(operation).is_some())
        }))
}
