//! Cleaning up after a failed preparation.

use super::*;

pub(super) fn best_effort_failed_preparation_cleanup(
    write_state: impl FnOnce() -> Result<(), PreparationError>,
    release_lease: impl FnOnce() -> Result<(), PreparationError>,
) -> bool {
    if let Err(error) = write_state() {
        warn_preparation_cleanup_failure("write failed preparation state", &error);
    }
    match release_lease() {
        Ok(()) => true,
        Err(error) => {
            warn_preparation_cleanup_failure("release host resource lease", &error);
            false
        }
    }
}

pub(super) fn route_preparation_command_failure(
    error: &BrokerOpError,
    context: PreparationCommandFailureContext<'_>,
    recover_storage_pressure: impl FnOnce(&BrokerOpError) -> bool,
) -> bool {
    let PreparationCommandFailureContext {
        step,
        state_path,
        record,
        coordinator,
        grant,
        exit_code,
        write_exit_code,
    } = context;
    if matches!(
        error,
        BrokerOpError::Preparation(PreparationError::CleanupUnknown { .. })
    ) {
        // A process of the step may still run. Keep the durable in-progress
        // record and quarantine the host lease until an operator inspects
        // the effects and chooses how to reconcile them.
        quarantine_grant_best_effort(coordinator, grant);
        return false;
    }
    if matches!(
        error,
        BrokerOpError::Preparation(PreparationError::CommandOutcomeUnknown { .. })
    ) {
        // Cleanup was verified: no process of the step remains, but its
        // effects are unknown. Keep the in-progress record (which records
        // only the steps that finished) and release the lease, so the run
        // reads `interrupted` once this process exits and the next prepare
        // verifies its finished steps and reruns the rest, as the refusal's
        // `retry_prepare` action promises. A quarantined lease would hold the
        // record in progress and refuse that retry.
        release_grant_best_effort(coordinator, grant);
        return false;
    }

    let recovery_persisted = recover_storage_pressure(error);
    record.state = PreparationState::Failed;
    record.failed_step = Some(step.into());
    if write_exit_code {
        record.exit_code = exit_code;
    }
    record.completed_at = Some(now_ms());
    let lease_released = best_effort_failed_preparation_cleanup(
        || write_record(state_path, record),
        || release_grant(coordinator, grant),
    );
    recovery_persisted && lease_released
}
