//! Clearing file flags that stop deletion.

use super::*;

/// Clear the user-immutable and append-only flags that make an unlink fail
/// with `EPERM` on macOS (Finder's "Locked"). Best effort, never follows a
/// link, never leaves the entry; nothing to do elsewhere.
#[cfg(target_os = "macos")]
pub(super) fn clear_deletion_flags(root: &Path) {
    fn visit(path: &Path, depth: usize) {
        if depth > 256 {
            return;
        }
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return;
        };
        if metadata.file_type().is_symlink() {
            return;
        }
        if let Ok(c_path) = c_path(path) {
            // SAFETY: `c_path` is NUL-terminated and outlives the call.
            unsafe {
                libc::lchflags(c_path.as_ptr(), 0);
            }
        }
        if metadata.is_dir()
            && let Ok(children) = std::fs::read_dir(path)
        {
            for child in children.filter_map(Result::ok) {
                visit(&child.path(), depth + 1);
            }
        }
    }
    visit(root, 0);
}

#[cfg(not(target_os = "macos"))]
pub(super) fn clear_deletion_flags(_root: &Path) {}
