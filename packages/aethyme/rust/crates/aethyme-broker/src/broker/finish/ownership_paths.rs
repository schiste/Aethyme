//! Paths and errors of an ownership inspection.

use super::*;

pub(super) fn canonical_path_or_missing(path: &Path) -> Result<PathBuf, GitError> {
    match path.canonicalize() {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(error) => Err(ownership_inspection_error(path, "resolve", error)),
    }
}

pub(super) fn ownership_inspection_error(
    path: &Path,
    action: &str,
    error: std::io::Error,
) -> GitError {
    GitError::UntrustedOutput {
        detail: format!(
            "could not {action} worktree ownership path {}: {error}",
            path.display()
        ),
    }
}
