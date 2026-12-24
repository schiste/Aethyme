//! Payloads for gone holders, orphaned operations and guarded exec receipts.

use super::*;

/// `session.holder_gone`: the holder the broker found no longer running.
pub fn session_holder_gone_payload(holder: &crate::session_holder::AgentProcess) -> String {
    json!({
        "pid": holder.pid,
        "started": holder.started,
        "command": holder.command,
    })
    .to_string()
}

/// `guarded_exec.receipt_abandoned`: which receipt, the phase it was left in,
/// its last write, and the boot evidence that proves its command gone:
/// `reason` is `boot_id_changed` (the receipt names another boot) or
/// `written_before_boot` (no boot id recorded, last write well before boot).
pub(crate) fn operation_orphaned_running_payload(
    operation: &crate::CoordinatedOperation,
    grace_ms: i64,
) -> String {
    json!({
        "operation_id": operation.id,
        "status": operation.status.as_str(),
        "owner_pid": operation.pid,
        "last_update_at": operation.updated_at,
        "stale_grace_ms": grace_ms,
        "reason": "owner_process_gone",
    })
    .to_string()
}

pub(crate) fn guarded_exec_receipt_abandoned_payload(
    receipt_id: &str,
    previous_phase: &str,
    receipt_updated_at_ms: i64,
    receipt_boot_id: Option<&str>,
    evidence: &crate::host_boot::BootEvidence,
) -> String {
    json!({
        "receipt_id": receipt_id,
        "previous_phase": previous_phase,
        "receipt_updated_at_ms": receipt_updated_at_ms,
        "receipt_boot_id": receipt_boot_id,
        "boot_id": evidence.boot_id,
        "boot_time_ms": evidence.boot_ms,
        "reason": if receipt_boot_id.is_some() {
            "boot_id_changed"
        } else {
            "written_before_boot"
        },
    })
    .to_string()
}

/// `guarded_exec.receipt_late_outcome`: the command of a receipt already
/// settled as abandoned reported its real outcome after all. The receipt
/// keeps its settled state; this event keeps the outcome.
pub fn guarded_exec_receipt_late_outcome_payload(
    receipt_id: &str,
    command_outcome: &str,
    exit_code: Option<i32>,
    process_group_cleanup: &str,
) -> String {
    json!({
        "receipt_id": receipt_id,
        "command_outcome": command_outcome,
        "exit_code": exit_code,
        "process_group_cleanup": process_group_cleanup,
    })
    .to_string()
}
