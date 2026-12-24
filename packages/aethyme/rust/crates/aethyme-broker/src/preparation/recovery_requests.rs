//! Storage refusals and recovery requests.

use super::*;

impl Broker {
    /// Persist a recovery generation without launching the worker. A caller
    /// holding the shared preparation lease must release it before launch.
    pub(super) fn persist_storage_refusal(&mut self, error: &BrokerOpError) -> bool {
        if !is_storage_unavailable(error) {
            return false;
        }
        self.persist_storage_recovery_request()
    }

    pub(super) fn persist_storage_recovery_request(&mut self) -> bool {
        match self.persist_artifact_sweep_recovery_request() {
            Ok(()) => true,
            Err(recovery_error) => {
                warn_preparation_cleanup_failure("persist cache recovery request", &recovery_error);
                false
            }
        }
    }

    pub(super) fn start_storage_recovery_worker(&mut self) {
        if let Err(recovery_error) = self.start_artifact_sweep_recovery_worker() {
            warn_preparation_cleanup_failure("start cache recovery worker", &recovery_error);
        }
    }
}
