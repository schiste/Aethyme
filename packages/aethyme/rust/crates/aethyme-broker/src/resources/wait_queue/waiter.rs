//! What one queued waiter demands.

use super::*;

#[derive(Debug, Clone)]
pub(in super::super) struct QueuedWaiter {
    pub ticket: i64,
    pub request_id: String,
    pub request_digest: String,
    pub repository: String,
    pub run_id: String,
    pub waiter_pid: Option<i64>,
    /// Everything the request needs from the queue. `None` when the stored
    /// JSON could not be read; such a row is reaped.
    pub demands: Option<Vec<WaiterDemand>>,
    /// The subset it currently holds against later requests. `None` when
    /// unreadable; such a row is reaped.
    pub reserved: Option<Vec<WaiterDemand>>,
    pub enqueued_at: i64,
    pub deadline_at: i64,
    pub heartbeat_at: i64,
    pub times_skipped: u64,
    /// Leases granted past it on something it reserves.
    pub passed_by: BTreeSet<String>,
}

impl QueuedWaiter {
    pub(super) fn arrival(&self) -> i64 {
        self.ticket
    }

    /// Gone process, passed deadline, stale heartbeat or unreadable demands.
    /// The short deadline grace lets a waiter's own final attempt, made at
    /// its deadline, still see its row instead of reaping it.
    pub fn is_dead(&self, now: i64) -> bool {
        self.demands.is_none()
            || self.reserved.is_none()
            || self.deadline_at.saturating_add(WAITER_DEADLINE_GRACE_MS) <= now
            || self.heartbeat_at.saturating_add(WAITER_STALE_MS) <= now
            || self.waiter_pid.is_some_and(holder_process_is_gone)
    }

    pub(super) fn demands(&self) -> &[WaiterDemand] {
        self.demands.as_deref().unwrap_or(&[])
    }

    pub fn reserved(&self) -> &[WaiterDemand] {
        self.reserved.as_deref().unwrap_or(&[])
    }
}
