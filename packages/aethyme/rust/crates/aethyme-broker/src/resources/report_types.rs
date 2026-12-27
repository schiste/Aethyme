//! Plans, explanations and reap reports.

use super::*;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceConflict {
    /// Stable automation code. Capacity-policy disagreement is distinct from
    /// ordinary contention because waiting cannot resolve configuration skew.
    pub code: String,
    pub resource_key: String,
    pub kind: String,
    pub requested: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owning_lease: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourcePlan {
    pub schema_version: u32,
    pub request_id: String,
    pub available: bool,
    pub proposed: Vec<HostResourceAllocation>,
    pub conflicts: Vec<HostResourceConflict>,
    /// Always true: only acquire reserves a resource.
    pub advisory: bool,
}

/// A read-only diagnosis of why a resource request is or is not runnable.
/// Unlike [`HostResourcePlan`], this joins every conflict to the lease and
/// holder information an operator needs to decide whether waiting or
/// generation-fenced reconciliation is appropriate.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceExplanation {
    pub schema_version: u32,
    pub request_id: String,
    pub request_digest: String,
    pub available: bool,
    pub proposed: Vec<HostResourceAllocation>,
    pub blockers: Vec<HostResourceBlocker>,
    pub wait: HostResourceWaitAdvice,
    /// Arrival-order standing of this request among live waiters. Additive;
    /// readers built before it must tolerate its presence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<HostResourceQueueReport>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceBlocker {
    pub conflict: HostResourceConflict,
    /// Full public lease records, never ownership tokens. There can be more
    /// than one holder for a capacity pool or a port range.
    pub leases: Vec<HostResourceLease>,
    pub holders: Vec<HostResourceHolder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_bindable: Option<bool>,
    pub recovery: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceHolder {
    pub lease_id: String,
    pub generation: u64,
    pub run_id: String,
    pub repository: String,
    pub worktree_fingerprint: String,
    pub state: HostLeaseState,
    pub holder_pid: Option<u32>,
    pub process_alive: Option<bool>,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct HostResourceWaitAdvice {
    pub waitable: bool,
    pub reason: String,
    pub action: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostResourceRunReport {
    pub schema_version: u32,
    pub request_id: String,
    pub lease_id: String,
    pub generation: u64,
    pub waited_ms: u128,
    pub child_exit_code: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_signal: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup_exit_code: Option<u8>,
    pub authority_lost: bool,
    pub final_lease_state: HostLeaseState,
}

/// Public, non-secret evidence from an independent dead-holder sweep.
///
/// Capacity is safe to reclaim once the owning process is provably gone. Named
/// allocations remain quarantined because they may still have residue that
/// requires an operator's cleanup review.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostResourceReapReport {
    pub schema_version: u32,
    pub dead_holders_seen: u32,
    pub reclaimed_capacity_units: u32,
    pub released_leases: u32,
    pub retained_quarantined_leases: u32,
    pub leases: Vec<HostResourceReapLease>,
}

/// Read-only projection of dead-holder capacity reconciliation. The entries
/// describe what a fresh reap could do, not a cleanup grant or completed work.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostResourceReapPreview {
    pub schema: &'static str,
    pub evaluated_at_ms: i64,
    pub would_reclaim_capacity_units: u32,
    /// `state` is the projected state after capacity reconciliation. Named
    /// allocations are retained; no process or container is signalled.
    pub candidates: Vec<HostResourceReapLease>,
    pub not_reaped: Vec<HostResourceNotReapedLease>,
}

/// The legacy reap counters plus diagnostics for candidate leases that were
/// kept because the holder's absence could not be proven.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostResourceReapReportWithDiagnostics {
    #[serde(flatten)]
    pub report: HostResourceReapReport,
    pub not_reaped: Vec<HostResourceNotReapedLease>,
}

/// A quarantined lease that the reaper safely left untouched.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostResourceNotReapedLease {
    pub lease_id: String,
    pub reason: HostResourceNotReapedReason,
}

/// Why a quarantined lease candidate was not reclaimed.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HostResourceNotReapedReason {
    /// The holder process could not be proven absent.
    NotProvenGone,
}

impl HostResourceNotReapedReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotProvenGone => "not_proven_gone",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostResourceReapLease {
    pub lease_id: String,
    pub generation: u64,
    pub holder_pid: u32,
    pub capacity_units: u32,
    pub state: HostLeaseState,
}

#[derive(Debug, thiserror::Error)]
pub enum HostResourceRunError {
    #[error(transparent)]
    Resource(#[from] HostResourceError),
    #[error("cannot prepare supervised command environment: {0}")]
    Environment(#[source] std::io::Error),
    #[error("cannot start supervised command {program:?}: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("cannot supervise process signals: {0}")]
    Signals(std::io::Error),
    #[error("cannot confirm supervised child exit: {detail}; lease {lease_id:?} {lease_state}")]
    TerminationUnconfirmed {
        lease_id: String,
        lease_state: String,
        detail: String,
    },
}
