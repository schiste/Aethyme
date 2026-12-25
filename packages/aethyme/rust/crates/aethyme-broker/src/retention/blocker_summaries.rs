//! Blockers summed by kind.

use super::*;

pub(super) fn is_zero(value: &u64) -> bool {
    *value == 0
}

pub(super) fn is_false(value: &bool) -> bool {
    !*value
}

/// An aggregate view of the protections in a GC plan.
///
/// The individual blocker list remains the authoritative explanation for each
/// row. This companion view makes retained disk pressure and ageing actionable
/// by grouping it by the rule that held it, with the largest group first.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcBlockerSummary {
    pub kind: String,
    pub count: usize,
    pub retained_bytes: u64,
    /// The row or session identifier of the oldest member, when the blocker
    /// kind has one. A null value means the kind only has path-level or
    /// otherwise unaddressable findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_recorded_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_age_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_policy_days: Option<u32>,
    #[serde(default)]
    pub age_exceeded: bool,
}

/// A byte-backed aggregation of the worktree blockers in a GC plan.
///
/// The individual blocker list remains the authoritative explanation for each
/// session. This companion view makes the retained disk pressure actionable by
/// grouping it by the rule that held it, with the largest group first.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcWorktreeBlockerSummary {
    pub kind: String,
    pub count: usize,
    pub retained_bytes: u64,
}
