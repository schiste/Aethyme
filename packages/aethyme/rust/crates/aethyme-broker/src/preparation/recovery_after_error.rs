//! Releasing a grant and recovering after a failure.

use super::*;

impl Broker {
    pub(super) fn release_grant_after_error<T>(
        &mut self,
        result: Result<T, PreparationError>,
        coordinator: &mut Option<HostResourceCoordinator>,
        grant: &mut Option<crate::HostResourceGrant>,
        recheck: impl FnOnce() -> Result<(), PreparationError>,
    ) -> Result<T, PreparationError> {
        let error = match result {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let storage_refused = match &error {
            PreparationError::StorageUnavailable { .. } => true,
            _ => matches!(recheck(), Err(PreparationError::StorageUnavailable { .. })),
        };
        let recovery_persisted = storage_refused && self.persist_storage_recovery_request();
        let lease_released = release_grant_best_effort(coordinator, grant);
        if recovery_persisted && lease_released {
            self.start_storage_recovery_worker();
        }
        Err(error)
    }

    /// A package-manager command may fill its volume after preflight and then
    /// fail with an ordinary exit status. Recheck only the already-known write
    /// volumes on failure; this is an admission signal for later recovery, not
    /// a quota or a way to interrupt the command while it runs.
    pub(super) fn recover_storage_pressure_after_command_failure(
        &mut self,
        error: &BrokerOpError,
        recheck: impl FnOnce() -> Result<(), PreparationError>,
    ) -> bool {
        if is_storage_unavailable(error) {
            return self.persist_storage_refusal(error);
        }
        if let Err(pressure @ PreparationError::StorageUnavailable { .. }) = recheck() {
            return self.persist_storage_refusal(&pressure.into());
        }
        false
    }
}
