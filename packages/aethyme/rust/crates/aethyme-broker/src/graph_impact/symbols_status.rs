//! Status and explanation for the `changed_symbols` report fields.

use aethyme_graph_storage::GraphCoverage;

use super::symbols_report::GraphImpactChangedSymbolsStatus;

/// Inputs that decide whether `changed_symbols` is complete.
pub(super) struct Completeness<'a> {
    pub truncated: bool,
    pub max_results: usize,
    pub unmapped_files: usize,
    pub unmapped_hunks: usize,
    pub coverage: &'a GraphCoverage,
}

/// `partial` when the list may be incomplete: truncated, files without units,
/// or coverage that is not `safe_to_use`. Hunks that overlap no unit keep the
/// status `ok` (no unit digest is affected) but are named in the explanation.
pub(super) fn status_and_explanation(
    input: &Completeness<'_>,
) -> (GraphImpactChangedSymbolsStatus, String) {
    let mut notes: Vec<String> = Vec::new();
    if input.unmapped_files > 0 {
        notes.push(format!(
            "{} changed file(s) have no graph units (unsupported, excluded, or non-code); \
             their symbols cannot be reported",
            input.unmapped_files
        ));
    }
    if input.truncated {
        notes.push(format!(
            "changed symbols truncated at {}",
            input.max_results
        ));
    }
    if !input.coverage.safe_to_use {
        notes.push(format!(
            "graph coverage is not safe_to_use (gaps: {}); symbols in uncovered files may be \
             missing",
            if input.coverage.gaps.is_empty() {
                "none listed".to_string()
            } else {
                input.coverage.gaps.join(", ")
            }
        ));
    }
    let partial = !notes.is_empty();
    if input.unmapped_hunks > 0 {
        notes.push(format!(
            "{} hunk(s) overlap no graph unit (for example top-level imports); they change no \
             reported symbol",
            input.unmapped_hunks
        ));
    }
    if notes.is_empty() {
        notes.push("changed symbols mapped from base-revision graph units".into());
    }
    let status = if partial {
        GraphImpactChangedSymbolsStatus::Partial
    } else {
        GraphImpactChangedSymbolsStatus::Ok
    };
    (status, notes.join("; "))
}
