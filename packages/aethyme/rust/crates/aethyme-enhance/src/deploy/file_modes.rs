//! Directories and executable bits.

use super::*;

pub(crate) fn is_executable(relative_path: &str) -> bool {
    Path::new(relative_path)
        .extension()
        .map(|ext| ext == "sh")
        .unwrap_or(false)
        || Path::new(relative_path)
            .file_name()
            .map(|name| name == "aethyme-explore")
            .unwrap_or(false)
}

/// Create the parent directories of a repository file after refusing any
/// symlinked component on the way.
pub(in crate::deploy) fn create_parent_dirs(repo: &Path, path: &Path) -> Result<(), String> {
    ensure_no_symlink_in_path(repo, path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    Ok(())
}

pub(in crate::deploy) fn ensure_executable(repo: &Path, path: &Path) -> Result<(), String> {
    ensure_no_symlink_in_path(repo, path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata =
            std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut permissions = metadata.permissions();
        permissions.set_mode(permissions.mode() | 0o111);
        std::fs::set_permissions(path, permissions).map_err(|e| format!("{}: {e}", path.display()))
    }
    #[cfg(not(unix))]
    {
        // Windows does not represent executable permission as a mode bit.
        Ok(())
    }
}
