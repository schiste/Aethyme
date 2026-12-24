//! The redacted handoff of a finished session.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishGateCacheSource {
    Executed,
    CacheHit,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishGateRun {
    pub gate: String,
    pub status: GateStatus,
    pub tree_hash: String,
    /// Unix epoch milliseconds from the event ledger.
    pub recorded_at: i64,
    pub cache_source: FinishGateCacheSource,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishGraphIntegrity {
    pub status: crate::GraphIntegrityStatus,
    pub tree_hash: String,
    pub policy_digest: String,
    pub engine_version: Option<String>,
    pub changed_paths: Vec<String>,
    /// Unix epoch milliseconds from the event ledger.
    pub recorded_at: i64,
}

/// Redacted durable projection written to a `session.finished` event.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishHandoff {
    pub session_id: i64,
    pub status: FinishStatus,
    pub latest_queue_entry_id: Option<i64>,
    pub latest_queue_status: Option<MergeStatus>,
    pub delivery: FinishDelivery,
    pub pending_work: FinishPendingWork,
    #[serde(default)]
    pub representing_commit: Option<String>,
    pub leases_held: Vec<FinishLease>,
    pub last_gate: Option<FinishGateRun>,
    #[serde(default)]
    pub last_graph_integrity: Option<FinishGraphIntegrity>,
    pub cleanup_safe: bool,
    #[serde(default)]
    pub cleanup: FinishCleanupHandoff,
    pub recommended_next_action: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishCleanupHandoff {
    pub requested: bool,
    pub kept: bool,
    pub attempted: bool,
    pub completed: bool,
    pub reclaimed_bytes: u64,
    pub worktree_removed: bool,
    pub branch_removed: bool,
    pub recovery_action: Option<String>,
}

impl From<&FinishReport> for FinishHandoff {
    fn from(report: &FinishReport) -> Self {
        Self {
            session_id: report.session_id,
            status: report.status,
            latest_queue_entry_id: report.latest_queue_entry_id,
            latest_queue_status: report.latest_queue_status,
            delivery: report.delivery.clone(),
            pending_work: report.pending_work.clone(),
            representing_commit: report
                .representation
                .as_ref()
                .and_then(|record| record.representing_commit.clone()),
            leases_held: report.leases_held.clone(),
            last_gate: report.last_gate.clone(),
            last_graph_integrity: report.last_graph_integrity.clone(),
            cleanup_safe: report.cleanup_safe,
            cleanup: FinishCleanupHandoff {
                requested: report.cleanup.requested,
                kept: report.cleanup.kept,
                attempted: report.cleanup.attempted,
                completed: report.cleanup.completed,
                reclaimed_bytes: report.cleanup.reclaimed_bytes,
                worktree_removed: report.cleanup.worktree_removed,
                branch_removed: report.cleanup.branch_removed,
                recovery_action: report.cleanup.recovery_action.clone(),
            },
            recommended_next_action: report.recommended_next_action.clone(),
        }
    }
}

/// Latest persisted handoff plus its append-only event provenance.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionHandoffReport {
    pub event_id: i64,
    /// Unix epoch milliseconds from the event ledger.
    pub recorded_at: i64,
    #[serde(flatten)]
    pub handoff: FinishHandoff,
}
