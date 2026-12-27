//! Advisory, exposure and delivery-metric rows.

use super::*;

/// One bounded, structured fact supporting a non-blocking advisory.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AdvisoryEvidence {
    pub kind: String,
    pub summary: String,
}

/// Immutable input used by broker subsystems to persist an advisory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAdvisory {
    /// Stable idempotency key chosen by the advisory producer.
    pub identity: String,
    pub audience: AdvisoryAudience,
    pub producer: AdvisoryProducer,
    pub session_id: Option<i64>,
    pub severity: AdvisorySeverity,
    pub queue_entry_id: Option<i64>,
    pub integration_sha: Option<String>,
    pub paths: Vec<String>,
    pub evidence: Vec<AdvisoryEvidence>,
}

/// Authoritative durable advisory row. Acknowledgement never deletes history.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Advisory {
    pub id: i64,
    pub identity: String,
    pub audience: AdvisoryAudience,
    pub producer: AdvisoryProducer,
    pub session_id: Option<i64>,
    pub severity: AdvisorySeverity,
    pub queue_entry_id: Option<i64>,
    pub integration_sha: Option<String>,
    pub paths: Vec<String>,
    pub evidence: Vec<AdvisoryEvidence>,
    pub created_at: i64,
    pub resolution_state: AdvisoryResolutionState,
    pub acknowledged_at: Option<i64>,
    pub suppressed_at: Option<i64>,
    pub resolved_at: Option<i64>,
    pub resolution_evidence: Option<String>,
}

/// Exact promoted paths that remain exposed until publication is proven.
///
/// Ownership follows the queue entry rather than a live session, so closing
/// or rebasing a worktree cannot erase unpublished integration state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EntryPathExposure {
    pub id: i64,
    pub queue_entry_id: i64,
    pub promotion_sha: String,
    pub paths: Vec<String>,
    pub created_at: i64,
    pub state: EntryExposureState,
    pub resolved_at: Option<i64>,
    pub resolution_kind: Option<EntryExposureResolutionKind>,
    pub resolution_sha: Option<String>,
    pub resolution_evidence: Option<String>,
}

/// Stable JSON envelope for `advisories list`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AdvisoryList {
    pub advisories: Vec<Advisory>,
    pub outstanding_count: usize,
    pub includes_acknowledged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AdvisoryDeliveryMetric {
    pub advisory_id: i64,
    pub session_id: Option<i64>,
    pub surface: AdvisoryDeliverySurface,
    pub first_shown_at: i64,
    pub last_shown_at: i64,
    pub show_count: u64,
    pub acted_at: Option<i64>,
    pub action: Option<AdvisoryAction>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct AdvisoryDeliverySummary {
    pub shown_advisories: usize,
    pub surface_rows: usize,
    pub total_shows: u64,
    pub actioned_advisories: usize,
}
