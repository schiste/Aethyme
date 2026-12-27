//! Planning where a verification slot lives.

use super::*;

/// Where a slot was placed, and what it had to settle for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotPlacement {
    pub(crate) directory: PathBuf,
    /// True when nothing outside the repository could be written.
    pub(crate) inside_repository: bool,
    /// The location that was wanted, when it is not the one in use.
    pub(crate) preferred: Option<PathBuf>,
    /// Why each location outside the repository was rejected, in order.
    pub(crate) refusals: Vec<String>,
    /// Explicit environment/library roots are strict. If their storage is not
    /// safe, acquisition must fail rather than silently switching volumes.
    pub(crate) blocking_refusal: Option<String>,
}

/// Choose the directory this repository's slot will occupy.
pub(crate) fn plan_slot_placement(main_root: &Path, namespace: &str) -> SlotPlacement {
    let root_plan = default_worktree_root_plan(main_root);
    plan_slot_placement_with_worktree_root_plan(main_root, namespace, &root_plan)
}

/// Build the default worktree-root choice when no broker instance has an
/// accepted library override to supply.
pub(crate) fn default_worktree_root_plan(main_root: &Path) -> crate::WorktreeRootPlan {
    let repository = GitRepo::discover(main_root).ok();
    let git_common_dir = repository
        .as_ref()
        .and_then(|repository| repository.git_common_dir().ok());
    crate::broker::lifecycle::plan_worktree_root_for(main_root, git_common_dir.as_deref(), None)
}

/// Place a verification slot using the exact root order accepted by its
/// broker. In particular, library and environment overrides remain strict.
pub(crate) fn plan_slot_placement_with_worktree_root_plan(
    main_root: &Path,
    namespace: &str,
    root_plan: &crate::WorktreeRootPlan,
) -> SlotPlacement {
    if let Some(reason) = root_plan
        .storage_context_refusal
        .clone()
        .or_else(|| root_plan_repository_refusal(main_root, root_plan))
    {
        return refused_slot_placement(main_root, namespace, reason);
    }
    let key = root_plan.repository_key.clone();
    let candidates = crate::broker::lifecycle::worktree_root_candidates_for(root_plan);
    let strict = matches!(
        root_plan.preferred_source,
        Some(
            crate::WorktreeRootSource::EnvironmentOverride
                | crate::WorktreeRootSource::LibraryOverride
        )
    );
    plan_slot_placement_for_worktree_candidates(
        main_root,
        namespace,
        &candidates,
        &std::env::temp_dir(),
        &key,
        strict,
    )
}

/// Choose a verification root using the expected exact-tree copy size as part
/// of candidate admission. This preserves non-strict fallback to a later
/// volume when an earlier candidate has the ordinary gate reserve but not
/// enough room for this particular snapshot.
pub(crate) fn plan_graph_snapshot_slot_placement_with_worktree_root_plan(
    main_root: &Path,
    namespace: &str,
    root_plan: &crate::WorktreeRootPlan,
    projected_bytes: u64,
    projected_inodes: u64,
) -> SlotPlacement {
    if let Some(reason) = root_plan
        .storage_context_refusal
        .clone()
        .or_else(|| root_plan_repository_refusal(main_root, root_plan))
    {
        return refused_slot_placement(main_root, namespace, reason);
    }
    let key = root_plan.repository_key.clone();
    let candidates = crate::broker::lifecycle::worktree_root_candidates_for(root_plan);
    let strict = matches!(
        root_plan.preferred_source,
        Some(
            crate::WorktreeRootSource::EnvironmentOverride
                | crate::WorktreeRootSource::LibraryOverride
        )
    );
    plan_slot_placement_for_worktree_candidates_with(
        main_root,
        namespace,
        &candidates,
        &std::env::temp_dir(),
        &key,
        strict,
        removable_volume_unavailable_reason,
        |directory| {
            graph_snapshot_capacity_refusal(main_root, directory, projected_bytes, projected_inodes)
        },
    )
}
