//! Attempts, waits and names of a trim.

use super::*;

/// Whole attempts before an apply gives up on a log that keeps growing.
pub(in super::super) const TRIM_MAX_ATTEMPTS: u32 = 3;

/// How long the replaced inode is watched after the rename for rows an
/// unlocked writer appends there.
pub(in super::super) const TAIL_SETTLE: Duration = Duration::from_millis(250);

/// How long the trim waits for writers that hold the append lock. Each holds
/// it for one `write`, so this is only reached by a stuck writer.
pub(super) const TRIM_LOCK_WAIT: Duration = Duration::from_secs(2);

/// How long a writer waits for a trim to finish before appending unlocked.
pub(super) const APPEND_LOCK_WAIT: Duration = Duration::from_secs(2);

pub(super) const LOCK_POLL: Duration = Duration::from_millis(10);

/// The name `atomic_file::with_synced_temporary` gives the trim's temporary:
/// this prefix and six random alphanumeric characters.
pub(super) const TEMPORARY_PREFIX: &str = ".command-metrics.jsonl-";

pub(super) const TEMPORARY_RANDOM_LEN: usize = 6;
