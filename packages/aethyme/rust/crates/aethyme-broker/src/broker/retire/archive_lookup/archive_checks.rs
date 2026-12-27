//! Whether an archive is present, gone or named for a session.

use super::*;

/// Whether the archive named `archive` is proven gone: it is plainly missing
/// from a directory that is still there (a volume that is not mounted has
/// neither), or only its empty directory is left (removal deletes the
/// manifest last). Anything that cannot be read proves nothing.
pub(in super::super) fn archive_proven_gone(archive: &Path) -> bool {
    match std::fs::symlink_metadata(archive) {
        Ok(metadata) => {
            metadata.is_dir()
                && std::fs::read_dir(archive).is_ok_and(|mut entries| entries.next().is_none())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            archive.parent().is_some_and(Path::is_dir)
        }
        Err(_) => false,
    }
}

/// Whether `archive` is there (`Some(true)`), proven gone (`Some(false)`) or
/// neither. A directory with content but no manifest is neither.
pub(super) fn archive_present(archive: &Path) -> Option<bool> {
    match std::fs::metadata(archive.join(MANIFEST_FILE)) {
        Ok(metadata) => metadata.is_file().then_some(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            archive_proven_gone(archive).then_some(false)
        }
        Err(_) => None,
    }
}

/// Whether `archive` is named as a finished archive of `session_id`.
pub(super) fn named_for_session(archive: &Path, session_id: i64) -> bool {
    archive
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.starts_with(&format!("{session_id}-")) && !name.ends_with(".partial")
        })
}
