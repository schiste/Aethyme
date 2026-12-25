//! What kind of thing a path is.

use super::*;

pub(super) fn filesystem_kind(path: &Path) -> StorageFilesystemKind {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return StorageFilesystemKind::Other;
    };
    if metadata.file_type().is_symlink() {
        StorageFilesystemKind::Symlink
    } else if metadata.is_dir() {
        StorageFilesystemKind::Directory
    } else if metadata.is_file() {
        StorageFilesystemKind::File
    } else {
        StorageFilesystemKind::Other
    }
}

pub(super) fn has_git_marker(path: &Path) -> bool {
    std::fs::symlink_metadata(path.join(".git")).is_ok()
}

pub(super) fn is_regular_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

pub(super) fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}
