//! Prune orphan gate logs older than 24 h from `<repo>/.aethyme/logs/gates/`.
//!
//! Every gate run writes a log there; a failed run renames it to
//! `<name>.fail-<ms>.log` and the row records that renamed path. The reviewed
//! `gc plan` removes the log of a `gate_results` row once the row ages out
//! (`gate_results_days`), so a log some row names is `gc plan`'s to remove, or
//! the aged-row lane's (`gate_row_expiry`), which runs right after this one.
//! A log no row names never had a row to age out (a run that never recorded
//! one, an interrupted run, or a row removed by an earlier plan whose file
//! removal was interrupted), and nothing else listed the directory. On the
//! busiest repository 2,331 files older than 24 h (1.4 GB) sat there, 147 of
//! them (116 MB) named by no row.
//!
//! The detached worker runs this lane once an hour at most: a regular file in
//! the gate log directory whose modification time is more than 24 h old is
//! unlinked unless ANY `gate_results` row names its file name. A cache hit
//! returns the old row's `log_path` and writes no new row, so a cached
//! failure's log must stay as long as its row does. Symbolic links,
//! directories and other entry types are never touched, and the directory is
//! re-checked (device and inode) before every unlink. Unlinks go through the
//! unattended deletion pacer and a deadline, and a pass examines and removes a
//! bounded number of files.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

mod directory;
mod identity;
mod lane;
mod prune;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use identity::GateDir;
pub(crate) use identity::LogState;
pub(crate) use identity::Pacing;
#[cfg(unix)]
use identity::identity;
#[cfg(not(unix))]
use identity::identity;
pub(crate) use prune::not_due;
pub(crate) use prune::prune;

/// Broker meta key: when the last complete pass finished (epoch ms).
pub(crate) const LAST_PASS_KEY: &str = "gate_logs.last_pass_ms";

/// A log is kept until it is older than this.
pub(crate) const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// A complete pass is not repeated sooner than this.
pub(crate) const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Directory entries one pass examines at most.
pub(crate) const EXAMINE_CAP: usize = 5_000;

/// Files one pass removes at most.
pub(crate) const REMOVE_CAP: usize = 500;

/// One pass stops starting unlinks after this long.
pub(crate) const PASS_BUDGET: Duration = Duration::from_secs(10);

const GATE_LOG_DIR: &str = ".aethyme/logs/gates";

/// What bounds one pass.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) examine: usize,
    pub(crate) remove: usize,
    pub(crate) budget: Duration,
}

impl Limits {
    pub(crate) const DEFAULT: Limits = Limits {
        examine: EXAMINE_CAP,
        remove: REMOVE_CAP,
        budget: PASS_BUDGET,
    };
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct GateLogPass {
    pub(crate) examined: u64,
    pub(crate) removed: u64,
    pub(crate) kept_referenced: u64,
    pub(crate) bytes_removed: u64,
    /// The directory did not resolve to a real directory inside the repository.
    pub(crate) dir_unresolved: u64,
    /// The directory could not be listed.
    pub(crate) read_dir_failed: u64,
    /// An unlink failed.
    pub(crate) remove_failed: u64,
    /// The directory was no longer the one the pass started in.
    pub(crate) dir_changed: u64,
    /// The pacer refused an unlink (memory pressure, busy deleter slot).
    pub(crate) paced_stop: u64,
    /// A cap, the deadline, the pacer or a changed directory ended the pass
    /// before the listing did; the next run continues.
    pub(crate) capped: bool,
}

/// The file names (never paths) that gate result rows name.
pub(crate) type ReferencedLogs = HashSet<OsString>;
