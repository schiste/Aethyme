//! The entry points and context of one drain.

use super::*;

/// Delete recorded entries of the trash directories in `rows` oldest first
/// until `deadline`, at `pace` ([`drain_trash_paced`] with a fixed pace).
#[cfg(test)]
pub(crate) fn drain_trash(
    rows: &mut TrashRows,
    deadline: Instant,
    pace: DeleterPace,
) -> TrashDrainReport {
    drain_trash_paced(rows, deadline, &mut DrainPacer::fixed(pace))
}

/// Delete recorded entries of the trash directories in `rows` oldest first
/// (an entry that failed before goes after every entry that has failed
/// fewer times) until `deadline`, at the pace `pacer` sets; `rows` is
/// updated (removed entries dropped, failures counted, entries gone missing
/// forgotten). An entry in use or failing is passed over, never blocking
/// the entries behind it. The caller holds the deleter lock and persists
/// `rows`. Each trash directory is re-verified, each entry must have the
/// broker's name format and its recorded device and inode, re-checked on
/// the pinned directory immediately before deletion.
pub(crate) fn drain_trash_paced(
    rows: &mut TrashRows,
    deadline: Instant,
    pacer: &mut DrainPacer,
) -> TrashDrainReport {
    drain_trash_in(rows, deadline, pacer, DrainContext::default())
}

/// How one drain over (part of) the trash runs.
#[derive(Clone, Copy)]
pub(super) struct DrainContext<'a> {
    /// Every recorded row, when `rows` holds only this thread's part: names
    /// another part owns are not unrecognized.
    pub(super) known: Option<&'a TrashRows>,
    /// Count names nobody recorded (only one of several threads does).
    pub(super) count_unrecognized: bool,
    /// An open-file observation taken once for all threads.
    pub(super) process_use: Option<&'a crate::reclaim::OpenFileSnapshot>,
    /// A worker thread of a parallel drain: the caller accounts its wall
    /// time once.
    pub(super) worker_thread: bool,
}

impl Default for DrainContext<'_> {
    fn default() -> Self {
        Self {
            known: None,
            count_unrecognized: true,
            process_use: None,
            worker_thread: false,
        }
    }
}
