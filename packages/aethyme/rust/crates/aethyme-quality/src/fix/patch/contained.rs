//! Resolving only the file a patch names: no symlink as the last component
//! and, with a repository root, nothing outside it.

use std::fs;
use std::path::{Path, PathBuf};

/// Where `file_path` is read and written: `None` when it must be refused.
///
/// With a root, the parent directory is resolved and has to lie inside the
/// resolved root, and the resolved path is what gets opened.
pub(super) fn resolve(root: Option<&Path>, file_path: &Path) -> Option<PathBuf> {
    let mut target = match root {
        Some(root) => root.join(file_path),
        None => file_path.to_path_buf(),
    };
    if let Some(root) = root {
        let parent = fs::canonicalize(target.parent()?).ok()?;
        if !parent.starts_with(fs::canonicalize(root).ok()?) {
            return None;
        }
        target = parent.join(target.file_name()?);
    }
    let is_symlink = fs::symlink_metadata(&target).is_ok_and(|meta| meta.is_symlink());
    (!is_symlink).then_some(target)
}
