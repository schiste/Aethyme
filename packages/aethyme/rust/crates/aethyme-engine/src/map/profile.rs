//! Building the graph.

use super::*;

impl RepositoryMap {
    /// Assemble a [`RepositoryBuildProfile`] for a fragments-sourced
    /// map. Per-plane counts are read straight off the finished map, and
    /// `cache_hits` / `cache_misses` are zero because the parse-store
    /// cache was deleted in 4.7.11.
    pub(super) fn derive_build_profile(
        &self,
        total_duration_ms: u128,
        stages: Vec<BuildStageProfile>,
    ) -> RepositoryBuildProfile {
        use crate::model::file::FileRole;
        RepositoryBuildProfile {
            total_duration_ms,
            stages,
            repo_files: self.snapshot.files.len(),
            source_files: self
                .files
                .iter()
                .filter(|file| matches!(file.role, FileRole::Source))
                .count(),
            doc_files: self
                .files
                .iter()
                .filter(|file| matches!(file.role, FileRole::Doc))
                .count(),
            config_files: self
                .files
                .iter()
                .filter(|file| matches!(file.role, FileRole::Config))
                .count(),
            areas: self.areas.len(),
            directories: self.directories.len(),
            classes: self.classes.len(),
            functions: self.functions.len(),
            docs: self.docs.len(),
            configs: self.configs.len(),
            graph_nodes: self.graph.nodes.len(),
            graph_edges: self.graph.edges.len(),
            graph_annotations: self.graph.annotations.len(),
            cache_hits: 0,
            cache_misses: 0,
        }
    }
}

/// Convert the producer crate's
/// [`RiskArea`](aethyme_producers::risks::RiskArea) into the engine
/// model's [`RiskArea`](crate::model::risk::RiskArea). The two enums are
/// verbatim mirrors — the producer's was copied from the model during
/// the Phase 4.7.6 port — so this is a total, variant-for-variant map;
/// the `UserDefined` payload is cloned across the type boundary.
pub(super) fn convert_risk_area(area: &aethyme_producers::risks::RiskArea) -> RiskArea {
    use aethyme_producers::risks::RiskArea as P;
    match area {
        P::Auth => RiskArea::Auth,
        P::Permissions => RiskArea::Permissions,
        P::Secrets => RiskArea::Secrets,
        P::Migrations => RiskArea::Migrations,
        P::Infra => RiskArea::Infra,
        P::Billing => RiskArea::Billing,
        P::SharedCore => RiskArea::SharedCore,
        P::Destructive => RiskArea::Destructive,
        P::UserDefined(s) => RiskArea::UserDefined(s.clone()),
    }
}

/// Convert the producer crate's
/// [`RiskLevel`](aethyme_producers::risks::RiskLevel) into the engine
/// model's. Total mirror map (Low/Medium/High); see [`convert_risk_area`].
pub(super) fn convert_risk_level(level: &aethyme_producers::risks::RiskLevel) -> RiskLevel {
    use aethyme_producers::risks::RiskLevel as P;
    match level {
        P::Low => RiskLevel::Low,
        P::Medium => RiskLevel::Medium,
        P::High => RiskLevel::High,
    }
}
