//! Guards around releasing and supervising leases.

use super::*;

/// Leases an environment owns are released only through the environment,
/// after its destroy succeeded (#1211). Releasing or reconciling one here
/// would mark its namespace and ports free while its database or containers
/// may still exist.
pub(super) fn refuse_environment_owned(lease_id: &str, action: &str) -> Result<(), UsageError> {
    let store = crate::environments::store::default_store_path()
        .map_err(|error| UsageError::Message(error.to_string()))?;
    match crate::environments::lifecycle::environment_owning_lease(&store, lease_id)
        .map_err(|error| UsageError::Message(error.to_string()))?
    {
        Some(env_id) => Err(UsageError::Message(format!(
            "environment_owned: lease {lease_id} belongs to environment {env_id}; resources {action} \
             would free it without destroying what the environment created. Run \
             `aethyme env down {env_id}` (or `aethyme env destroy {env_id} --retry`); if its \
             resources are already gone, `aethyme env destroy {env_id} --abandon --reason \"...\"` \
             records that and releases the leases."
        ))),
        None => Ok(()),
    }
}

/// Record whether the wrapped command failed or the broker's own part of the
/// run did. The broker's part comes first: it needs action even when the
/// command failed too.
pub(super) fn note_supervised_failure(report: &crate::HostResourceRunReport) {
    if report.authority_lost {
        super::super::telemetry::set_outcome_reason("resource_authority_lost");
    } else if report.cleanup_exit_code.is_some_and(|code| code != 0) {
        super::super::telemetry::set_outcome_reason("cleanup_command_failed");
    } else if report.final_lease_state != crate::HostLeaseState::Released {
        super::super::telemetry::set_outcome_reason("resource_lease_not_released");
    } else {
        super::super::telemetry::mark_wrapped_command_failure(report.child_signal.is_some());
    }
}
