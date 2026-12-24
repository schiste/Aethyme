//! Quarantine for an unconfirmed termination.

use super::*;

pub(super) fn quarantine_unconfirmed_termination<F, O>(
    coordinator: &mut HostResourceCoordinator,
    grant: &mut HostResourceGrant,
    detail: String,
    event: &mut F,
    observe_phase: &mut O,
) -> HostResourceRunError
where
    F: FnMut(&str),
    O: FnMut(&'static str, u128),
{
    let lease_id = grant.lease.lease_id.clone();
    grant.lease.state = HostLeaseState::Quarantined;
    let lease_state = match quarantine_run_lease_observed(coordinator, grant, observe_phase) {
        Ok(lease) => {
            grant.lease = lease;
            grant.lease.state.as_str().to_string()
        }
        Err(error) => format!("quarantine could not be confirmed: {error}"),
    };
    event(&format!(
        "supervised child status unavailable; lease {lease_id} {lease_state}"
    ));
    HostResourceRunError::TerminationUnconfirmed {
        lease_id,
        lease_state,
        detail,
    }
}
