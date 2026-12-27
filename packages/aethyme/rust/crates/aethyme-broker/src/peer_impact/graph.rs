//! Reading dependencies from the graph.

use super::*;

/// The revision the repository's graph is bound to, when it has a usable one.
pub(super) fn graph_revision(main_root: &Path) -> Option<String> {
    if !main_root.join(".aethyme/graph_store.redb").is_file() {
        return None;
    }
    let coverage = aethyme_graph_storage::read_coverage(main_root).ok()?;
    coverage
        .available
        .then_some(coverage.indexed_revision)
        .flatten()
}

/// Whether `files` read the same at `revision` and `base`, so what the graph
/// says about them at one holds at the other.
pub(super) fn unchanged_since(
    main: &GitRepo,
    revision: &str,
    base: &str,
    files: &[String],
) -> bool {
    revision == base
        || main
            .changed_between_paths(revision, base, files)
            .is_ok_and(|changed| changed.is_empty())
}

pub(super) fn direct_dependency(
    main_root: &Path,
    revision: &str,
    path: &str,
    session_id: i64,
    changed: &[String],
    deadline: Instant,
) -> Option<Finding> {
    for (mode, relationship) in [
        (GraphImpactMode::Calls, "calls"),
        (GraphImpactMode::Imports, "imports"),
    ] {
        for file in changed.iter().take(MAX_FILES_PER_SESSION) {
            if Instant::now() >= deadline {
                return None;
            }
            let report = revision_bound_impact_report(
                main_root,
                revision,
                revision,
                std::slice::from_ref(file),
                mode,
                GRAPH_IMPACT_DEFAULT_BUDGET,
                &GraphStoreImpactProvider,
            )
            .ok()?;
            if !matches!(
                report.status,
                GraphImpactContractStatus::Complete | GraphImpactContractStatus::Partial
            ) {
                return None;
            }
            if report.impact.direct.iter().any(|direct| direct == path) {
                return Some(Finding {
                    session_id,
                    changed_file: file.clone(),
                    path: path.to_string(),
                    relationship,
                    graph_revision: revision.to_string(),
                    confidence: report.confidence.as_str(),
                });
            }
        }
    }
    None
}
