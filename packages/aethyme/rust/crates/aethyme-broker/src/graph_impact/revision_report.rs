//! The impact report of one revision.

use super::*;

/// Evaluate a bounded graph provider against an exact repository revision and
/// diff. The graph is advisory: only an exact, covered, untruncated result is
/// `complete`. Revision-bound partial results carry advisory paths, but cannot
/// authorize reducing mandatory checks. Stale/unavailable results withhold paths.
pub fn revision_bound_impact_report(
    repo_root: &Path,
    requested_revision: &str,
    resolved_revision: &str,
    changed_files: &[String],
    mode: GraphImpactMode,
    budget: usize,
    provider: &dyn GraphImpactProvider,
) -> Result<GraphImpactReport, GraphImpactContractError> {
    revision_bound_impact_report_for_patch(
        repo_root,
        requested_revision,
        resolved_revision,
        changed_files,
        None,
        mode,
        budget,
        provider,
    )
}
