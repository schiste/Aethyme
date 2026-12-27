//! Releasing a held reservation, which unlinks its file.

use super::*;

impl StartReservation {
    /// Release now: unlink the file while still holding the lock, then
    /// unlock (invariant 4).
    pub(crate) fn release(mut self) {
        self.release_inner();
    }

    pub(super) fn release_inner(&mut self) {
        let Some(file) = self.file.take() else {
            return;
        };
        if let Some(path) = self.worktree_path.take()
            && let Ok(mut held) = held_here().lock()
        {
            held.remove(&path);
        }
        if same_inode(&self.lock_path, &file) {
            crate::warn_unrecorded(
                "remove the start reservation file",
                std::fs::remove_file(&self.lock_path),
            );
        }
        // Best effort: closing the file releases the lock anyway.
        file.unlock().ok();
    }
}
