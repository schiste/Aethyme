//! Describing and reading coordinated operations.

use super::*;

impl Broker {
    pub(super) fn describe_prepared_operation_wait(
        &mut self,
        operation_id: i64,
        holder: LockHolderInfo,
        blocked_scope: &str,
        enqueued_at: i64,
        waiting_started_at: i64,
    ) -> Result<String, BrokerOpError> {
        let mut details: serde_json::Value = serde_json::from_str(&coordination_wait_details(
            &holder,
            enqueued_at,
            waiting_started_at,
        ))
        .expect("coordination wait details are JSON");
        details["coordination_wait"]["blocked_scope"] = json!(blocked_scope);
        details["coordination_wait"]["safe_next_action"] = if holder.operation_id.is_some() {
            json!(
                "inspect the holder operation; a local broker commit may proceed in its own session"
            )
        } else {
            json!(
                "inspect live coordination waits for the blocked scope; the holder is not identified, so do not resolve a journal row by inference"
            )
        };
        details["coordination_wait"]["missing_evidence"] =
            json!("the matching operation lock has not been released");
        self.store()
            .annotate_prepared_operation(operation_id, &details.to_string())?;
        Ok(holder.description)
    }

    /// Return a bounded, read-only coordination measurement snapshot. The
    /// lock policy intentionally stays unchanged until this evidence shows
    /// that repository-wide contention remains material after local hooks are
    /// moved outside the lock.
    pub fn coordinated_operation_stats(
        &mut self,
        repository: Option<&str>,
        limit: u32,
    ) -> Result<crate::OperationStats, BrokerOpError> {
        Ok(crate::operation_stats::from_store(
            self.store(),
            repository,
            limit,
        )?)
    }

    pub fn show_coordinated_operation(
        &mut self,
        operation_id: i64,
    ) -> Result<OperationShowReport, BrokerOpError> {
        let operation = self.store().coordinated_operation(operation_id)?.ok_or(
            crate::BrokerError::CoordinatedOperationNotFound(operation_id),
        )?;
        let mut report = OperationShowReport::from_operation(operation);
        if outcome_journal::outcome_journal_pending(self.store().db_path(), operation_id) {
            report.outcome_journal = "pending";
        }
        Ok(report)
    }
}
