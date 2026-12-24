//! Directories and files only their owner may read.

use super::*;

/// Create `directory` (and parents) and restrict it to the owner.
pub(crate) fn ensure_private_directory(directory: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    crate::host_state::protect_host_state_path(directory, true)
}

/// Discard the outcome of best-effort cleanup: removing a temporary file,
/// syncing a directory, dropping a stale row a later pass reconciles.
pub(crate) fn best_effort<T, E>(_outcome: Result<T, E>) {}

/// fsync a directory, best effort.
pub(crate) fn sync_directory(directory: &Path) {
    if let Ok(handle) = fs::File::open(directory) {
        best_effort(handle.sync_all());
    }
}

/// Create `path` if absent with mode 0600 (never widening an existing
/// file's mode, always narrowing it to 0600).
pub(crate) fn ensure_private_file(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    crate::host_state::protect_host_state_path(path, false)
}
