//! Checking a candidate root and its storage headroom.

use super::*;

pub(super) fn preflight_worktree_root(
    main_root: &Path,
    path: &Path,
    source: WorktreeRootSource,
    require_external: bool,
    min_free_bytes: Option<u64>,
    mut removable_volume_refusal: impl FnMut(&Path) -> Option<String>,
    mut available_bytes: impl FnMut(&Path) -> Option<u64>,
) -> Result<(), String> {
    if let Some(reason) = removable_volume_refusal(path) {
        return Err(reason);
    }
    if let Some(ancestor) = path.ancestors().find(|ancestor| ancestor.exists())
        && !ancestor.is_dir()
    {
        return Err(format!(
            "nearest existing ancestor {} is not a directory",
            ancestor.display()
        ));
    }
    if require_external {
        match root_path_is_inside_repository(main_root, path) {
            Ok(true) => {
                return Err(format!(
                    "{} must resolve outside repository {}; choose an external AETHYME_WORKTREE_ROOT",
                    source.as_str(),
                    main_root.display()
                ));
            }
            Ok(false) => {}
            Err(reason) => {
                return Err(format!(
                    "cannot safely resolve {} before creating it: {reason}",
                    path.display()
                ));
            }
        }
    }
    // Placement overrides select a location; they do not opt out of the
    // recovery reserve. Only the configured root uses its explicit policy.
    let minimum = worktree_storage_minimum(source, min_free_bytes);
    if minimum > 0 {
        let free = available_bytes(path).ok_or_else(|| {
            format!(
                "cannot inspect free space at {}; refusing checkout allocation until its volume can be inspected",
                path.display()
            )
        })?;
        if free < minimum {
            let policy = if source == WorktreeRootSource::RepositoryConfig {
                "worktrees.min_free_bytes"
            } else {
                "broker recovery reserve"
            };
            return Err(format!(
                "{} has {} free, below the {} required ({policy})",
                path.display(),
                crate::disk_headroom::format_gibibytes(free),
                crate::disk_headroom::format_gibibytes(minimum)
            ));
        }
    }
    Ok(())
}

pub(super) fn worktree_storage_minimum(source: WorktreeRootSource, configured: Option<u64>) -> u64 {
    if source == WorktreeRootSource::RepositoryConfig {
        configured.unwrap_or(crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES)
    } else {
        crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES
    }
}

#[cfg(test)]
pub(super) fn prepare_worktree_root_directory(
    main_root: &Path,
    path: &Path,
    source: WorktreeRootSource,
    require_external: bool,
    min_free_bytes: Option<u64>,
    removable_volume_refusal: impl FnMut(&Path) -> Option<String>,
    available_bytes: impl FnMut(&Path) -> Option<u64>,
) -> Result<PathBuf, String> {
    preflight_worktree_root(
        main_root,
        path,
        source,
        require_external,
        min_free_bytes,
        removable_volume_refusal,
        available_bytes,
    )?;
    std::fs::create_dir_all(path).map_err(|error| error.to_string())?;
    path.canonicalize().map_err(|error| error.to_string())
}
