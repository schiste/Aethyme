//! Auto-resolving repeatable fetches.

use super::*;

impl Broker {
    /// [`git_scopes::auto_resolve_repeatable_fetch`] for a caller that is
    /// about to report the row as blocking: a failure to resolve it is a
    /// warning and leaves today's block in place, never a new error.
    pub(super) fn auto_resolve_repeatable_fetch(
        &mut self,
        operation: &CoordinatedOperation,
        deadline: Option<std::time::Instant>,
    ) -> bool {
        match git_scopes::auto_resolve_repeatable_fetch(self, operation, deadline) {
            Ok(resolved) => resolved,
            Err(error) => {
                crate::warn_unrecorded(
                    "auto-resolve an interrupted repeatable fetch",
                    Err::<(), _>(error),
                );
                false
            }
        }
    }

    /// Resolve repeatable fetches left `outcome_unknown`, or `running` by a
    /// process that is gone, from broker open. Without this the row would
    /// still be reported as write-blocking until another write reached the
    /// same lock. Bounded: the host ledger is waited on for at most two
    /// seconds per row, and a row that cannot be resolved stays for the
    /// write path to retry.
    pub(crate) fn auto_resolve_abandoned_repeatable_fetches(
        &mut self,
    ) -> Result<usize, BrokerOpError> {
        let pending = self.store().pending_coordinated_operations()?;
        let mut resolved = 0;
        for operation in pending {
            if !git_scopes::records_repeatable_tracking_fetch(&operation) {
                continue;
            }
            let operation = match operation.status {
                OperationStatus::OutcomeUnknown => operation,
                OperationStatus::Running if process_is_gone(operation.pid) => {
                    self.store().transition_coordinated_operation(
                        operation.id,
                        OperationStatus::OutcomeUnknown,
                        operation.exit_code,
                        Some(r#"{"reason":"process_ended_without_outcome"}"#),
                    )?
                }
                _ => continue,
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            if self.auto_resolve_repeatable_fetch(&operation, Some(deadline)) {
                resolved += 1;
            }
        }
        Ok(resolved)
    }

    pub(crate) fn run_coordinated_operation_at(
        &mut self,
        request: CoordinatedCommand,
        cwd: &Path,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_at_with_wait(request, cwd, QueueWait::Forever)
    }
}
