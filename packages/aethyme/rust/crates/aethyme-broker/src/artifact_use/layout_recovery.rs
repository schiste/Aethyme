//! Noticing that a layout or its lock file was removed or replaced.

use super::*;

#[cfg(test)]
pub(super) fn run_after_layout_initialized_hook() {
    AFTER_LAYOUT_INITIALIZED.with(|hook| {
        if let Some(run) = hook.borrow_mut().as_mut() {
            run();
        }
    });
}

#[cfg(not(test))]
pub(super) fn run_after_layout_initialized_hook() {}

/// Whether a verification failure means the layout file was removed (or
/// replaced) after it was opened, which a reconciler does under both locks.
/// Bounded so a symlink or hard link planted at the path still ends in the
/// original refusal.
pub(super) fn layout_removed_underfoot(
    error: &io::Error,
    path: &Path,
    opened: &File,
    retries: &mut u32,
) -> bool {
    if *retries >= LAYOUT_REINITIALIZE_ATTEMPTS * 2 || !lock_path_replaced(path, opened, error) {
        return false;
    }
    *retries += 1;
    true
}

/// Whether `error`, from `verify_named_lock_file(path, opened)`, means the
/// lock file was replaced after it was opened, which is what a reconciler
/// does under both locks: the path is now missing, or names another inode
/// that is an ordinary single-link file. `InvalidInput` also reports a
/// hard-linked or non-regular lock, which is a persistent fault and not a
/// race: that stays a refusal.
pub(super) fn lock_path_replaced(path: &Path, opened: &File, error: &io::Error) -> bool {
    match error.kind() {
        io::ErrorKind::NotFound => true,
        io::ErrorKind::InvalidInput => {
            let named = match fs::symlink_metadata(path) {
                Ok(named) => named,
                Err(error) => return error.kind() == io::ErrorKind::NotFound,
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let Ok(opened) = opened.metadata() else {
                    return false;
                };
                named.file_type().is_file()
                    && named.nlink() == 1
                    && (named.dev(), named.ino()) != (opened.dev(), opened.ino())
            }
            #[cfg(not(unix))]
            {
                drop((named, opened));
                false
            }
        }
        _ => false,
    }
}
