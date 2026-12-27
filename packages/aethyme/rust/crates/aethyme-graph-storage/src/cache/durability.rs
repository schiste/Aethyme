//! Owner-only permissions and directory durability.

use std::fs::File;
use std::path::Path;

pub(super) fn sync_parent(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "graph cache file has no parent".to_string())?;
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("sync graph cache directory: {error}"))
}

#[cfg(unix)]
pub(super) fn protect(path: &Path, directory: bool) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if directory { 0o700 } else { 0o600 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| format!("protect graph cache path: {error}"))
}

#[cfg(not(unix))]
pub(super) fn protect(_path: &Path, _directory: bool) -> Result<(), String> {
    Ok(())
}
