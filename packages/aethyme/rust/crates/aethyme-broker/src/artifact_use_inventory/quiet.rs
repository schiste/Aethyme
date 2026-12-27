//! Whether files and layouts have been quiet long enough.

use super::*;

/// Whether a regular file at `path` was last modified at least `age` ago. An
/// unreadable or future mtime is not old.
pub(super) fn file_older_than(path: &Path, age: Duration) -> bool {
    fs::symlink_metadata(path)
        .ok()
        .filter(|metadata| metadata.file_type().is_file())
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= age)
}

/// An orphaned layout is removed only when its marker directory (or lock
/// file, without one) has not changed for the quiet window: nothing was
/// initialized or settled there recently.
pub(super) fn layout_quiet(marker_dir: &Path, lock_path: &Path, quiet: Duration) -> bool {
    let newest = [marker_dir, lock_path]
        .iter()
        .filter_map(|path| fs::symlink_metadata(path).ok())
        .filter_map(|metadata| metadata.modified().ok())
        .max();
    newest
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= quiet)
}
