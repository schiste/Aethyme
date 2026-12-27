//! Reading store files within bounds.

use super::*;

pub(super) fn read_bounded_by(path: &Path, max: u64) -> Option<Vec<u8>> {
    let metadata = regular_file(path)?;
    if metadata.len() > max {
        return None;
    }
    std::fs::read(path).ok()
}

pub(super) fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    read_bounded_by(path, MAX_FILE_BYTES)
}

/// A regular file (never a link), or `None`.
pub(super) fn regular_file(path: &Path) -> Option<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| metadata.file_type().is_file())
}

pub(super) fn real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}
