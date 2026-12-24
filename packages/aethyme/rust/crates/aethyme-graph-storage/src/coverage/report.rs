//! The repository-level coverage record and the rules it must satisfy.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    CoverageArtifactError, CoverageBucket, CoverageBytes, CoverageFiles, ExclusionReason,
    GRAPH_COVERAGE_SCHEMA_VERSION, GraphUseEvidence,
};

/// Content-free graph coverage recorded at index time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphCoverage {
    pub schema_version: u32,
    pub available: bool,
    pub source_revision: Option<String>,
    pub indexed_revision: Option<String>,
    #[serde(default)]
    pub source_tree_sha256: Option<String>,
    #[serde(default)]
    pub indexed_tree_sha256: Option<String>,
    pub engine_version: String,
    /// `complete` means no known indexing gap. `partial` remains safe to
    /// inspect, but callers must honor `safe_to_use == false`.
    pub coverage_mode: String,
    /// Negative contract: this is false whenever a known gap exists or the
    /// artifact is not bound to an exact source revision.
    pub safe_to_use: bool,
    /// Stable, path-free condition codes.  Counts live in the typed maps
    /// below; order is canonical and deterministic.
    pub gaps: Vec<String>,
    pub files: CoverageFiles,
    pub bytes: CoverageBytes,
    pub by_language: BTreeMap<String, CoverageBucket>,
    /// None means the producer did not measure use evidence. Some(empty)
    /// means a current producer observed no languages. Zero is not unknown.
    #[serde(default)]
    pub use_evidence_by_language: Option<BTreeMap<String, GraphUseEvidence>>,
    pub by_parser: BTreeMap<String, CoverageBucket>,
    pub exclusion_reasons: BTreeMap<ExclusionReason, u64>,
    pub node_counts_by_kind: BTreeMap<String, u64>,
    pub node_counts_by_category: BTreeMap<String, u64>,
    pub edge_counts_by_kind: BTreeMap<String, u64>,
    pub edge_counts_by_category: BTreeMap<String, u64>,
    pub unit_count: u64,
}

impl GraphCoverage {
    pub fn unavailable(engine_version: impl Into<String>) -> Self {
        Self {
            schema_version: GRAPH_COVERAGE_SCHEMA_VERSION,
            available: false,
            source_revision: None,
            indexed_revision: None,
            source_tree_sha256: None,
            indexed_tree_sha256: None,
            engine_version: engine_version.into(),
            coverage_mode: "unavailable".into(),
            safe_to_use: false,
            gaps: vec!["coverage_artifact_missing".into()],
            files: CoverageFiles::default(),
            bytes: CoverageBytes::default(),
            by_language: BTreeMap::new(),
            use_evidence_by_language: None,
            by_parser: BTreeMap::new(),
            exclusion_reasons: BTreeMap::new(),
            node_counts_by_kind: BTreeMap::new(),
            node_counts_by_category: BTreeMap::new(),
            edge_counts_by_kind: BTreeMap::new(),
            edge_counts_by_category: BTreeMap::new(),
            unit_count: 0,
        }
    }

    pub fn unavailable_with_gap(engine_version: impl Into<String>, gap: impl Into<String>) -> Self {
        let mut coverage = Self::unavailable(engine_version);
        coverage.gaps = vec![gap.into()];
        coverage
    }

    pub fn validate(&self) -> Result<(), CoverageArtifactError> {
        if self.schema_version != GRAPH_COVERAGE_SCHEMA_VERSION {
            return Err(CoverageArtifactError::UnsupportedSchema {
                found: self.schema_version,
            });
        }
        if self.available
            && (self.source_revision.as_deref().is_none()
                || self.indexed_revision.as_deref().is_none())
        {
            return Err(CoverageArtifactError::Invalid(
                "available coverage must carry source_revision and indexed_revision".into(),
            ));
        }
        if !self.available && self.safe_to_use {
            return Err(CoverageArtifactError::Invalid(
                "unavailable coverage cannot be safe to use".into(),
            ));
        }
        if self.safe_to_use
            && (self.source_revision != self.indexed_revision
                || self.source_tree_sha256.is_none()
                || self.indexed_tree_sha256.is_none()
                || self.source_tree_sha256 != self.indexed_tree_sha256
                || !self.gaps.is_empty())
        {
            return Err(CoverageArtifactError::Invalid(
                "safe coverage must have matching revisions and no gaps".into(),
            ));
        }
        Ok(())
    }
}
