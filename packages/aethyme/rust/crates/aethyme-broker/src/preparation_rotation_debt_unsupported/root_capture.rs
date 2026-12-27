//! Capturing and initializing the cache root, where unsupported.

use super::*;

pub(crate) fn capture_preparation_cache_root(
    _path: &Path,
) -> io::Result<PreparationCacheRootCapture> {
    Err(unsupported())
}

pub(crate) fn recheck_preparation_cache_root(
    _path: &Path,
    _pinned_directory: &File,
    _expected_root_identity: &[u8],
) -> io::Result<PreparationCacheRootCaptureState> {
    Err(unsupported())
}

pub(crate) fn ensure_preparation_cache_root_child(
    _parent_path: &Path,
    _child_name: &str,
    _expected_parent_identity: &[u8],
) -> io::Result<()> {
    Err(unsupported())
}

pub(crate) fn initialize_preparation_cache_root(
    _path: &Path,
    _expected_root_identity: &[u8],
    _pinned_directory: &File,
    _coordinator_db_path: &Path,
    _journal_has_rows_under_root: impl Fn() -> io::Result<bool>,
) -> io::Result<InitializedPreparationCacheRoot> {
    Err(unsupported())
}
