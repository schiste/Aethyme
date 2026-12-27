//! Moving a host operation between states.

use super::*;

impl HostOperationGuard {
    pub fn mark_running(&mut self) -> Result<(), HostOperationError> {
        self.transition(OperationStatus::Running, OperationStatus::Prepared)
    }

    pub fn finish(&mut self, status: OperationStatus) -> Result<(), HostOperationError> {
        if !matches!(
            status,
            OperationStatus::Succeeded | OperationStatus::Failed | OperationStatus::OutcomeUnknown
        ) {
            return Err(self.transition_error("succeeded, failed, or outcome_unknown"));
        }
        self.transition(status, OperationStatus::Running)?;
        self.terminal = true;
        Ok(())
    }

    fn transition(
        &mut self,
        status: OperationStatus,
        expected: OperationStatus,
    ) -> Result<(), HostOperationError> {
        if self.operation.status != expected {
            return Err(self.transition_error(expected.as_str()));
        }
        let now = now_ms();
        let finished_at = (status != OperationStatus::Running).then_some(now);
        self.conn.execute(
            "UPDATE host_operations SET status=?2, updated_at=?3, finished_at=?4
             WHERE operation_id=?1",
            params![
                self.operation.operation_id,
                status.as_str(),
                now,
                finished_at,
            ],
        )?;
        self.operation.status = status;
        self.operation.updated_at = now;
        self.operation.finished_at = finished_at;
        Ok(())
    }

    fn transition_error(&self, expected: &'static str) -> HostOperationError {
        HostOperationError::InvalidTransition {
            operation_id: self.operation.operation_id.clone(),
            actual: self.operation.status.as_str(),
            expected,
        }
    }
}
