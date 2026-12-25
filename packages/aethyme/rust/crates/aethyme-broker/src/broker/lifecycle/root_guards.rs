//! Guards proving a cache root and a worktree placement root are unchanged.

use super::*;

pub(crate) fn validate_preparation_cache_root_guard(
    guard: &crate::broker::PreparationCacheRootGuard,
) -> Result<(), BrokerOpError> {
    if let Some(placement_root) = &guard.placement_root {
        if guard.root_path
            != placement_root
                .path
                .join(WORKTREE_VOLUME_PREPARATION_CACHE_ROOT)
        {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "worktree-volume cache root no longer matches its captured placement root"
                    .into(),
            });
        }
        validate_worktree_placement_root_guard(placement_root)?;
    }
    validate_captured_preparation_cache_root(
        &guard.root_path,
        &guard.root_identity,
        &guard.state,
        Some(&guard.captured_resource_db_path),
        &guard.root_handle,
    )
}

pub(super) fn validate_worktree_placement_root_guard(
    guard: &crate::broker::PreparationCachePlacementRootGuard,
) -> Result<(), BrokerOpError> {
    if !matches!(
        std::fs::canonicalize(&guard.path),
        Ok(canonical) if canonical == guard.path
    ) {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "captured worktree placement root {} is no longer canonical",
                guard.path.display()
            )
            .into_boxed_str(),
        });
    }
    let identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(&guard.path)
        .and_then(|identity| identity.encode())
        .map_err(|error| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot recheck captured worktree placement root {}: {error}",
                guard.path.display()
            )
            .into_boxed_str(),
        })?;
    if identity != guard.identity {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "captured worktree placement root {} was replaced",
                guard.path.display()
            )
            .into_boxed_str(),
        });
    }
    let marker = crate::worktree_registry::read_marker(&guard.path).map_err(|error| {
        BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot recheck worktree placement ownership marker in {}: {error}",
                guard.path.display()
            )
            .into_boxed_str(),
        }
    })?;
    if marker != guard.marker {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "worktree placement ownership marker changed in {}",
                guard.path.display()
            )
            .into_boxed_str(),
        });
    }
    Ok(())
}

pub(super) fn capture_worktree_placement_root_guard(
    path: &Path,
    expected_marker: &WorktreeRootMarker,
) -> Result<crate::broker::PreparationCachePlacementRootGuard, BrokerOpError> {
    if !matches!(std::fs::canonicalize(path), Ok(canonical) if canonical == path) {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "worktree placement root {} is not canonical",
                path.display()
            )
            .into_boxed_str(),
        });
    }
    let identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(path)
        .and_then(|identity| identity.encode())
        .map_err(|error| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot capture worktree placement root {}: {error}",
                path.display()
            )
            .into_boxed_str(),
        })?;
    let marker = crate::worktree_registry::read_marker(path).map_err(|error| {
        BrokerOpError::InvalidStorageContext {
            reason: format!(
                "cannot verify worktree placement ownership marker in {}: {error}",
                path.display()
            )
            .into_boxed_str(),
        }
    })?;
    if &marker != expected_marker {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "worktree placement root {} belongs to a different repository",
                path.display()
            )
            .into_boxed_str(),
        });
    }
    Ok(crate::broker::PreparationCachePlacementRootGuard {
        path: path.to_path_buf(),
        identity,
        marker,
    })
}
