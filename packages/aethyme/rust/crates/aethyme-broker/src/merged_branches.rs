//! Delete the local branches of cleaned sessions once their work is merged.
//!
//! Cleaning a session removes its checkout but some paths keep its local
//! branch. On the busiest repository 1,230 local session branches had piled
//! up, 811 of them fully merged into the default branch, and every Git
//! command that lists refs paid for them.
//!
//! A branch is deleted only when every condition holds: every session that
//! ever used it is cleaned; its tip is an ancestor of the remote default
//! branch as last fetched; no worktree has it checked out; no recovery
//! archive of its sessions still needs it to recreate a checkout; and the
//! ref still names the tip that was judged (compare-and-swap delete).
//! Anything unmerged, unknown or unreadable is kept and counted. Local refs
//! only: no remote branch is deleted, nothing is fetched or pruned.
//!
//! The detached worker runs this lane: a bounded slice per run, from a
//! cursor, under a nonblocking lifecycle claim that yields to foreground
//! commands, so the backlog drains over several runs and newly cleaned
//! sessions are picked up on the next one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

mod advice;
mod branch_checks;
mod lane;
mod session_checks;
mod slice_removal;
mod summary;
#[cfg(test)]
mod tests;
mod verdict_checks;

pub(crate) use advice::status_advice;
use branch_checks::{SliceArchives, archive_owner, branch_checked_out_now};
use summary::{attach_summary, record_keep, slice_budget};
pub(crate) use verdict_checks::{enabled, judge};

/// Broker meta key: the last branch name a slice judged.
const CURSOR_KEY: &str = "merged_branches.cursor";

/// Broker meta key: the last slice's summary ([`MergedBranchSummary`]).
pub(crate) const SUMMARY_KEY: &str = "merged_branches.summary";

/// Branches one slice judges at most.
const CHECKS_PER_RUN: usize = 200;

/// Branches one slice deletes at most.
const DELETES_PER_RUN: usize = 100;

/// One slice stops judging branches after this long. Counted from the start
/// of the judging, not of the listing before it: a slice whose listing alone
/// outlasted it (44 to 753 s in the first 0.8.168 slices of the busiest
/// repository) judged nothing and its cursor did not move.
const SLICE_BUDGET: Duration = Duration::from_secs(20);

/// The lifecycle-lock lane name.
const LIFECYCLE_LANE: &str = "merged_branches";

/// The longest one slice holds the lifecycle claim: deletions it has not
/// reached by then wait for the next slice. A background hold past this is
/// what keeps a foreground `finish` or `start` waiting.
/// It stops starting deletions after 4 s, so the one in progress (a re-judge
/// and a ref delete) still ends under the 5 s that counts as a long hold: at
/// 5 s the busiest repository saw a 5.35 s hold.
const CLAIM_HOLD_BUDGET: Duration = Duration::from_secs(4);

/// Status advice id.
pub(crate) const ADVICE_ID: &str = "cleanup.merged-session-branches";

/// What the last slice saw and did, as recorded for `status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MergedBranchSummary {
    pub(crate) at: i64,
    /// Local branches whose sessions are all cleaned, before this slice.
    pub(crate) cleaned_session_branches: u64,
    pub(crate) deleted: u64,
    #[serde(default)]
    pub(crate) deleted_total: u64,
    #[serde(default)]
    pub(crate) kept_by_reason: BTreeMap<String, u64>,
    /// Why the slice did not run, when it did not.
    pub(crate) skipped: Option<String>,
}

/// Why one branch was kept, or that it may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Delete,
    Keep(&'static str),
}

/// The facts one branch is judged on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BranchFacts {
    /// Some session that used the branch is not cleaned.
    pub(crate) session_not_cleaned: bool,
    pub(crate) checked_out: bool,
    pub(crate) recovery_archive: bool,
    /// `Some(true)` merged into the fetched default branch, `Some(false)`
    /// not, `None` unknown.
    pub(crate) merged: Option<bool>,
}

#[cfg(test)]
thread_local! {
    /// Test seam: runs after the unclaimed judging, before the slice takes
    /// the lifecycle claim to delete.
    pub(crate) static AFTER_JUDGING: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        std::cell::RefCell::new(None);
}

#[cfg(test)]
thread_local! {
    /// Test seam: a shorter [`SLICE_BUDGET`].
    static SLICE_BUDGET_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}
