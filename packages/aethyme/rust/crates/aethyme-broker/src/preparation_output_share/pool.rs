//! Replacing with and adding to the pool.

use super::*;

/// Replace `path` with a clone of the pool `entry` (same bytes) carrying
/// `path`'s own mode and timestamps, through `temporary` beside it. Returns
/// `false`, replacing nothing, when the entry is no longer the file `pooled`
/// that was verified.
///
/// The file is not locked: a write to `path` between the caller's stat
/// re-check and the rename below is lost, replaced by the pooled bytes the
/// file held when it was hashed. Preparation runs after its steps finish and
/// before the session uses the checkout, so nothing is expected to write
/// there; the window is a few metadata calls long.
///
/// The clone carries the pool entry's extended attributes, ACLs and file
/// flags, not the original's (the original's mode and access and
/// modification times are restored), and gets a new inode and birth time.
pub(super) fn replace_with_pooled(
    entry: &Path,
    pooled: &fs::Metadata,
    temporary: &Path,
    path: &Path,
    original: &fs::Metadata,
) -> io::Result<bool> {
    package_store::clone_file(entry, temporary)?;
    if !same_file_state(pooled, &fs::symlink_metadata(entry)?) {
        return Ok(false);
    }
    restore_metadata(temporary, original)?;
    if fs::symlink_metadata(temporary)?.len() != original.len() {
        return Err(io::Error::other("the pooled clone has the wrong size"));
    }
    fs::rename(temporary, path)?;
    Ok(true)
}

/// Clone `path` into the pool as `entry`, through `temporary` beside it,
/// publishing it only when the clone's own bytes hash to `digest`: a write
/// to `path` after it was hashed never publishes an entry whose content
/// differs from its name. Returns `false`, publishing nothing, on a mismatch.
/// Pool entries are read-only and never written after this.
pub(super) fn add_to_pool(
    path: &Path,
    temporary: &Path,
    entry: &Path,
    digest: &str,
) -> io::Result<bool> {
    package_store::clone_file(path, temporary)?;
    set_mode(temporary, 0o444)?;
    if sha256_file(temporary)? != digest {
        return Ok(false);
    }
    fs::rename(temporary, entry)?;
    Ok(true)
}

pub(super) fn remove_temporary(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!(
            "warning: aethyme could not remove {}: {error}",
            path.display()
        );
    }
}
