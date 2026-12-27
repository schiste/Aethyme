//! What the running command reports about itself.

use super::*;

/// The session the running command resolved, for its interrupted row.
pub(in super::super) fn note_session(id: i64) {
    SESSION.store(id, Ordering::Relaxed);
}

/// The repository a command that can remove its own cwd recorded.
pub(in super::super) fn note_repository(root: &Path) {
    if let Ok(mut repository) = REPOSITORY.try_lock() {
        *repository = Some(root.to_path_buf());
    }
}
