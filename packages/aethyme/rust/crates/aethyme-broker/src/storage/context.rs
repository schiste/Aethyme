//! The storage context of a plan and its bindings.

use super::*;

pub(super) fn capture_storage_context_for_path(
    path_inside_repo: &Path,
) -> Result<crate::broker::BrokerStorageContext, StorageError> {
    let checkout = GitRepo::discover(path_inside_repo)?;
    let main_root = checkout.main_root()?;
    let repository = GitRepo::discover(&main_root)?;
    crate::broker::BrokerStorageContext::capture_for_repository(&repository).map_err(|error| {
        StorageError::Unavailable {
            reason: format!("captured broker storage context is invalid: {error}"),
        }
    })
}

pub(super) fn validate_storage_context(
    main_root: &Path,
    context: &crate::broker::BrokerStorageContext,
) -> Result<(), StorageError> {
    if context.repository_root.is_none() || context.git_common_dir.is_none() {
        return Err(StorageError::Unavailable {
            reason: "storage operation requires a repository-bound broker context".into(),
        });
    }
    let repository = GitRepo::discover(main_root)?;
    let common_dir = repository.git_common_dir()?;
    if let Some(reason) = context.repository_binding_refusal(main_root, Some(&common_dir)) {
        return Err(StorageError::Unavailable { reason });
    }
    Ok(())
}

pub(super) fn worktree_volume_cache_bindings_for_context(
    main_root: &Path,
    context: &crate::broker::BrokerStorageContext,
) -> Result<Vec<crate::broker::PreparationCacheRootBinding>, StorageError> {
    let repository = GitRepo::discover(main_root)?;
    let git_common_dir = repository.git_common_dir()?;
    crate::Broker::capture_worktree_volume_preparation_cache_roots(
        main_root,
        &git_common_dir,
        context,
    )
    .map_err(|error| StorageError::Unavailable {
        reason: format!("worktree-volume preparation-cache inventory is incomplete: {error}"),
    })
}
