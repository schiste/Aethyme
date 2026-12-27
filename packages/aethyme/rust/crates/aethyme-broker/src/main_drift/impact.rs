//! What syncing would do.

use super::*;

/// A disjoint verdict is valid only for clean, exactly indexed revisions on
/// both sides. Missing files, graph coverage or relationships are not proof.
pub(crate) fn assess_sync_impact(
    repo: &GitRepo,
    worktree: &std::path::Path,
    drift: &mut DefaultBranchDrift,
) {
    use crate::graph_impact::{
        GRAPH_IMPACT_MAX_BUDGET, GraphImpactContractStatus, GraphImpactMode,
        GraphStoreImpactProvider, revision_bound_impact_report,
    };
    use std::collections::BTreeSet;
    if drift.behind == 0 || drift.would_conflict {
        return;
    }
    let Ok(local) = GitRepo::discover(worktree) else {
        return;
    };
    if local.resolve_ref("HEAD").as_deref() != Some(drift.head.as_str())
        || !matches!(local.changed_files(&drift.head), Ok(files) if files.is_empty())
    {
        return;
    }
    let Ok(base) = repo.merge_base(&drift.head, &drift.commit) else {
        return;
    };
    let (Ok(ours), Ok(theirs)) = (
        repo.changed_between_all_paths(&base, &drift.head),
        repo.changed_between_all_paths(&base, &drift.commit),
    ) else {
        return;
    };
    if ours.is_empty() || theirs.is_empty() {
        return;
    }
    let ours_set: BTreeSet<_> = ours.iter().cloned().collect();
    if theirs.iter().any(|p| ours_set.contains(p)) {
        drift.sync_impact = SyncImpact::Related;
        return;
    }
    // File parsing coverage alone does not establish relationship resolution.
    // Missing use evidence or unresolved edges cannot prove disjointness.
    for root in [local.root(), repo.root()] {
        let Ok(coverage) = aethyme_graph_storage::read_coverage(root) else {
            return;
        };
        let Some(evidence) = coverage.use_evidence_by_language else {
            return;
        };
        if evidence.is_empty()
            || coverage.by_language.iter().any(|(language, bucket)| {
                evidence
                    .get(language)
                    .is_none_or(|entry| entry.files != bucket.files)
            })
            || evidence
                .values()
                .any(|entry| entry.unresolved_calls > 0 || entry.unresolved_imports > 0)
        {
            return;
        }
    }
    let mut surfaces = [BTreeSet::new(), BTreeSet::new()];
    for (root, revision) in [
        (local.root(), drift.head.as_str()),
        (repo.root(), drift.commit.as_str()),
    ] {
        for (index, files) in [&ours, &theirs].into_iter().enumerate() {
            for mode in [
                GraphImpactMode::Calls,
                GraphImpactMode::Imports,
                GraphImpactMode::Documents,
            ] {
                let Ok(report) = revision_bound_impact_report(
                    root,
                    revision,
                    revision,
                    files,
                    mode,
                    GRAPH_IMPACT_MAX_BUDGET,
                    &GraphStoreImpactProvider,
                ) else {
                    return;
                };
                if report.status != GraphImpactContractStatus::Complete
                    || report.coverage.unsupported_files > 0
                    || report.coverage.excluded_files > 0
                    || report.risk_hints.global_config_surface
                    || report.risk_hints.workspace_surface
                {
                    return;
                }
                let impact = report.impact;
                surfaces[index].extend(files.iter().cloned());
                for paths in [
                    impact.direct,
                    impact.transitive,
                    impact.callers,
                    impact.importers,
                    impact.documents,
                    impact.tests,
                    impact.configs,
                    impact.manifests,
                ] {
                    surfaces[index].extend(paths);
                }
            }
        }
    }
    if !surfaces[0].is_disjoint(&surfaces[1]) {
        drift.sync_impact = SyncImpact::Related;
        return;
    }
    drift.sync_impact = SyncImpact::Disjoint;
    drift.suggested_command = None;
}
