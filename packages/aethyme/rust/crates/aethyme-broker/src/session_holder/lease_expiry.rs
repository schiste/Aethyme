//! Task-lease expiry and renewal.

use super::*;

/// Whether the task lease from this holder event has expired. Activity newer
/// than the binding timestamp extends its deadline; legacy and malformed
/// payloads return `None` so callers cannot confuse them with expiry.
pub(crate) fn task_lease_expired(
    event: &crate::Event,
    last_activity_at: i64,
    now_ms: i64,
) -> Option<bool> {
    let lease = task_lease(event)?;
    let deadline = event
        .ts
        .max(last_activity_at)
        .saturating_add(lease.duration_ms);
    Some(now_ms >= deadline)
}

/// A current lease binding may be renewed by a guarded command only after the
/// five-minute write interval. Clock rollback can delay a renewal but never
/// shortens the task lease.
pub(crate) fn task_lease_renewal_due(event: &crate::Event, now_ms: i64) -> bool {
    task_lease(event)
        .is_some_and(|_| now_ms.saturating_sub(event.ts) >= TASK_LEASE_RENEWAL_INTERVAL_MS)
}
