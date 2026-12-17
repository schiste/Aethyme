//! Codex's archive directory when the user moved it elsewhere.
//!
//! `<codex home>/archived_sessions` may be a symbolic link the user made on
//! purpose, for example to keep archives on a larger volume. Every
//! component inside a root is opened without following links, so such a
//! directory refused every archive (`unsafe_path`) and the pass redid its
//! whole selection for nothing. That one link is followed once here, and the
//! directory it names becomes the Codex archive root: it must be a real
//! directory owned by the current user, and nothing beneath it is followed.

use std::io;
use std::path::Path;

use super::safe_fs::Root;

/// The archive root for `archived` when it is a symbolic link, or `None`
/// when it is absent or a real directory, which stays confined beneath the
/// Codex home as before.
pub(super) fn followed(archived: &Path) -> io::Result<Option<Root>> {
    match std::fs::symlink_metadata(archived) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(metadata) if !metadata.file_type().is_symlink() => return Ok(None),
        Ok(_) => {}
    }
    let target = std::fs::canonicalize(archived)?;
    Root::open_resolved(archived, &target).map(Some)
}
