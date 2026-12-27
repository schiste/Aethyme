//! What the queue report and wait statistics hold.

use super::*;

/// Registration data for a request that is willing to wait.
pub(in super::super) struct WaitRegistration {
    pub pid: i64,
    pub deadline_at: i64,
    /// Original ticket and arrival time, kept if this waiter's row was reaped
    /// while it still polled (for example after a long stall), so it re-enters
    /// at its original place instead of the back.
    pub ticket: Option<i64>,
    pub enqueued_at: Option<i64>,
}

/// Queue standing of one request, reported by `acquire`/`run` contention
/// output and by `explain`. It never carries ownership credentials.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceQueueReport {
    pub schema: String,
    /// True when this request currently has a durable waiter record.
    pub queued: bool,
    /// Distinct live waiters ahead of this request on any queued resource it
    /// demands; 0 is the head. A request without a record counts every live
    /// waiter on its resources, which is where it would join.
    pub position: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enqueued_at: Option<i64>,
    pub waited_ms: u64,
    /// Grants made to requests that arrived later while this one waited.
    pub times_skipped: u64,
    pub resources: Vec<HostResourceQueueStanding>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceQueueStanding {
    /// `capacity` or `exclusive_key`.
    pub kind: String,
    /// Pool or exclusive-key name.
    pub resource: String,
    pub waiters_ahead: u32,
    pub waiters_behind: u32,
    /// Capacity units demanded by the waiters ahead (0 for a key).
    pub units_ahead: u64,
    pub units_requested: u64,
    /// Units currently allocated to leases (0 or 1 holder for a key).
    pub units_allocated: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    pub holders: Vec<HostResourceQueueHolder>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceQueueHolder {
    pub lease_id: String,
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder_pid: Option<u32>,
}

/// One live waiter as shown by inventory. No credentials.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceWaiter {
    pub request_id: String,
    pub repository: String,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiter_pid: Option<u32>,
    pub position: u32,
    pub enqueued_at: i64,
    pub deadline_at: i64,
    pub waited_ms: u64,
    pub times_skipped: u64,
    pub demands: Vec<HostResourceWaiterDemand>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceWaiterDemand {
    pub kind: String,
    pub resource: String,
    /// Whether the waiter currently holds this resource against later
    /// requests (it has been contended for it).
    pub reserved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Phase-level evidence from one acquisition, for command metrics.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceWaitStats {
    pub waited_ms: u64,
    /// Store transactions that attempted the acquisition.
    pub attempts: u64,
    /// Cheap change checks between attempts.
    pub poll_ticks: u64,
    pub queued: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_at_enqueue: Option<u32>,
    pub times_skipped: u64,
    pub reaped_dead_waiters: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_queue: Option<HostResourceQueueReport>,
}
