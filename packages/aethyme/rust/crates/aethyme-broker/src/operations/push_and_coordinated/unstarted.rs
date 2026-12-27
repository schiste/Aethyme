//! Operations that never started.

use super::*;

impl Broker {
    /// A record created before queueing must not linger as prepared when the
    /// operation never started. Best-effort: the caller is already returning the
    /// real failure, and the liveness-aware sweep is the backstop.
    pub(super) fn resolve_unstarted_operation(&mut self, id: i64, reason: &str) {
        self.resolve_unstarted_operation_with_details(id, json!({ "reason": reason }));
    }

    /// Resolve a write refused while waiting for `key`'s lock, naming the
    /// holder (from the journal, else from the record next to the lock) and
    /// how long this write waited.
    pub(super) fn resolve_lane_refusal(
        &mut self,
        id: i64,
        reason: &str,
        key: &str,
        holder: LockHolderInfo,
        lock_wait_started_at: Option<i64>,
        lanes: &LaneTelemetry,
    ) {
        let main_root = self.main_root().to_path_buf();
        let holder = with_recorded_holder(holder, &main_root, key);
        self.resolve_unstarted_operation_with_details(
            id,
            lane_refusal_details(reason, key, lock_wait_started_at, lanes, &holder),
        );
    }

    pub(super) fn resolve_unstarted_operation_with_details(
        &mut self,
        id: i64,
        details: serde_json::Value,
    ) {
        let details = details.to_string();
        crate::warn_unrecorded(
            "mark an unstarted coordinated operation failed",
            self.store().transition_coordinated_operation(
                id,
                OperationStatus::Failed,
                None,
                Some(&details),
            ),
        );
    }

    /// Reap prepared write rows whose client process is gone. This runs from
    /// broker open so a dead client is resolved by an independent invocation,
    /// not only when another write happens to reach the same lock.
    pub(crate) fn reap_abandoned_prepared_operations(&mut self) -> Result<usize, BrokerOpError> {
        let pending = self.store().pending_coordinated_operations()?;
        let mut reaped = 0;
        for operation in pending {
            if operation.status != OperationStatus::Prepared || !process_is_gone(operation.pid) {
                continue;
            }
            let mut details = operation
                .details_json
                .as_deref()
                .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
                .filter(serde_json::Value::is_object)
                .unwrap_or_else(|| json!({}));
            details["reason"] = json!("abandoned_before_start");
            details["reaped_by"] = json!("broker_open");
            self.store().transition_coordinated_operation(
                operation.id,
                OperationStatus::Failed,
                None,
                Some(&details.to_string()),
            )?;
            reaped += 1;
        }
        Ok(reaped)
    }
}
