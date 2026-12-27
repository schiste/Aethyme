//! Payloads of the retained conflict records.

use super::*;

/// Exact immutable records that make a conflict request eligible for local
/// synthesized resolution. `source` is the wave-linked wrapper, and `plan`
/// is the canonical full-order composition source it binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CurrentConflictRequestBinding {
    pub(crate) request: resolution::RecordRef,
    pub(crate) source: resolution::RecordRef,
    pub(crate) plan: resolution::RecordRef,
    pub(crate) plan_payload: ConflictPlanPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConflictPlanPayload {
    #[serde(rename = "schema")]
    pub(crate) schema_name: String,
    pub(crate) version: u32,
    pub(crate) wave: String,
    pub(crate) revision: String,
    pub(crate) profile: String,
    pub(crate) engine: ConflictEnginePayload,
    pub(crate) policy: WavePolicy,
    pub(crate) request: CompositionRequestPayload,
    pub(crate) selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) prior_completion: Option<String>,
    pub(crate) order: Vec<ConflictOrderPayload>,
    pub(crate) conflicts: Vec<ConflictPayload>,
    pub(crate) requirements: Vec<RequirementPayload>,
    pub(crate) usage: BudgetUsagePayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConflictEnginePayload {
    pub(crate) engine: String,
    pub(crate) version: String,
    pub(crate) diff: String,
    pub(crate) move_window: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConflictOrderPayload {
    pub(crate) id: String,
    pub(crate) lineage: String,
    pub(crate) base_commit: String,
    pub(crate) result_commit: String,
    pub(crate) base_snapshot: String,
    pub(crate) result_snapshot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConflictPayload {
    pub(crate) path: String,
    pub(crate) input: String,
    pub(crate) reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ConflictSourcePayload {
    #[serde(rename = "schema")]
    pub(super) schema_name: String,
    pub(super) version: u32,
    pub(super) wave: String,
    pub(super) revision: String,
    pub(super) request: RecordRefPayload,
    pub(super) plan: RecordRefPayload,
}

/// Recompose a settled middle-conflict result with the exact frozen suffix,
/// then atomically link the complete unverified candidate to its current wave.
/// This does not charge or settle a resolver attempt and does not run gates.
pub(super) struct CurrentBlockedWaveProjection {
    pub(super) body: Vec<u8>,
    pub(super) phase: String,
    pub(super) request_id: Option<String>,
    pub(super) request_object: Option<String>,
    pub(super) source_id: Option<String>,
    pub(super) source_object: Option<String>,
    pub(super) result_id: Option<String>,
    pub(super) result_object: Option<String>,
    pub(super) candidate_snapshot: Option<String>,
    pub(super) candidate_commit: Option<String>,
    pub(super) recipe_object: Option<String>,
}
