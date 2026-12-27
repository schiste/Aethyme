//! Repair and semantic gate advice types.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairSource {
    LatestSubmitConflict,
    PromotedConflict,
    None,
}

impl RepairSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LatestSubmitConflict => "latest submit conflict",
            Self::PromotedConflict => "promoted conflict",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairAction {
    Rebased,
    None,
}

impl RepairAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rebased => "rebased",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RepairGateSelection {
    pub gate: String,
    pub triggered_by: Option<String>,
}

/// Advisory semantic gate-selection report. Path-triggered gate
/// selection remains the only enforced broker behavior; this report is
/// a read surface for graph/caller-edge hints once that provider is
/// proven.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SemanticGateAdvice {
    pub session_id: i64,
    pub mode: String,
    pub enforced: bool,
    pub changed_files: Vec<String>,
    pub path_selected_gates: Vec<SemanticGateSelection>,
    pub semantic_suggested_gates: Vec<SemanticGateSelection>,
    pub semantic: SemanticGateSource,
    pub next_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SemanticGateSelection {
    pub gate: String,
    pub triggered_by: Option<String>,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chain: Option<SemanticGateSuggestionChain>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SemanticGateSuggestionChain {
    pub changed_file: String,
    pub caller_file: String,
    pub suggested_gate: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SemanticGateSource {
    pub provider: String,
    pub mode: GraphImpactMode,
    pub status: GraphImpactStatus,
    pub reason: String,
    pub graph_store_path: String,
    pub graph_fragments_path: String,
    pub impacted_paths: Vec<String>,
    pub chains: Vec<crate::GraphImpactChain>,
    pub result_limit: usize,
    pub frontier_max_depth: usize,
    pub frontier_max_nodes: usize,
    pub frontier_visited_nodes: usize,
    pub truncated: bool,
}

/// Backwards-compatible name for the status nested in semantic gate reports.
pub type SemanticGateSourceStatus = GraphImpactStatus;
