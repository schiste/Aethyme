//! What blocks or releases part of a plan.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcBlocker {
    pub kind: String,
    pub id: Option<i64>,
    pub reason: String,
}

/// A closed session's accepted queue checkpoint that still has a GC pin.
///
/// Releasing this record changes only broker metadata. The accepted session
/// head, integration commit, and tree remain available for cleanup provenance,
/// and no committed worktree or branch is touched.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcCheckpointPinRelease {
    pub session_id: i64,
    pub queue_entry_id: i64,
    pub recorded_at: i64,
    pub estimated_bytes: u64,
    pub reason: String,
}

/// An outstanding publication exposure past its stated retention age. The
/// plan names the exact row; only an explicit `gc apply` may expire it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcPublicationExposureExpiry {
    pub exposure_id: i64,
    pub queue_entry_id: i64,
    pub created_at: i64,
    pub age_days: u32,
    pub reason: String,
}
