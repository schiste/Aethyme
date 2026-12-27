//! Refusing a repository's root plan.

use super::*;

pub(super) fn root_plan_repository_refusal(
    main_root: &Path,
    root_plan: &crate::WorktreeRootPlan,
) -> Option<String> {
    let actual_repo = match GitRepo::discover(main_root) {
        Ok(repo) => repo,
        Err(error) => {
            return Some(format!(
                "cannot verify verification-slot repository identity for {}: {error}",
                main_root.display()
            ));
        }
    };
    let actual_main_root = match actual_repo.main_root() {
        Ok(root) => root,
        Err(error) => {
            return Some(format!(
                "cannot resolve verification-slot main repository root: {error}"
            ));
        }
    };
    let actual_main_root = match std::fs::canonicalize(actual_main_root) {
        Ok(root) => root,
        Err(error) => {
            return Some(format!(
                "cannot canonicalize verification-slot main repository root: {error}"
            ));
        }
    };
    let planned_main_root = match std::fs::canonicalize(&root_plan.repository_root) {
        Ok(root) => root,
        Err(error) => {
            return Some(format!(
                "cannot canonicalize planned verification-slot repository root {}: {error}",
                root_plan.repository_root.display()
            ));
        }
    };
    if planned_main_root != actual_main_root {
        return Some(format!(
            "verification-slot root plan belongs to a different repository: {}",
            root_plan.repository_root.display()
        ));
    }
    let actual_common_dir = match actual_repo.git_common_dir() {
        Ok(path) => path,
        Err(error) => {
            return Some(format!(
                "cannot verify verification-slot Git common directory: {error}"
            ));
        }
    };
    let expected_key =
        crate::host_state::repository_key(&root_plan.repository_root, Some(&actual_common_dir));
    if expected_key != root_plan.repository_key {
        return Some(
            "verification-slot root plan belongs to a different Git common directory".into(),
        );
    }
    None
}

pub(super) fn refused_slot_placement(
    main_root: &Path,
    namespace: &str,
    reason: String,
) -> SlotPlacement {
    SlotPlacement {
        directory: main_root.join(".aethyme/run").join(namespace),
        inside_repository: true,
        preferred: None,
        refusals: vec![reason.clone()],
        blocking_refusal: Some(reason),
    }
}

/// [`plan_slot_placement`] with host and temporary roots supplied for tests.
#[cfg(test)]
pub(super) fn plan_slot_placement_in(
    main_root: &Path,
    namespace: &str,
    host_state: Option<&Path>,
    temp_root: &Path,
) -> SlotPlacement {
    let key = crate::host_state::repository_key(
        main_root,
        GitRepo::discover(main_root)
            .ok()
            .and_then(|repo| repo.git_common_dir().ok())
            .as_deref(),
    );
    let host_state_root = host_state.map(|base| base.join(&key));
    let mut roots = Vec::new();
    if let Some(root) = host_state_root {
        roots.push((root, crate::WorktreeRootSource::HostState));
    }
    plan_slot_placement_for_worktree_candidates(
        main_root, namespace, &roots, temp_root, &key, false,
    )
}
