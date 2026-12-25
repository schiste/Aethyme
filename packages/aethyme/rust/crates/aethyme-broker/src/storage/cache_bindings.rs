//! The cache bindings of worktree volumes.

use super::*;

pub(super) fn discover_additional_worktree_cache_bindings(
    main_root: &Path,
    placement_roots: &[PathBuf],
    host_resource_db_path: Option<&Path>,
    existing_bindings: &[crate::broker::PreparationCacheRootBinding],
    this_repository: Option<&ThisRepository>,
) -> Vec<crate::broker::PreparationCacheRootBinding> {
    let Some(resource_db_path) = host_resource_db_path else {
        return Vec::new();
    };
    let existing_paths = worktree_volume_cache_paths(existing_bindings);
    let main_root = normalise(main_root);
    let discovery_started = Instant::now();

    crate::git::with_git_deadline(WORKTREE_CACHE_ROOT_DISCOVERY_BUDGET, || {
        let mut bindings = Vec::new();
        for placement_root in placement_roots {
            if discovery_started.elapsed() >= WORKTREE_CACHE_ROOT_DISCOVERY_BUDGET {
                break;
            }
            let placement_metadata = match std::fs::symlink_metadata(placement_root) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if placement_metadata.file_type().is_symlink() || !placement_metadata.is_dir() {
                continue;
            }
            let cache_root = placement_root
                .join(crate::broker::lifecycle::WORKTREE_VOLUME_PREPARATION_CACHE_ROOT);
            if existing_paths.contains(&cache_root) {
                continue;
            }
            let cache_metadata = match std::fs::symlink_metadata(&cache_root) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if cache_metadata.file_type().is_symlink() || !cache_metadata.is_dir() {
                continue;
            }

            let marker_path = placement_root.join(WORKTREE_ROOT_MARKER);
            let marker_bytes = match crate::preparation::read_bounded_regular_file_for_liveness(
                &marker_path,
                WORKTREE_ROOT_MARKER_MAX_BYTES,
                discovery_started + WORKTREE_CACHE_ROOT_DISCOVERY_BUDGET,
            ) {
                Ok(Some(bytes)) => bytes,
                Ok(None) | Err(_) => continue,
            };
            let marker = match serde_json::from_slice::<WorktreeRootMarker>(&marker_bytes) {
                Ok(marker)
                    if marker.schema_version == WORKTREE_ROOT_SCHEMA_VERSION
                        && !marker.repository_key.is_empty() =>
                {
                    marker
                }
                Ok(_) | Err(_) => continue,
            };
            let marker_root = normalise(&marker.repository_root);
            let repository_key_matches = if marker_root == main_root {
                this_repository.is_some_and(|repository| {
                    repository.main_root == main_root && repository.key == marker.repository_key
                })
            } else {
                let Ok(repository) = GitRepo::discover(&marker.repository_root) else {
                    continue;
                };
                let Ok(common_dir) = repository.git_common_dir() else {
                    continue;
                };
                let Some(owner_root) = common_dir.parent() else {
                    continue;
                };
                normalise(owner_root) == marker_root
                    && crate::host_state::repository_key(owner_root, Some(&common_dir))
                        == marker.repository_key
            };
            if !repository_key_matches
                || discovery_started.elapsed() >= WORKTREE_CACHE_ROOT_DISCOVERY_BUDGET
            {
                continue;
            }

            let binding =
                match crate::broker::lifecycle::capture_worktree_volume_preparation_cache_root(
                    placement_root,
                    &marker,
                    resource_db_path,
                ) {
                    Ok(Some(binding)) => binding,
                    Ok(None) | Err(_) => continue,
                };
            if binding.validate().is_err()
                || binding
                    .root_guard
                    .as_ref()
                    .and_then(|guard| guard.placement_root.as_ref())
                    .is_none()
            {
                continue;
            }
            bindings.push(binding);
        }
        bindings.sort_by(|left, right| left.path.cmp(&right.path));
        bindings.dedup_by(|left, right| left.path == right.path);
        bindings
    })
}

pub(super) fn worktree_volume_cache_paths(
    bindings: &[crate::broker::PreparationCacheRootBinding],
) -> BTreeSet<PathBuf> {
    bindings
        .iter()
        .filter_map(|binding| {
            binding
                .root_guard
                .as_ref()?
                .placement_root
                .as_ref()
                .map(|placement_root| {
                    placement_root
                        .path
                        .join(crate::broker::lifecycle::WORKTREE_VOLUME_PREPARATION_CACHE_ROOT)
                })
        })
        .collect()
}
