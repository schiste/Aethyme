//! Placement across roots and candidates.

use super::*;

#[cfg(test)]
pub(super) fn plan_slot_placement_for_roots(
    main_root: &Path,
    namespace: &str,
    worktree_root: Option<&Path>,
    host_state_root: Option<&Path>,
    temp_root: &Path,
    repository_key: &str,
) -> SlotPlacement {
    let mut roots = Vec::new();
    if let Some(root) = worktree_root {
        roots.push((
            root.to_path_buf(),
            crate::WorktreeRootSource::RepositoryConfig,
        ));
    }
    if let Some(root) = host_state_root {
        roots.push((root.to_path_buf(), crate::WorktreeRootSource::HostState));
    }
    plan_slot_placement_for_worktree_candidates(
        main_root,
        namespace,
        &roots,
        temp_root,
        repository_key,
        false,
    )
}

pub(super) fn plan_slot_placement_for_worktree_candidates(
    main_root: &Path,
    namespace: &str,
    worktree_roots: &[(PathBuf, crate::WorktreeRootSource)],
    temp_root: &Path,
    repository_key: &str,
    strict_override: bool,
) -> SlotPlacement {
    plan_slot_placement_for_worktree_candidates_with(
        main_root,
        namespace,
        worktree_roots,
        temp_root,
        repository_key,
        strict_override,
        removable_volume_unavailable_reason,
        |directory| slot_headroom_refusal(main_root, directory),
    )
}
