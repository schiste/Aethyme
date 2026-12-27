//! Names, rates and bounds of the checkout trash.

use super::*;

/// The broker's trash directory inside one worktree pool. Pool scanners skip
/// names that start with a dot (`is_worktree_root_infrastructure`).
pub(crate) const TRASH_DIR: &str = ".aethyme-checkout-trash";

/// Marker file proving the trash directory is the broker's.
pub(super) const TRASH_MARKER: &str = ".aethyme-trash-marker";

pub(super) const TRASH_MARKER_CONTENT: &str = "aethyme checkout trash v1\n";

/// After this many failed deletions an entry is reported by name and tried
/// after every other entry, so it never wedges the queue.
pub(crate) const TRASH_FAILURE_REPORT_AFTER: u32 = 3;

/// The deleter's steady rate.
pub(crate) const DELETER_STEADY_UNLINKS_PER_SECOND: u32 = 2_000;

/// The rate the deleter never goes below, however loaded the host.
pub(crate) const DELETER_FLOOR_UNLINKS_PER_SECOND: u32 = 200;

/// The catch-up rate while the trash is behind on a host with no pressure:
/// the deleter's bounded maximum outside disk pressure. A dependency tree of
/// about 100,000 entries goes in about 12 s.
pub(crate) const DELETER_CATCHUP_UNLINKS_PER_SECOND: u32 = 8_000;

/// The catch-up rate while the trash is behind on a loaded host (load above
/// the core count, Linux I/O pressure) or at the memory warning level.
pub(crate) const DELETER_CATCHUP_LOADED_UNLINKS_PER_SECOND: u32 = 4_000;

/// Recorded entries at or above which the trash is behind.
pub(crate) const TRASH_BACKLOG_ENTRIES: usize = 16;

/// Age of the oldest recorded entry at or above which the trash is behind.
pub(crate) const TRASH_BACKLOG_AGE_MS: i64 = 24 * 3_600_000;

/// The longest one continuing catch-up lane (the detached worker's, after
/// its other lanes) drains the trash.
pub(crate) const TRASH_CATCHUP_MAX: Duration = Duration::from_secs(20 * 60);

/// How often a catching-up drain reads the host's pressure again.
pub(super) const DELETER_PACE_RESAMPLE_EVERY: Duration = Duration::from_secs(2);

/// Unlinks between checks that an entry being deleted is still in the trash.
pub(super) const TRASH_LOCATION_CHECK_EVERY: u32 = 256;

/// File name of the host-wide single-flight lock.
pub(crate) const DELETER_LOCK_FILE: &str = "checkout-trash-deleter.lock";

/// After this long, a pending row whose creator's start time was unreadable
/// is reported: nothing confirms it on its own.
pub(crate) const STALE_PENDING_AFTER_MS: i64 = 24 * 3_600_000;
