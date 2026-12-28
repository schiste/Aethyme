//! Coordinated operations that are not resolved.

use super::*;

pub(super) fn print_coordinated_operations(status: &crate::StatusView) {
    // A caller parked behind a wedged operation is inside a command
    // that never returns, so it cannot report its own wait. Status
    // is the out-of-band surface that can (issue #147).
    if !status.coordinated_operations.is_empty() {
        out!();
        let holders = status
            .coordinated_operations
            .iter()
            .filter(|operation| operation.holding_lock)
            .count();
        // Only a prepared row is queued for the lock; an `outcome_unknown`
        // row waits on reconciliation, not on the holder.
        let waiters = status
            .coordinated_operations
            .iter()
            .filter(|operation| !operation.holding_lock && operation.status == "prepared")
            .count();
        out!(
            "Coordinated operations: {} unresolved, {} holding a write lock, {} waiting",
            status.coordinated_operations.len(),
            holders,
            waiters
        );
        for operation in status.coordinated_operations.iter().take(10) {
            let role = if operation.holding_lock {
                "holding".to_string()
            } else {
                match operation.blocked_by {
                    Some(blocker) => format!("blocked by {blocker}"),
                    None => "queued".to_string(),
                }
            };
            out!(
                "  op {:<6} sess {:<4} {:<7} lock {:<28} {:<9} {:>8}  {} :: {}",
                operation.id,
                operation.session_id,
                operation.provider,
                operation.repository,
                operation.status,
                crate::operations::humanize_duration(operation.elapsed_seconds),
                role,
                crate::operations::operation_liveness_view_summary(&operation.liveness)
            );
        }
        if status.coordinated_operations.len() > 10 {
            out!("  and {} more", status.coordinated_operations.len() - 10);
        }
        out!("  inspect: aethyme broker advanced operations list");
    }
}
