//! Payloads of the retained composition source.

use super::*;

#[derive(Debug, Clone)]
pub(crate) struct CompositionSource {
    pub(crate) record: resolution::RecordRef,
    pub(crate) request: CompositionRequest,
    pub(crate) composition: Composition,
    pub(crate) requirements: Vec<RequirementRef>,
}

#[derive(Debug)]
pub(crate) struct ComposedWave {
    pub(crate) wave: Wave,
    pub(crate) source: Option<CompositionSource>,
}

// These DTOs are the durable, strict representation of the source passed to
// request_resolution. Keeping every request and candidate field here lets a
// restarted controller resume from the original composition without running
// the composer again or deriving a replacement from the workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CompositionSourcePayload {
    #[serde(rename = "schema")]
    pub(super) schema_name: String,
    pub(super) version: u32,
    pub(super) wave: String,
    pub(super) revision: String,
    pub(super) profile: String,
    pub(super) request: CompositionRequestPayload,
    pub(super) composition: CompositionPayload,
    pub(super) requirements: Vec<RequirementPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompositionRequestPayload {
    pub(crate) baseline: String,
    pub(crate) accepted: Vec<String>,
    pub(crate) catalog: Vec<ContributionPayload>,
    pub(crate) deliveries: Vec<String>,
    pub(crate) budget: CompositionBudgetPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContributionPayload {
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lineage: Option<String>,
    pub(crate) requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) atomic_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revision_of: Option<String>,
    pub(crate) derived_from: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompositionBudgetPayload {
    pub(crate) max_contributions: usize,
    pub(crate) max_paths: usize,
    pub(crate) max_bytes: String,
    pub(crate) max_merges: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CompositionPayload {
    pub(super) outcome: String,
    pub(super) candidate: CandidatePayload,
    pub(super) recipe: RecordRefPayload,
    pub(super) order: Vec<String>,
    pub(super) usage: BudgetUsagePayload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CandidatePayload {
    pub(super) subject: String,
    pub(super) tree: String,
    pub(super) commit: String,
    pub(super) baseline: String,
    pub(super) baseline_source: String,
    pub(super) inputs: Vec<CandidateInputPayload>,
    pub(super) producer_kind: String,
    pub(super) producer_profile: String,
    pub(super) mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CandidateInputPayload {
    pub(super) base: String,
    pub(super) result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) base_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) result_snapshot: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordRefPayload {
    pub(super) id: String,
    pub(super) object: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BudgetUsagePayload {
    pub(crate) contributions: usize,
    pub(crate) paths: usize,
    pub(crate) bytes: String,
    pub(crate) merges: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RequirementPayload {
    pub(crate) id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
}
