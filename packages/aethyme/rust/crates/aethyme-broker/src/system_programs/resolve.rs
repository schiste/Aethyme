//! Choosing the first executable among fixed paths.

use super::*;

/// The first of `fixed` that is an executable file, else the bare `name` so
/// the spawn falls back to PATH exactly as before.
pub(super) fn resolve(name: &str, fixed: &[&str]) -> PathBuf {
    fixed
        .iter()
        .map(PathBuf::from)
        .find(|path| is_executable_file(path))
        .unwrap_or_else(|| PathBuf::from(name))
}

#[cfg(unix)]
pub(super) fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
pub(super) fn is_executable_file(_path: &Path) -> bool {
    false
}
