//! File stamps and validation of the cleanup table.

use super::*;

/// One working-copy config file at `relpath`: `None` when absent, or why it
/// cannot be compared.
pub(super) fn stamp(
    repo: &crate::GitRepo,
    main_root: &Path,
    relpath: &str,
) -> Result<Option<FileStamp>, &'static str> {
    let path = main_root.join(relpath);
    let metadata = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("working_copy_unverifiable"),
        Ok(metadata) => metadata,
    };
    if !metadata.is_file() {
        return Err("working_copy_not_regular_file");
    }
    let blob = repo
        .hash_file_as(relpath, &path)
        .map_err(|error| git_reason(&error, "working_copy_unverifiable"))?;
    Ok(Some(FileStamp {
        len: metadata.len(),
        modified: metadata.modified().ok(),
        blob,
    }))
}

/// Whether `text` parses and its `[cleanup]` table is one every reader
/// accepts (the same validation [`crate::AutoCleanupPolicy::load`] applies).
pub(super) fn validate_cleanup_table(label: &Path, text: &str) -> Result<(), String> {
    crate::AutoCleanupPolicy::from_config_toml(label, text).map(|_| ())
}
