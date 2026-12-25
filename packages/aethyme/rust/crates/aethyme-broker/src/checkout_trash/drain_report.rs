//! What one drain did.

use super::*;

/// What one deleter run did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct TrashDrainReport {
    pub(crate) entries_removed: usize,
    /// The run's deadline stopped an entry part-way; the next run resumes it.
    pub(crate) entries_interrupted: usize,
    pub(crate) unlinks: usize,
    pub(crate) bytes: u64,
    /// Of `bytes`, those of entries that were regenerable directories
    /// stripped out of a closed checkout (measured as they were deleted).
    pub(crate) stripped_bytes: u64,
    /// Stripped-directory entries removed this run.
    pub(crate) stripped_entries_removed: usize,
    /// Of `bytes`, those of session scratch directories (measured as they
    /// were deleted); not part of `stripped_bytes`.
    pub(crate) scratch_bytes: u64,
    /// Session scratch entries removed this run.
    pub(crate) scratch_entries_removed: usize,
    /// Submit verification worktrees removed this run; their bytes are in
    /// `bytes` only.
    pub(crate) verification_entries_removed: usize,
    /// Rows dropped because the directory holding their trash no longer
    /// exists (a temporary directory a reboot cleared): nothing is left to
    /// delete.
    pub(crate) vanished_rows_dropped: usize,
    /// Entries that failed this run.
    pub(crate) failed: Vec<String>,
    /// Entries that have failed at least [`TRASH_FAILURE_REPORT_AFTER`] times.
    pub(crate) reported: Vec<String>,
    /// Entries present with another identity than recorded
    /// ([`TrashRow::identity_mismatch`]): never deleted, out of the
    /// deletable backlog.
    pub(crate) identity_changed: usize,
    /// Rows rebound to the device their trash is on now after a remount
    /// ([`rebind_rows`]), and rows that recorded another device but were
    /// refused, by cause. A rebound row is deleted (or confirmed) by a
    /// later run, from the stored row, never by the run that rebound it.
    pub(crate) rebind: RebindTally,
    /// The first of those, as `<name> (<cause>)`.
    pub(crate) identity_changed_entries: Vec<String>,
    /// Names in a trash the broker did not record (left alone).
    pub(crate) unrecognized: usize,
    /// The first of those names (entry names only).
    pub(crate) unrecognized_names: Vec<String>,
    /// Pending entries older than a day whose creator cannot be identified,
    /// so only an explicit `gc apply` or `gc sweep` can confirm them (entry
    /// names only).
    pub(crate) stale_pending: Vec<String>,
    /// Trash directories that failed verification (left alone).
    pub(crate) invalid_trash_dirs: usize,
    pub(crate) pace: Option<DeleterPace>,
    /// Recorded entries still in the trash after the run, less those kept
    /// with a changed identity (counted in `identity_changed`): those are
    /// never deleted, so they must not read as a trash that stopped
    /// shrinking ([`rows_awaiting_deletion`]).
    pub(crate) entries_pending: usize,
    /// Entries left alone this run because a process had its working
    /// directory or an open file inside (a process that entered the checkout
    /// after the mover's observation keeps a now-trashed directory).
    pub(crate) entries_in_use: usize,
    /// The run's open-file observation could not be taken completely, so it
    /// deleted nothing.
    pub(crate) process_use_unknown: bool,
    /// The run's deadline stopped it with entries left (before an entry or
    /// part-way through one).
    pub(crate) budget_stopped: bool,
    /// Why the run needed its pace (`None` for a fixed pace).
    pub(crate) need: Option<DrainNeed>,
    /// The pace the run ended at (it follows host pressure while paced).
    pub(crate) final_pace: Option<DeleterPace>,
    /// Times the pace changed during the run.
    pub(crate) pace_changes: u64,
    /// When the oldest entry still recorded after the run was moved in.
    pub(crate) oldest_pending_created_ms: Option<i64>,
    /// The rate the run started at, after the configured ceiling (`None`
    /// when unpaced).
    pub(crate) initial_unlinks_per_second: Option<u32>,
    /// The configured ceiling the paced modes were held to, if any.
    pub(crate) configured_ceiling: Option<u32>,
    /// Names of the entries passed over because a process used them (at
    /// most [`TRASH_IN_USE_NAMES_MAX`]).
    pub(crate) in_use_names: Vec<String>,
    /// Of `entries_in_use`, those this process itself had open: always zero
    /// unless the deleter looks after opening an entry.
    pub(crate) in_use_by_deleter: usize,
    /// The run stopped, resumably, at a reading of critical memory pressure
    /// (only a yielding pacer stops for it).
    pub(crate) yielded_to_pressure: bool,
    /// The host-wide deleter lock was held elsewhere: the run deleted
    /// nothing.
    pub(crate) deleter_busy: bool,
    /// Deleter threads the run used (0 or 1: one).
    pub(crate) threads: u32,
    /// A retirement run skipped its drain because a catch-up lane was live
    /// on this host (it drains this trash anyway).
    pub(crate) skipped_for_catchup_lane: bool,
}

impl TrashDrainReport {
    /// Why the run ended: `deleter_busy`, `process_use_unknown`,
    /// `pressure`, `deadline`, or `finished` (every deletable entry was
    /// attempted).
    pub(crate) fn end_reason(&self) -> &'static str {
        if self.skipped_for_catchup_lane {
            "skipped_for_catchup_lane"
        } else if self.deleter_busy {
            "deleter_busy"
        } else if self.process_use_unknown {
            "process_use_unknown"
        } else if self.yielded_to_pressure {
            "pressure"
        } else if self.budget_stopped {
            "deadline"
        } else {
            "finished"
        }
    }
}
