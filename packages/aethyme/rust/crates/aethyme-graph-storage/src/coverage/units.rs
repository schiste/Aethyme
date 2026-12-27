//! Code-unit rows: their shape, canonical order and decoding.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{CoverageArtifactError, GRAPH_UNITS_RELPATH, UnitCoverageStatus};

/// A byte location is line-based for compatibility with the graph schema and
/// offset-based for exact slicing/digesting.  Offsets are UTF-8 byte offsets
/// and `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct UnitPosition {
    pub line: u32,
    pub byte_offset: u64,
}

/// One bounded code-unit record.  Anonymous units use a deterministic
/// positional `symbol_identity` synthesized by the indexer.  The digest
/// covers the UTF-8 bytes of the inclusive line range represented by the
/// graph node; leading decorators, doc comments, and trailing comments are
/// included only when that node's source range includes their lines.
#[derive(Debug, Clone, PartialEq, Eq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct GraphUnit {
    pub path: String,
    pub symbol_identity: Option<String>,
    pub kind: String,
    pub language: String,
    pub parser: Option<String>,
    pub start: UnitPosition,
    pub end: UnitPosition,
    pub content_digest: String,
    pub graph_node_ref: String,
    pub coverage_status: UnitCoverageStatus,
}

pub fn sort_units(units: &mut [GraphUnit]) {
    units.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then(left.start.byte_offset.cmp(&right.start.byte_offset))
            .then(left.end.byte_offset.cmp(&right.end.byte_offset))
            .then(left.kind.cmp(&right.kind))
            .then(left.symbol_identity.cmp(&right.symbol_identity))
            .then(left.language.cmp(&right.language))
            .then(left.parser.cmp(&right.parser))
            .then(left.content_digest.cmp(&right.content_digest))
            .then(left.graph_node_ref.cmp(&right.graph_node_ref))
            .then(left.coverage_status.cmp(&right.coverage_status))
    });
}

pub fn read_units(repo_root: &Path) -> Result<Vec<GraphUnit>, CoverageArtifactError> {
    let path = repo_root.join(GRAPH_UNITS_RELPATH);
    let bytes = std::fs::read(&path).map_err(|source| CoverageArtifactError::Io {
        path: path.clone(),
        source,
    })?;
    decode_units(&bytes)
}

pub fn decode_units(bytes: &[u8]) -> Result<Vec<GraphUnit>, CoverageArtifactError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| CoverageArtifactError::Decode(error.to_string()))?;
    let mut units = Vec::new();
    for (line, record) in text.lines().enumerate() {
        if record.trim().is_empty() {
            continue;
        }
        let unit = serde_json::from_str(record).map_err(|error| CoverageArtifactError::Unit {
            line: line + 1,
            message: error.to_string(),
        })?;
        units.push(unit);
    }
    sort_units(&mut units);
    Ok(units)
}
