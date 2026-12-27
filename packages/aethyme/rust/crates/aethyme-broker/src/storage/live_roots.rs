//! The roots whose worktrees are live.

use super::*;

pub(super) fn preparation_live_roots(
    main_root: &Path,
    primary_checkouts: &[StoragePrimaryCheckout],
    roots: &[StorageRoot],
    verified_worktree_cache_paths: &BTreeSet<PathBuf>,
) -> Result<Vec<PathBuf>, StorageError> {
    let mut enumerate_children = preparation_live_root_children;
    preparation_live_roots_with_reader(
        main_root,
        primary_checkouts,
        roots,
        verified_worktree_cache_paths,
        &mut enumerate_children,
    )
}

pub(super) fn preparation_live_roots_with_reader<F>(
    main_root: &Path,
    primary_checkouts: &[StoragePrimaryCheckout],
    roots: &[StorageRoot],
    verified_worktree_cache_paths: &BTreeSet<PathBuf>,
    enumerate_children: &mut F,
) -> Result<Vec<PathBuf>, StorageError>
where
    F: FnMut(&Path) -> Result<Vec<PathBuf>, StorageError>,
{
    let mut enumerate_verified_children = |parent: &Path| {
        let children = enumerate_children(parent)?;
        for child in &children {
            if child.file_name().is_some_and(|name| {
                name == std::ffi::OsStr::new(
                    crate::broker::lifecycle::WORKTREE_VOLUME_PREPARATION_CACHE_ROOT,
                )
            }) && !verified_worktree_cache_paths.contains(child)
            {
                return Err(StorageError::Unavailable {
                    reason: format!(
                        "live-root inventory found an unverified reserved preparation-cache child at {}; cache liveness is incomplete",
                        child.display()
                    ),
                });
            }
        }
        Ok(children)
    };
    let mut live_roots = primary_checkouts
        .iter()
        .map(|checkout| normalise(&checkout.path))
        .collect::<Vec<_>>();
    live_roots.push(normalise(main_root));
    // Use the same population for inventory and immediate deletion checks.
    // Session worktrees, not just primary checkouts, consume shared entries.
    for root in roots {
        // `inspect_root` already knows that a non-directory entry is not a
        // storage container, and that a Git checkout placed at the container
        // level is never reconciled as one. Preserve the observed path without
        // walking through it. Cache liveness distinguishes regular files,
        // which cannot contain a checkout, from symlinks and other unresolved
        // types, which keep the inventory unknown.
        if root.filesystem_kind != StorageFilesystemKind::Directory
            || root.marker_status == StorageMarkerStatus::NotApplicable
        {
            // Keep the observed spelling: `normalise` canonicalizes symlinks,
            // which would turn an unknown root into its target.
            live_roots.push(root.path.clone());
            continue;
        }
        for child_path in enumerate_verified_children(&root.path)? {
            if !verified_worktree_cache_paths.contains(&child_path) {
                live_roots.push(normalise(&child_path));
            }
        }
    }
    // Include sessions from every exact captured placement root that carries
    // a valid cache. A fallback root may not be in the currently selected
    // storage layout, but its live worktrees still protect shared cache keys.
    for cache_path in verified_worktree_cache_paths {
        let Some(placement_root) = cache_path.parent() else {
            continue;
        };
        for child_path in enumerate_verified_children(placement_root)? {
            if child_path != *cache_path {
                live_roots.push(normalise(&child_path));
            }
        }
    }
    live_roots.sort();
    live_roots.dedup();
    Ok(live_roots)
}

pub(super) fn preparation_live_root_children(root: &Path) -> Result<Vec<PathBuf>, StorageError> {
    let metadata = std::fs::symlink_metadata(root).map_err(|source| StorageError::Io {
        path: root.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(StorageError::Unavailable {
            reason: format!(
                "live-root inventory path {} is not a real directory; cache liveness is incomplete",
                root.display()
            ),
        });
    }
    let children = std::fs::read_dir(root).map_err(|source| StorageError::Io {
        path: root.to_path_buf(),
        source,
    })?;
    let mut paths = Vec::new();
    for child in children {
        let child = child.map_err(|source| StorageError::Io {
            path: root.to_path_buf(),
            source,
        })?;
        let path = child.path();
        let file_type = child.file_type().map_err(|source| StorageError::Io {
            path: path.clone(),
            source,
        })?;
        if file_type.is_symlink() {
            return Err(StorageError::Unavailable {
                reason: format!(
                    "live-root inventory encountered a symlink at {}; cache liveness is incomplete",
                    path.display()
                ),
            });
        }
        if !file_type.is_dir() {
            if child.file_name()
                == std::ffi::OsStr::new(
                    crate::broker::lifecycle::WORKTREE_VOLUME_PREPARATION_CACHE_ROOT,
                )
            {
                return Err(StorageError::Unavailable {
                    reason: format!(
                        "live-root inventory found a reserved preparation-cache child that is not a real directory at {}; cache liveness is incomplete",
                        path.display()
                    ),
                });
            }
            continue;
        }
        paths.push(path);
    }
    Ok(paths)
}
