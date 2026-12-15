//! Project a parsed patch onto the base revision's graph units and build the
//! additive `changed_symbols` report fields.

use std::path::Path;

use aethyme_graph_storage::{GraphCoverage, GraphUnit, read_units};

use super::patch::ParsedPatch;
use super::symbols::units_touching;
use super::symbols_status::{Completeness, status_and_explanation};
use crate::phase_telemetry;

/// Whether `changed_symbols` can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphImpactChangedSymbolsStatus {
    /// Units for the revision were read and every patch file was mapped.
    Ok,
    /// Units were read, but some files had no units, the list was bounded, or
    /// graph coverage is not `safe_to_use`.
    Partial,
    /// No patch, or no fresh units for this revision: the list is empty and
    /// proves nothing.
    Unavailable,
}

/// A symbol whose base-revision source lines the patch touches.
/// `base_content_digest` is the BLAKE3 hex digest recorded in the units of
/// the revision passed as `--revision` (the base the patch applies to), not
/// of the patched content. A stored proof about this `node_ref` whose recorded
/// digest equals this value was made against the unpatched symbol that the
/// patch now touches, so it is stale.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GraphImpactChangedSymbol {
    pub node_ref: String,
    pub path: String,
    pub symbol_identity: Option<String>,
    pub kind: String,
    pub start_line: u32,
    pub end_line: u32,
    pub base_content_digest: String,
}

pub(super) struct ChangedSymbols {
    pub symbols: Vec<GraphImpactChangedSymbol>,
    pub status: GraphImpactChangedSymbolsStatus,
    pub truncated: bool,
    pub explanation: String,
    pub unmapped_hunks: usize,
}

impl ChangedSymbols {
    pub(super) fn unavailable(explanation: impl Into<String>) -> Self {
        Self {
            symbols: Vec::new(),
            status: GraphImpactChangedSymbolsStatus::Unavailable,
            truncated: false,
            explanation: explanation.into(),
            unmapped_hunks: 0,
        }
    }
}

fn load_units(
    repo_root: &Path,
    resolved_revision: &str,
    coverage: &GraphCoverage,
) -> Result<Vec<GraphUnit>, String> {
    if !coverage.available
        || coverage.source_revision.as_deref() != Some(resolved_revision)
        || coverage.indexed_revision.as_deref() != Some(resolved_revision)
    {
        return Err(format!(
            "graph units are not bound to revision {resolved_revision}"
        ));
    }
    let units = read_units(repo_root).map_err(|error| format!("units unreadable: {error}"))?;
    if coverage.unit_count != units.len() as u64 {
        return Err("units artifact does not match coverage unit_count (stale)".into());
    }
    Ok(units)
}

/// Map `patch` onto the units recorded for `resolved_revision`. Never fails:
/// every problem degrades to `unavailable` with an explanation.
pub(super) fn changed_symbols(
    repo_root: &Path,
    resolved_revision: &str,
    coverage: &GraphCoverage,
    patch: Option<&ParsedPatch>,
    max_results: usize,
) -> ChangedSymbols {
    let Some(patch) = patch else {
        return ChangedSymbols::unavailable("no unified patch supplied; only paths were given");
    };
    let _span = phase_telemetry::span("graph_impact_symbol_map");
    let units = match load_units(repo_root, resolved_revision, coverage) {
        Ok(units) => units,
        Err(reason) => return ChangedSymbols::unavailable(reason),
    };
    let mut symbols = Vec::new();
    let mut unmapped = 0usize;
    let mut unmapped_hunks = 0usize;
    for file in &patch.files {
        let Some(base_path) = file.base_path.as_deref() else {
            continue;
        };
        let file_units: Vec<&GraphUnit> =
            units.iter().filter(|unit| unit.path == base_path).collect();
        let touched = if file.whole_file {
            file_units
        } else {
            let found = units_touching(&file_units, &file.old_ranges);
            unmapped_hunks += found.unmapped_hunks;
            found.units
        };
        if touched.is_empty()
            && (file.whole_file || !file.old_ranges.is_empty())
            && !units.iter().any(|unit| unit.path == base_path)
        {
            unmapped += 1;
        }
        symbols.extend(touched.into_iter().map(|unit| GraphImpactChangedSymbol {
            node_ref: unit.graph_node_ref.clone(),
            path: file.path.clone(),
            symbol_identity: unit.symbol_identity.clone(),
            kind: unit.kind.clone(),
            start_line: unit.start.line,
            end_line: unit.end.line,
            base_content_digest: unit.content_digest.clone(),
        }));
    }
    symbols.sort_by(|a, b| {
        (&a.path, a.start_line, a.end_line, &a.node_ref).cmp(&(
            &b.path,
            b.start_line,
            b.end_line,
            &b.node_ref,
        ))
    });
    symbols.dedup();
    let truncated = symbols.len() > max_results;
    symbols.truncate(max_results);
    phase_telemetry::attach(
        "graph_impact_changed_symbols",
        serde_json::json!({
            "hunks": patch.hunks,
            "changed_symbols": symbols.len(),
            "unmapped_hunks": unmapped_hunks,
        }),
    );
    let (status, explanation) = status_and_explanation(&Completeness {
        truncated,
        max_results,
        unmapped_files: unmapped,
        unmapped_hunks,
        coverage,
    });
    ChangedSymbols {
        explanation,
        status,
        unmapped_hunks,
        truncated,
        symbols,
    }
}
