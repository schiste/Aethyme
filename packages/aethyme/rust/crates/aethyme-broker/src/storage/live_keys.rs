//! The cache keys that live worktrees name.

use super::*;

pub(super) fn current_preparation_keys(
    roots: &[PathBuf],
    deadline: std::time::Instant,
) -> Result<BTreeSet<String>, StorageError> {
    let mut keys = BTreeSet::new();
    for root in roots {
        check_preparation_sweep_deadline(deadline)?;
        // Inventory can contain direct regular-file roots (for example, a
        // .DS_Store entry). They cannot contain a checkout, so omit them from
        // cache liveness. Do not treat any other lstat result as safe; defer
        // to the shared reader so its existing error handling remains
        // authoritative for symlinks, special files, and I/O failures.
        if matches!(
            std::fs::symlink_metadata(root),
            Ok(metadata) if metadata.file_type().is_file()
        ) {
            continue;
        }
        let key = crate::preparation::current_cache_key_before(root, Some(deadline)).map_err(
            |error| StorageError::Unavailable {
                reason: format!("checkout preparation liveness is unknown: {error}"),
            },
        )?;
        if let Some(key) = key {
            keys.insert(key);
        }
    }
    Ok(keys)
}
