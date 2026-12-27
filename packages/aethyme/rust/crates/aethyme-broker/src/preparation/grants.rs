//! Releasing grants and retry permission.

use super::*;

/// Whether the host resource database at `path` holds `lease_id` at exactly
/// `generation` in the `released` state with its holder process provably
/// gone. A missing database is never read as
/// evidence: a read-only open of one is an empty in-memory registry.
pub(super) fn lease_released_in(path: &Path, lease_id: &str, generation: u64) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(coordinator) = HostResourceCoordinator::open_read_only(path) else {
        return false;
    };
    // A succeeding preparer releases its lease a moment before it writes
    // `current`; until its process is gone, a released lease is not proof
    // that the run ended.
    matches!(
        coordinator.lease_state(lease_id),
        Ok(Some((crate::HostLeaseState::Released, recorded, holder_gone)))
            if recorded == generation && holder_gone
    )
}

pub(super) fn ensure_preparation_retry_allowed(
    session_id: i64,
    state: PreparationState,
) -> Result<(), PreparationError> {
    if state == PreparationState::InProgress {
        return Err(PreparationError::PriorPreparationIncomplete { session_id });
    }
    Ok(())
}

pub(super) fn release_grant_best_effort(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) -> bool {
    match release_grant(coordinator, grant) {
        Ok(()) => true,
        Err(error) => {
            warn_preparation_cleanup_failure("release host resource lease", &error);
            false
        }
    }
}
