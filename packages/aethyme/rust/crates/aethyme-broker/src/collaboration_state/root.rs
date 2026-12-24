//! Resolving and preparing the root directory.

use super::*;

/// Resolve symlinks through the longest existing ancestor, so `/var` and
/// `/private/var`, or a symlinked container, compare as the same place.
pub(super) fn resolve(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut rest = Vec::new();
    loop {
        if let Ok(resolved) = existing.canonicalize() {
            return rest
                .iter()
                .rev()
                .fold(resolved, |path: PathBuf, name| path.join(name));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// The resolved root, or why it may not hold collaboration state.
pub(super) fn check_location(
    root: &Path,
    forbidden: &[ForbiddenRoot],
) -> Result<PathBuf, CollaborationStateError> {
    if !root.is_absolute() {
        return Err(CollaborationStateError::RelativeRoot {
            root: root.to_path_buf(),
        });
    }
    let resolved = resolve(root);
    for entry in forbidden {
        let other = resolve(&entry.path);
        let overlap = if resolved == other {
            Overlap::Equals
        } else if resolved.starts_with(&other) {
            Overlap::Inside
        } else if other.starts_with(&resolved) {
            Overlap::Contains
        } else {
            continue;
        };
        return Err(CollaborationStateError::Overlap {
            root: resolved,
            forbidden: other,
            kind: entry.kind,
            overlap,
        });
    }
    if let Some(worktree) = resolved
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
    {
        return Err(CollaborationStateError::InsideGitWorktree {
            worktree: worktree.to_path_buf(),
            root: resolved,
        });
    }
    Ok(resolved)
}

/// Create the root with its marker, or accept an existing marked root.
pub(super) fn prepare_root(root: &Path) -> Result<(), CollaborationStateError> {
    let marker = root.join(ROOT_MARKER);
    if marker.is_file() {
        return check_private(root);
    }
    if root.exists() {
        let mut entries = std::fs::read_dir(root).map_err(|source| io(root, source))?;
        if entries.next().is_some() {
            return Err(CollaborationStateError::ForeignRoot {
                root: root.to_path_buf(),
            });
        }
    }
    ensure_private_directory(root)?;
    let body = serde_json::json!({
        "schema_version": 1,
        "kind": ROOT_MARKER_KIND,
        "note": "Retained collaboration state: source, records and receipts. Not a worktree \
                 root or a cache. Aethyme cleanup never removes it.",
    });
    let bytes = serde_json::to_vec_pretty(&body).expect("static marker serializes");
    crate::atomic_file::with_synced_temporary(&marker, &bytes, |temporary| {
        std::fs::rename(temporary, &marker)
    })
    .map_err(|source| io(&marker, source))?;
    sync_directory(root)
}

/// Create `path` (and its parents) and require it to be private.
pub(super) fn ensure_private_directory(path: &Path) -> Result<(), CollaborationStateError> {
    if !path.is_dir() {
        let parent = path.parent().unwrap_or(path);
        std::fs::create_dir_all(path).map_err(|source| io(path, source))?;
        crate::host_state::protect_host_state_path(path, true)
            .map_err(|source| io(path, source))?;
        sync_directory(parent)?;
    }
    check_private(path)
}
