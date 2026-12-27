//! Planning where session worktrees go.

use super::*;

/// The shared, read-only worktree-root choice used by both session placement
/// and disposable exact-tree verification. `repository_key` is already
/// appended to `preferred_root`; downstream storage must not add it again.
pub(crate) fn plan_worktree_root_for(
    main_root: &Path,
    git_common_dir: Option<&Path>,
    worktree_root_override: Option<&Path>,
) -> WorktreeRootPlan {
    let mut context = BrokerStorageContext::capture(BrokerOpenOptions::default());
    if let Some(root) = worktree_root_override {
        context.worktree_root_override = Some(root.to_path_buf());
        context.worktree_root_environment_override = None;
    }
    if let Some(reason) = context.repository_binding_refusal(main_root, git_common_dir) {
        return refused_worktree_root_plan(main_root, git_common_dir, reason);
    }
    plan_worktree_root_with_context(main_root, git_common_dir, &context)
}

fn refused_worktree_root_plan(
    main_root: &Path,
    git_common_dir: Option<&Path>,
    reason: String,
) -> WorktreeRootPlan {
    let repository_key = crate::host_state::repository_key(main_root, git_common_dir);
    WorktreeRootPlan {
        schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
        repository_root: main_root.to_path_buf(),
        repository_key,
        preferred_root: None,
        preferred_source: None,
        root_container: None,
        legacy_fallback_root: main_root.join(".aethyme/worktrees"),
        preferred_outside_repository: false,
        host_state_fallback_root: None,
        preferred_unavailable_reason: Some(reason.clone()),
        storage_context_refusal: Some(reason),
    }
}

/// Whether `configured` names `canonical`, either directly or through a
/// symlinked ancestor. `configured` itself may not exist yet, so its parent is
/// resolved when it cannot be.
pub(super) fn resolves_to(configured: &Path, canonical: &Path) -> bool {
    configured == canonical
        || configured
            .canonicalize()
            .is_ok_and(|resolved| resolved == canonical)
        || configured
            .parent()
            .zip(configured.file_name())
            .is_some_and(|(parent, name)| {
                parent
                    .canonicalize()
                    .is_ok_and(|parent| parent.join(name) == canonical)
            })
}

pub(crate) fn plan_worktree_root_with_context(
    main_root: &Path,
    git_common_dir: Option<&Path>,
    context: &BrokerStorageContext,
) -> WorktreeRootPlan {
    let repository_key = crate::host_state::repository_key(main_root, git_common_dir);
    if let Some(reason) = &context.capture_error {
        return WorktreeRootPlan {
            schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
            repository_root: main_root.to_path_buf(),
            repository_key,
            preferred_root: None,
            preferred_source: None,
            root_container: None,
            legacy_fallback_root: main_root.join(".aethyme/worktrees"),
            preferred_outside_repository: false,
            host_state_fallback_root: None,
            preferred_unavailable_reason: Some(format!(
                "captured broker storage context is invalid: {reason}"
            )),
            storage_context_refusal: Some(format!(
                "captured broker storage context is invalid: {reason}"
            )),
        };
    }
    let host_state_container = context
        .host_state_dir
        .clone()
        .filter(|_| {
            context.host_state_dir_is_explicit || !crate::host_state::path_is_ephemeral(main_root)
        })
        .map(|base| base.join("worktrees"));
    let mut preferred_unavailable_reason = None;
    let configured_root = match crate::worktree_location::WorktreeLocationConfig::load(main_root) {
        Ok(config) => config.and_then(|config| config.root.clone().map(|root| (root, config))),
        Err(error) => {
            preferred_unavailable_reason =
                Some(format!("[worktrees] configuration ignored: {error}"));
            None
        }
    };
    let mut host_state_fallback_root = None;
    let absolute_root = |path: &Path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            main_root.join(path)
        }
    };
    let (preferred_root, preferred_source, root_container) =
        if let Some(root) = &context.worktree_root_override {
            (
                Some(absolute_root(root)),
                Some(WorktreeRootSource::LibraryOverride),
                None,
            )
        } else if let Some(base) = context
            .worktree_root_environment_override
            .as_ref()
            .filter(|base| !crate::host_state::contains_test_worktrees(main_root, base))
        {
            let container = absolute_root(base);
            (
                Some(container.join(&repository_key)),
                Some(WorktreeRootSource::EnvironmentOverride),
                Some(container),
            )
        } else if let Some((container, settings)) = configured_root {
            host_state_fallback_root = host_state_container
                .as_ref()
                .map(|container| container.join(&repository_key));
            preferred_unavailable_reason =
                configured_root_unavailable_for(main_root, &container, settings.min_free_bytes());
            (
                Some(container.join(&repository_key)),
                Some(WorktreeRootSource::RepositoryConfig),
                Some(container),
            )
        } else if let Some(container) = host_state_container {
            (
                Some(container.join(&repository_key)),
                Some(WorktreeRootSource::HostState),
                Some(container),
            )
        } else {
            (None, None, None)
        };
    let preferred_outside_repository = preferred_root.as_deref().is_some_and(|root| {
        root_path_is_inside_repository(main_root, root).is_ok_and(|inside| !inside)
    });
    WorktreeRootPlan {
        schema_version: WORKTREE_ROOT_SCHEMA_VERSION,
        repository_root: main_root.to_path_buf(),
        repository_key,
        preferred_root,
        preferred_source,
        root_container,
        legacy_fallback_root: main_root.join(".aethyme/worktrees"),
        preferred_outside_repository,
        host_state_fallback_root,
        preferred_unavailable_reason,
        storage_context_refusal: None,
    }
}
