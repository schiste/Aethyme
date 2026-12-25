//! Reading a ref or archive name, and what still stands for it.

use super::*;

/// Whether a checkout folder of the session exists: anything at its path that
/// is not a tombstone or the leftover of one. A path that cannot be looked at
/// counts as present.
pub(super) fn checkout_folder_exists(session: &crate::Session) -> bool {
    let path = Path::new(&session.worktree_path);
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
        Ok(_) => {
            !(tombstone::is_checkout_tombstone(path) || tombstone::is_tombstone_leftover(path))
        }
    }
}

/// The session id after `prefix` in `name`, up to the next `/`.
pub(super) fn session_of(name: &str, prefix: &str) -> Option<i64> {
    name.strip_prefix(prefix)?.split('/').next()?.parse().ok()
}

/// The session id an archive directory name starts with (`<id>-...`).
pub(super) fn archive_name_session(name: &str) -> Option<i64> {
    name.split('-').next()?.parse().ok()
}

/// Whether the archive at `path` is proven gone: absent from a directory that
/// is there, or an empty directory (removal deletes the manifest last). A
/// path that cannot be looked at proves nothing.
pub(super) fn archive_gone(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            metadata.is_dir()
                && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            path.parent().is_some_and(Path::is_dir)
        }
        Err(_) => false,
    }
}
