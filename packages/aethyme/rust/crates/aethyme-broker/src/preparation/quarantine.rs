//! Quarantining a grant and warning.

use super::*;

pub(super) fn quarantine_grant_best_effort(
    coordinator: &mut Option<HostResourceCoordinator>,
    grant: &mut Option<crate::HostResourceGrant>,
) -> bool {
    let (Some(coordinator), Some(grant_ref)) = (coordinator.as_mut(), grant.as_ref()) else {
        if grant.is_some() {
            warn_preparation_cleanup_failure(
                "quarantine host resource lease after unverified process cleanup",
                &"coordinator is unavailable",
            );
            return false;
        }
        return true;
    };
    match coordinator.quarantine(
        &grant_ref.lease.lease_id,
        grant_ref.lease.generation,
        &grant_ref.ownership_token,
    ) {
        Ok(lease) if lease.state == crate::HostLeaseState::Quarantined => {
            grant.take();
            true
        }
        Ok(lease) => {
            warn_preparation_cleanup_failure(
                "quarantine host resource lease after unverified process cleanup",
                &format!("lease returned in unexpected state {:?}", lease.state),
            );
            false
        }
        Err(error) => {
            warn_preparation_cleanup_failure(
                "quarantine host resource lease after unverified process cleanup",
                &error,
            );
            false
        }
    }
}

pub(super) fn warn_preparation_cleanup_failure(action: &str, error: &impl std::fmt::Display) {
    eprintln!("warning: could not {action} after the preparation: {error}");
}
