//! The handoff report and its pending operations.

use super::*;

impl Broker {
    // ── finish ────────────────────────────────────────────────────────

    pub(in super::super) fn handoff_report(
        event: crate::types::Event,
    ) -> Result<SessionHandoffReport, BrokerOpError> {
        let payload =
            event
                .payload_json
                .as_deref()
                .ok_or_else(|| BrokerOpError::InvalidHandoffEvent {
                    event_id: event.id,
                    reason: "payload is missing".into(),
                })?;
        let handoff = serde_json::from_str::<FinishHandoff>(payload).map_err(|error| {
            BrokerOpError::InvalidHandoffEvent {
                event_id: event.id,
                reason: error.to_string(),
            }
        })?;
        if event.session_id != Some(handoff.session_id) {
            return Err(BrokerOpError::InvalidHandoffEvent {
                event_id: event.id,
                reason: "payload session_id does not match event session_id".into(),
            });
        }
        Ok(SessionHandoffReport {
            event_id: event.id,
            recorded_at: event.ts,
            handoff,
        })
    }
}

pub(super) fn pending_operation_views(
    pending_rows: &[crate::types::CoordinatedOperation],
    now_ms: i64,
) -> Vec<PendingOperationView> {
    let mut holder_by_repository: std::collections::HashMap<&str, i64> =
        std::collections::HashMap::new();
    for operation in pending_rows {
        if operation.status == crate::types::OperationStatus::Running {
            holder_by_repository
                .entry(operation.repository.as_str())
                .or_insert(operation.id);
        }
    }
    pending_rows
        .iter()
        .map(|operation| {
            let holder = holder_by_repository
                .get(operation.repository.as_str())
                .copied();
            let holding_lock = holder == Some(operation.id);
            PendingOperationView {
                id: operation.id,
                session_id: operation.session_id,
                provider: operation.provider.as_str().to_string(),
                repository: operation.repository.clone(),
                scope: operation.scope.clone(),
                status: operation.status.as_str().to_string(),
                pid: operation.pid,
                elapsed_seconds: now_ms.saturating_sub(operation.created_at).max(0) as u64 / 1_000,
                holding_lock,
                blocked_by: if holding_lock { None } else { holder },
                liveness: crate::operations::operation_liveness_view(operation),
            }
        })
        .collect::<Vec<_>>()
}
