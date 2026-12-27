//! Removing an empty root.

use super::*;

/// Remove a reviewed empty root, re-proving that it still holds only broker
/// bookkeeping.
///
/// Entry by entry rather than as a tree, and the directory itself with
/// `remove_dir`: a worktree a concurrent `broker start` adds after the check
/// makes that final step fail rather than be deleted with the root. The marker
/// goes last so an interrupted removal leaves a root that still names its owner.
pub(super) fn remove_empty_root(root: &Path) -> Result<u64, String> {
    if !is_real_directory(root) {
        return Err("root is no longer a real directory".into());
    }
    let entries = std::fs::read_dir(root)
        .map_err(|error| format!("cannot enumerate root: {error}"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("cannot enumerate root: {error}"))?;
    if let Some(unexpected) = entries.iter().find(|path| !is_broker_bookkeeping(path)) {
        return Err(format!(
            "root now holds {}, which is not broker bookkeeping",
            unexpected.display()
        ));
    }
    // Never deleted here: scratch directories are removed through the paced
    // trash by the checkout retirement lane, after which the root can go.
    if entries.iter().any(|path| {
        path.file_name() == Some(crate::session_scratch::SCRATCH_CONTAINER.as_ref())
            && crate::session_scratch::container_has_entries(path)
    }) {
        return Err(
            "root still holds session scratch directories; the checkout retirement lane removes them first"
                .into(),
        );
    }
    let mut freed = 0_u64;
    let mut remove_file = |path: &Path| -> Result<(), String> {
        freed += std::fs::symlink_metadata(path).map_or(0, |metadata| metadata.len());
        std::fs::remove_file(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let (marker, rest): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|path| path.file_name() == Some(WORKTREE_ROOT_MARKER.as_ref()));
    for path in rest {
        if is_real_directory(&path) {
            for child in std::fs::read_dir(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?
                .flatten()
            {
                remove_file(&child.path())?;
            }
            std::fs::remove_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        } else {
            remove_file(&path)?;
        }
    }
    for path in marker {
        remove_file(&path)?;
    }
    std::fs::remove_dir(root).map_err(|error| format!("{}: {error}", root.display()))?;
    Ok(freed)
}
