//! Waits and permits of the one-deleter-per-host slot.

use super::*;

/// Longest a worker waits for the host-wide single-deleter slot right
/// before one deletion. Past it the deletion is put off resumably and the
/// worker goes back to judging; it never sits idle for minutes. A
/// whole-checkout removal waits with its repository's GC lock held, so the
/// wait is short.
pub(crate) const HOST_DELETER_ACQUIRE_WAIT: Duration = Duration::from_secs(2);

/// How often that wait tries the slot again: well under
/// [`HOST_DELETER_HANDOFF`], so a waiting worker sees a hand-over.
pub(super) const HOST_DELETER_ACQUIRE_POLL: Duration = Duration::from_millis(100);

/// How long a lane that pins the slot for its whole length waits for it.
/// No GC lock is held then, so it may wait longer than one deletion does.
pub(super) const HOST_DELETER_PIN_WAIT: Duration = Duration::from_secs(10);

/// Longest one tree removal keeps the slot batch after batch before it
/// hands it over to a waiting worker.
pub(super) const HOST_DELETER_MAX_HOLD: Duration = Duration::from_secs(20);

/// After a hand-over, how long the slot stays free before this worker tries
/// again: more than two polls of a waiting worker.
pub(super) const HOST_DELETER_HANDOFF: Duration = Duration::from_millis(250);

/// Workers on one machine that may judge closed checkouts (Git status walks,
/// ignored listings, ancestry checks) at the same time. One is always
/// allowed to delete; two judging keeps a repository that just finished a
/// removal from waiting on the busiest repository's lap, while four or five
/// repositories' walks no longer all run at once on a loaded machine.
pub(crate) const HOST_JUDGING_PERMITS: usize = 2;

/// How long a slice waits for a judging permit before it ends with a short
/// retry.
pub(super) const HOST_JUDGING_PERMIT_WAIT: Duration = Duration::from_secs(5);

pub(super) const HOST_JUDGING_PERMIT_POLL: Duration = Duration::from_millis(250);

/// Lock files of the host-wide judging semaphore, in the host deleter lock's
/// directory: `gc-unattended-judge-<n>.lock` for `n` below
/// [`HOST_JUDGING_PERMITS`].
pub(super) const HOST_JUDGING_LOCK_PREFIX: &str = "gc-unattended-judge-";
