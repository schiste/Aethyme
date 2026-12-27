//! Refusing checkouts that hold what an archive cannot.

use super::*;

/// Git does not report every unsupported filesystem node (for example, an
/// ignored FIFO). Walk only outside policy-approved opaque ignored directories
/// and refuse if the bounded, no-follow scan cannot establish that the tree
/// contains no special nodes.
pub(super) fn reject_unarchivable_special_nodes(
    worktree: &Path,
    opaque_directories: &std::collections::BTreeSet<String>,
    deadline: Option<Instant>,
) -> Result<(), String> {
    let root_metadata = std::fs::symlink_metadata(worktree)
        .map_err(|error| format!("cannot inspect worktree root: {error}"))?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err("worktree root is not a real directory".into());
    }

    let mut pending = vec![(PathBuf::new(), String::new(), 0_usize)];
    let mut visited = 0_usize;
    while let Some((relative_dir, relative_dir_string, depth)) = pending.pop() {
        check_archive_deadline(deadline, "worktree special-file scan")?;
        if depth > MAX_WORKTREE_SPECIAL_SCAN_DEPTH {
            return Err(format!(
                "worktree directory depth exceeds the special-file scan bound of {MAX_WORKTREE_SPECIAL_SCAN_DEPTH}"
            ));
        }
        let directory = worktree.join(&relative_dir);
        let metadata = std::fs::symlink_metadata(&directory)
            .map_err(|error| format!("cannot inspect {}: {error}", directory.display()))?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(format!(
                "worktree directory changed during the special-file scan: {}",
                directory.display()
            ));
        }
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
        for entry in entries {
            check_archive_deadline(deadline, "worktree special-file scan")?;
            let entry = entry.map_err(|error| {
                format!(
                    "cannot read worktree entry under {}: {error}",
                    directory.display()
                )
            })?;
            visited += 1;
            if visited > MAX_WORKTREE_SPECIAL_SCAN_ENTRIES {
                return Err(format!(
                    "worktree exceeds the special-file scan bound of {MAX_WORKTREE_SPECIAL_SCAN_ENTRIES} entries outside opaque ignored directories"
                ));
            }
            let name = entry.file_name().into_string().map_err(|_| {
                format!(
                    "worktree contains a non-UTF-8 path under {}; cannot prove its filesystem inventory",
                    directory.display()
                )
            })?;
            let relative = if relative_dir_string.is_empty() {
                name.clone()
            } else {
                format!("{relative_dir_string}/{name}")
            };
            let file_type = entry
                .file_type()
                .map_err(|error| format!("cannot inspect {relative}: {error}"))?;
            if file_type.is_dir() {
                // A primary-checkout fixture may have a `.git` directory;
                // linked worktrees have a `.git` file. Git metadata is outside
                // the recoverable worktree payload.
                if relative == ".git" || opaque_directories.contains(&relative) {
                    continue;
                }
                pending.push((relative_dir.join(&name), relative, depth + 1));
            } else if !file_type.is_file() && !file_type.is_symlink() {
                return Err(format!(
                    "worktree contains an unsupported special file: {relative}"
                ));
            }
        }
    }
    Ok(())
}

/// A relative path that stays inside the directory it is joined to.
pub(super) fn is_contained_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// The directory that proves host state is reachable: `base` itself, or its
/// parent when `base` is only not created yet. `None` when neither is there
/// (a volume that is not mounted has neither).
pub(crate) fn host_state_anchor(base: &Path) -> Option<&Path> {
    match std::fs::metadata(base) {
        Ok(metadata) => metadata.is_dir().then_some(base),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            base.parent().filter(|parent| parent.is_dir())
        }
        Err(_) => None,
    }
}
