//! Whether a command waits in a repository's lifecycle queue.

use super::*;

/// Whether a foreground command is queued for this repository's lifecycle
/// lock. The background trash deleter reads it as "an agent is waiting on this
/// repository" and drops to the throttled disk tier instead of competing with
/// the checkout work that queue is about to do.
pub(crate) fn lifecycle_foreground_waiting(main_root: &Path) -> bool {
    existing_lifecycle_waiters_directory(main_root)
        .is_some_and(|directory| scan_lifecycle_queue(&directory, None, None).live > 0)
}
