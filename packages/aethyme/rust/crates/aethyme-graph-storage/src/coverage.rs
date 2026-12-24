//! Revision-bound coverage and code-unit artifacts.
//!
//! These files are deliberately separate from the binary graph fragments.
//! Coverage is an observational contract for downstream tools, while the
//! fragments remain the graph's authoritative payload.  Both artifacts are
//! content-free: code-unit rows carry locations and digests, never source
//! text, embeddings, or vector-store identifiers.

use serde::{Deserialize, Serialize};

mod artifacts;
mod error;
mod report;
mod units;
pub use artifacts::{read_coverage, write_coverage_artifacts};
pub use error::CoverageArtifactError;
pub use report::GraphCoverage;
pub use units::{GraphUnit, UnitPosition, decode_units, read_units, sort_units};

pub const GRAPH_COVERAGE_RELPATH: &str = ".aethyme/graph/coverage.json";
pub const GRAPH_UNITS_RELPATH: &str = ".aethyme/graph/units.ndjson";
pub const GRAPH_COVERAGE_SCHEMA_VERSION: u32 = 1;

/// The status of a discovered file as seen by the source indexer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageFileStatus {
    Parsed,
    Partial,
    Unsupported,
    NonCode,
}

/// The status attached to a code-unit row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitCoverageStatus {
    Parsed,
    Partial,
    Unsupported,
}

/// Closed vocabulary for file exclusion diagnostics.  `Other` is the
/// forward-compatible escape hatch; paths and parser diagnostics never enter
/// this map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionReason {
    UnrecognizedExtension,
    OverSizeLimit,
    ReadError,
    ParserUnavailable,
    ParseError,
    NodeConstructionError,
    SourceRangeUnavailable,
    Other,
}

/// Counts used both at the repository level and in language/parser buckets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageBucket {
    pub files: u64,
    pub bytes: u64,
    pub parsed: u64,
    pub partial: u64,
    pub unsupported: u64,
    pub non_code: u64,
    pub excluded: u64,
}

impl CoverageBucket {
    pub fn observe(&mut self, status: CoverageFileStatus, bytes: u64) {
        self.files += 1;
        self.bytes += bytes;
        match status {
            CoverageFileStatus::Parsed => self.parsed += 1,
            CoverageFileStatus::Partial => self.partial += 1,
            CoverageFileStatus::Unsupported => self.unsupported += 1,
            CoverageFileStatus::NonCode => self.non_code += 1,
        }
    }

    pub fn observe_excluded(&mut self, bytes: u64) {
        self.excluded += 1;
        self.bytes += bytes;
    }
}

/// Repository-wide file and byte counts.  `discovered` includes files the
/// walker rejected; `eligible` is the set that received a graph fragment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageFiles {
    pub discovered: u64,
    pub eligible: u64,
    pub parsed: u64,
    pub partial: u64,
    pub unsupported: u64,
    pub non_code: u64,
    pub excluded: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverageBytes {
    pub discovered: u64,
    pub eligible: u64,
    pub parsed: u64,
    pub partial: u64,
    pub unsupported: u64,
    pub non_code: u64,
    pub excluded: u64,
    /// Bytes actually handed to a parser or surface-flow scanner.
    pub source_read: u64,
}

/// Observed inputs for graph uses, attributed to a language at index time.
/// Counts describe emitted evidence, not completeness or gate authority.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphUseEvidence {
    pub files: u64,
    pub symbols: u64,
    pub imports: u64,
    pub calls: u64,
    pub tests: u64,
    pub documents: u64,
    pub unresolved_imports: u64,
    pub unresolved_calls: u64,
}
