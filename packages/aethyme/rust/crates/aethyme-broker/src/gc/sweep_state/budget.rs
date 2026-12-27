//! The sweep's time budget and where it applies.

use super::*;

/// Wall-clock budget for one sweep pass. A broker open gets the smaller of the
/// policy budget and [`INLINE_ARTIFACT_SWEEP_BUDGET_MS`], never scaled by disk
/// pressure: under pressure the scale used to turn every command into a
/// minute-long sweep. Explicit reclaim gets the policy budget, scaled.
pub(in super::super) fn artifact_sweep_budget_ms(
    policy_budget_ms: u64,
    scope: ArtifactSweepScope,
    urgency: crate::disk_headroom::SweepUrgency,
) -> u64 {
    match scope {
        ArtifactSweepScope::Inline => policy_budget_ms.min(INLINE_ARTIFACT_SWEEP_BUDGET_MS),
        ArtifactSweepScope::Drain
        | ArtifactSweepScope::FinishDrain
        | ArtifactSweepScope::AutomaticContinuation
        | ArtifactSweepScope::ClosedSession(_) => {
            policy_budget_ms.saturating_mul(urgency.budget_scale())
        }
    }
}

pub(in super::super) fn artifact_sweep_headroom_threshold(configured_bytes: u64) -> u64 {
    configured_bytes.max(crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES)
}

pub(in super::super) fn artifact_sweep_budget_roots_for_scope(
    scope: ArtifactSweepScope,
    main_root: &Path,
    bounded_worktree_roots: &[PathBuf],
    session_worktree_roots: &[PathBuf],
    preparation_cache_roots: &[PathBuf],
    closed_session_worktree_root: Option<&Path>,
) -> BTreeSet<PathBuf> {
    let mut roots = BTreeSet::from([main_root.to_path_buf()]);
    match scope {
        ArtifactSweepScope::Inline
        | ArtifactSweepScope::Drain
        | ArtifactSweepScope::FinishDrain => {
            // Foreground scopes use the small, captured placement candidate
            // list. Do not enumerate every session just to choose a budget.
            roots.extend(bounded_worktree_roots.iter().cloned());
            roots.extend(preparation_cache_roots.iter().cloned());
        }
        ArtifactSweepScope::AutomaticContinuation => {
            // The detached worker has its own discovery budget and can sample
            // the precise roots recorded for all sessions.
            roots.extend(session_worktree_roots.iter().cloned());
            roots.extend(preparation_cache_roots.iter().cloned());
        }
        ArtifactSweepScope::ClosedSession(_) => {
            if let Some(root) = closed_session_worktree_root {
                roots.insert(root.to_path_buf());
            }
        }
    }
    roots
}

pub(in super::super) fn artifact_sweep_worktree_roots_from_plan(
    plan: &crate::WorktreeRootPlan,
) -> Vec<PathBuf> {
    let mut roots = crate::broker::lifecycle::worktree_root_candidates_for(plan)
        .into_iter()
        .map(|(path, _)| path)
        .collect::<Vec<_>>();
    // New placement avoids a configured root below its admission headroom,
    // but existing sessions may still be there and need reclamation. Include
    // that one root for sampling only after the earlier mount, presence and
    // repository-containment checks have passed.
    if plan.preferred_source == Some(crate::WorktreeRootSource::RepositoryConfig)
        && plan
            .preferred_unavailable_reason
            .as_deref()
            .is_some_and(|reason| reason.ends_with("(worktrees.min_free_bytes)"))
        && let Some(root) = &plan.preferred_root
    {
        roots.push(root.clone());
    }
    roots.sort();
    roots.dedup();
    roots
}
