//! Whether a worker's target may be pruned.

use super::*;

/// How long a lazily updated access time (`relatime`) may lag behind a
/// read: a read is recorded at the latest once the previous recorded access
/// is this old.
pub(crate) const ACCESS_TIME_WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether the worker may prune a superseded generation of a package that is
/// `local`, last recorded as accessed or modified at `read_at`: local, and
/// unused for the rule's time. Nothing else about its successor is asked:
/// a recent read, recorded or not, shows up as an access within a day of
/// the last recorded one, and the newest generation is never superseded.
pub(crate) fn worker_prunable(rule: WorkerRule, local: bool, read_at: SystemTime) -> bool {
    local
        && rule
            .now
            .duration_since(read_at)
            .is_ok_and(|unused| unused >= rule.unused_for)
}
