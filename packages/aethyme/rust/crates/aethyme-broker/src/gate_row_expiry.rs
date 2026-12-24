//! Expire aged `gate_results` rows, and the logs they name, without a reviewed plan.
//!
//! `gc plan` and `gc apply --confirm` remove a gate result row once it is
//! older than `gate_results_days`, together with its log, but only when a
//! person reviews and confirms the plan, and nobody did: on the busiest
//! repository 904 of 2,290 rows were past the 30 days with 2,184 log files
//! (1.29 GB) still named by rows. The detached worker runs this lane once an
//! hour at most and removes a bounded slice of exactly those rows.
//!
//! Selection is `gc plan`'s own (`BrokerStore::gc_gate_candidates_on`): older
//! than the cutoff and the session not open or missing. The lane adds one
//! narrowing the plan lacks, a clearing marker row stays while an older row of
//! the same gate and tree remains, because the marker is what keeps that older
//! row from satisfying the cache. Deletion is `gc apply`'s own
//! (`BrokerStore::delete_gc_rows`), which re-reads every row and refuses the
//! batch if a row changed since it was selected.
//!
//! The gate cache has no age limit: a lookup returns the newest uncleared
//! conclusive row for the gate and tree however old it is. Expiring an old row
//! therefore only turns a future cache hit on that exact tree into a miss that
//! re-runs the gate, which is what the 30 day policy already accepts.
//!
//! Expiring a newer conclusive row can make an older uncleared row on a
//! long-open session the newest cache hit for its tree; `gc plan` shares this
//! and it is rare.
//!
//! A log is also unlinked only if its modification time is older than the row
//! cutoff and at least 24 h old: log names are deterministic, so a session-less
//! re-run may be writing the very file an expired row names, and its new row is
//! inserted only when the run ends. A younger file is left for the orphan lane.
//! A cursor in broker meta (`gate_rows.cursor_id`) moves each pass past the rows
//! it read, so rows kept for an unsafe log cannot fill the window forever.
//!
//! Order: rows first, then logs. A log is unlinked only after the transaction
//! that deleted its rows committed, and only if no remaining row names it, so
//! no row ever points at a deleted log for a cache hit to return. A crash or
//! a pacer refusal between the two leaves an orphan log, which the orphan lane
//! (`gate_log_retention`) removes after 24 h. The other order would leave a
//! row naming a missing log after a crash.
//!
//! A row whose log is a link, a non-regular entry or outside the gate log
//! directory stays (as in `gc plan`, which reports it as a blocker) and its
//! file is never touched. Unlinks use the orphan lane's directory guard (real
//! directory inside the repository, device and inode re-checked before every
//! unlink) and the unattended deletion pacer.

use crate::gate_log_retention::{GateDir, LogState};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};

mod expire;
mod lane;
#[cfg(test)]
mod tests;

pub(crate) use lane::not_due;

/// Broker meta key: when the last complete pass finished (epoch ms).
pub(crate) const LAST_PASS_KEY: &str = "gate_rows.last_pass_ms";

/// Broker meta key: the last row id a pass got past. The next pass reads the
/// rows after it, so rows kept for an unsafe log cannot fill the window for
/// good; a pass that reaches the end of the rows wraps it to 0.
pub(crate) const CURSOR_KEY: &str = "gate_rows.cursor_id";

/// A log is also kept while it was modified within this long, whatever the
/// row cutoff says.
pub(crate) const LOG_QUIET: Duration = Duration::from_secs(24 * 60 * 60);

/// A complete pass is not repeated sooner than this.
pub(crate) const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Rows one pass expires at most.
pub(crate) const EXPIRE_CAP: usize = 200;

/// Candidate rows one pass reads at most (rows kept for an unsafe log count).
pub(crate) const EXAMINE_CAP: usize = 1_000;

/// One pass starts no batch or unlink after this long.
pub(crate) const PASS_BUDGET: Duration = Duration::from_secs(10);

/// What bounds one pass.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) examine: usize,
    pub(crate) expire: usize,
    pub(crate) budget: Duration,
}

impl Limits {
    pub(crate) const DEFAULT: Limits = Limits {
        examine: EXAMINE_CAP,
        expire: EXPIRE_CAP,
        budget: PASS_BUDGET,
    };
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct GateRowPass {
    /// Candidate rows read.
    pub(crate) examined: u64,
    /// Rows deleted.
    pub(crate) expired: u64,
    /// Log files unlinked.
    pub(crate) logs_removed: u64,
    pub(crate) bytes_removed: u64,
    /// Rows in the table, and rows past the cutoff (kept ones included).
    pub(crate) rows_total: u64,
    pub(crate) rows_aged: u64,
    /// Aged rows kept because their session is open.
    pub(crate) kept_open_session: u64,
    /// Aged rows kept because they clear an older row.
    pub(crate) kept_clear_marker: u64,
    /// Candidates kept because their log is a link, not a regular file or
    /// outside the gate log directory.
    pub(crate) kept_unsafe_log: u64,
    /// Logs left because they were modified after the row cutoff or within
    /// the last 24 h: a re-run of the same gate and tree may be writing the
    /// file (log names are deterministic and its row is inserted only when
    /// the run ends). The orphan lane takes them once they are old.
    pub(crate) kept_log_recently_modified: u64,
    /// The row id the pass started after, and the one it left for the next.
    pub(crate) cursor_from: i64,
    pub(crate) cursor_to: i64,
    /// Logs left because another row still names them.
    pub(crate) log_still_named: u64,
    /// Expired rows whose log was already gone.
    pub(crate) log_missing: u64,
    pub(crate) policy_unreadable: u64,
    pub(crate) rows_unreadable: u64,
    pub(crate) dir_unresolved: u64,
    pub(crate) delete_failed: u64,
    pub(crate) unlink_failed: u64,
    pub(crate) dir_changed: u64,
    pub(crate) paced_stop: u64,
    /// A cap, the deadline, the pacer, a failed batch or a changed directory
    /// ended the pass before the selection was exhausted; the next run continues.
    pub(crate) capped: bool,
}
