//! Build the content-free coverage and code-unit projection while indexing.
//!
//! This module consumes the same walked files, parser results, fragments, and
//! source bytes as the normal index pass.  It never reparses a file and never
//! stores source text.  The resulting rows are suitable for a bounded,
//! revision-pinned downstream semantic pass.

use crate::context::IndexerContext;
use crate::filesystem::{FilesystemIndexResult, IndexedFile, SkipReason};
use crate::pipeline::BuiltFragment;
use crate::unit_digest::digest;
use aethyme_graph_schema::{EdgeKind, Node, NodeKind, NodeKindCategory, SourceRange};
use aethyme_graph_storage::{
    CoverageBytes, CoverageFileStatus, CoverageFiles, ExclusionReason, GraphCoverage, GraphUnit,
    GraphUseEvidence, UnitCoverageStatus, UnitPosition, sort_units,
};
use std::collections::BTreeMap;

mod assemble;
mod observe;
mod ranges;
mod units;

pub(crate) use assemble::assemble;
use observe::increment;
pub(crate) use observe::observe_file;
use observe::observe_file_counts;
use observe::use_evidence;
use ranges::line_count;
use ranges::range_offsets;
use ranges::skip_reason;
use units::is_code_unit_kind;
use units::unit_status;

#[derive(Debug, Clone)]
pub(crate) struct FileCoverageObservation {
    pub path: String,
    pub language: String,
    pub parser: Option<String>,
    pub status: CoverageFileStatus,
    pub byte_size: u64,
    pub source_bytes_read: u64,
    pub exclusion_reason: Option<ExclusionReason>,
    pub unlocated_units: u64,
    pub units: Vec<GraphUnit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexCoverage {
    pub report: GraphCoverage,
    pub units: Vec<GraphUnit>,
}
