//! The preparation cache root kept on the worktree volume.

use super::*;

/// Capture an already initialized worktree-volume cache root for read-only
/// maintenance. A missing child is ordinary absence; an existing unmarked or
/// malformed child is a blocker and is never adopted here.
pub(crate) fn capture_worktree_volume_preparation_cache_root(
    placement_root: &Path,
    expected_marker: &WorktreeRootMarker,
    resource_db_path: &Path,
) -> Result<Option<crate::broker::PreparationCacheRootBinding>, BrokerOpError> {
    let root_path = placement_root.join(WORKTREE_VOLUME_PREPARATION_CACHE_ROOT);
    match std::fs::symlink_metadata(&root_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: format!(
                    "cannot inspect worktree-volume preparation-cache root {}: {error}",
                    root_path.display()
                )
                .into_boxed_str(),
            });
        }
        Ok(_) => {}
    }
    let placement_guard = capture_worktree_placement_root_guard(placement_root, expected_marker)?;
    let (canonical, identity, state, directory) = capture_preparation_cache_root(&root_path)
        .map_err(|reason| BrokerOpError::InvalidStorageContext {
            reason: format!(
                "existing worktree-volume preparation-cache root {} is invalid: {reason}",
                root_path.display()
            )
            .into_boxed_str(),
        })?;
    let context = BrokerStorageContext {
        host_resource_db_path: Some(resource_db_path.to_path_buf()),
        preparation_cache_root_override: Some(canonical),
        preparation_cache_root_identity: Some(identity),
        preparation_cache_root_state: Some(state),
        preparation_cache_root_handle: Some(directory),
        ..BrokerStorageContext::default()
    };
    let mut binding = context
        .preparation_cache_root_binding()?
        .ok_or_else(|| BrokerOpError::InvalidStorageContext {
            reason: "existing worktree-volume preparation-cache root has no captured host-resource database".into(),
        })?;
    let placement_identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(
        placement_root,
    )
    .map_err(|error| BrokerOpError::InvalidStorageContext {
        reason: format!(
            "cannot verify worktree-volume preparation-cache filesystem at {}: {error}",
            placement_root.display()
        )
        .into_boxed_str(),
    })?;
    let cache_identity = crate::preparation::rotation_debt::DirectoryIdentity::capture(
        &binding.path,
    )
    .map_err(|error| BrokerOpError::InvalidStorageContext {
        reason: format!(
            "cannot verify worktree-volume preparation-cache filesystem at {}: {error}",
            binding.path.display()
        )
        .into_boxed_str(),
    })?;
    if !placement_identity.same_filesystem(&cache_identity) {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: "worktree-volume preparation-cache root is on a different filesystem from the worktree placement root".into(),
        });
    }
    let guard =
        binding
            .root_guard
            .as_mut()
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "worktree-volume preparation-cache root has no retained root guard".into(),
            })?;
    guard.placement_root = Some(placement_guard);
    binding.validate()?;
    Ok(Some(binding))
}

pub(super) fn matches_capture_state(
    expected: &crate::broker::PreparationCacheRootState,
    actual: &crate::preparation::rotation_debt::PreparationCacheRootCaptureState,
) -> bool {
    match (expected, actual) {
        (
            crate::broker::PreparationCacheRootState::Uninitialized,
            crate::preparation::rotation_debt::PreparationCacheRootCaptureState::Uninitialized,
        ) => true,
        (
            crate::broker::PreparationCacheRootState::Marked {
                coordinator_db_path: expected_db,
                nonce: expected_nonce,
                cache_root_identity: expected_identity,
            },
            crate::preparation::rotation_debt::PreparationCacheRootCaptureState::Marked {
                coordinator_db_path: actual_db,
                nonce: actual_nonce,
                cache_root_identity: actual_identity,
            },
        ) => {
            expected_db == actual_db
                && expected_nonce == actual_nonce
                && expected_identity == actual_identity
        }
        _ => false,
    }
}

pub(super) fn preparation_cache_namespace_path(
    root: &Path,
    nonce: &str,
) -> Result<PathBuf, BrokerOpError> {
    if nonce.len() != 64
        || !nonce
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(BrokerOpError::InvalidStorageContext {
            reason: "preparation-cache root nonce is malformed".into(),
        });
    }
    Ok(root.join(format!(".aethyme-preparation-cache-{nonce}")))
}

pub(super) fn preparation_root_request_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("prep-cache-root-init-{}-{nanos}", std::process::id())
}
