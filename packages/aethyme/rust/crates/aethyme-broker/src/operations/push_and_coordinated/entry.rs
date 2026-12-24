//! Entry points at a repository root.

use super::*;

impl Broker {
    /// As [`Self::run_coordinated_operation_at`], but bound the complete
    /// operation admission and child process to the caller's wait budget.
    ///
    /// The original helper intentionally keeps the compatibility API's
    /// unbounded behavior. Delivery callers use this form because a remote
    /// fetch, push, or provider query must not leave the broker holding a
    /// repository lane forever when the network stops responding.
    pub(crate) fn run_coordinated_operation_at_with_wait(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_at_with_hooks(
            request,
            cwd,
            queue_wait,
            || Ok(()),
            |_, _| Ok(None),
        )
    }

    /// Execute through the normal coordinated-operation state machine while
    /// allowing a caller to revalidate local state under the repository lock,
    /// then durably journal structured successful stdout before success.
    pub(crate) fn run_coordinated_operation_at_with_hooks<P, F>(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
        pre_execute: P,
        on_success: F,
    ) -> Result<CoordinatedOperationReport, BrokerOpError>
    where
        P: FnOnce() -> Result<(), String>,
        F: FnOnce(&CapturedOutput, i64) -> Result<Option<serde_json::Value>, String>,
    {
        self.run_coordinated_operation_observing(
            request,
            cwd,
            queue_wait,
            pre_execute,
            on_success,
            None,
            None,
            None,
        )
    }
}
