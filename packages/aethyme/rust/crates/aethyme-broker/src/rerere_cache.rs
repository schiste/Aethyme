//! Bounded pruning of Git's rerere cache (`<git common dir>/rr-cache`).
//!
//! Git records conflict resolutions there only while `rerere.enabled` is on
//! (or unset with the directory present), and prunes the cache only in
//! `git gc` (`gc.rerereResolved` 60 days, `gc.rerereUnresolved` 15 days).
//! Aethyme's maintenance never runs `git gc`, so on the busiest repository the
//! cache of a repository with `rerere.enabled=false`, which Git never reads,
//! held 5.3 GiB in 1,311 entries (some 56 MB each).
//!
//! Disabled: an entry (`rr-cache/<object id>/`) whose newest file is more than
//! 24 hours old is removed whole, paced, at most [`ENTRIES_PER_PASS`] per pass,
//! except the entries a conflicted operation still uses: Git lists those in
//! the `MERGE_RR` file of the worktree's git directory, and every worktree's
//! file is read first. An unreadable `MERGE_RR` skips the pass
//! (`merge_rr_unreadable`), because an unknown id could be removed. Abandoned
//! merge or rebase markers do not block the pass: only the ids they list are
//! protected.
//! Enabled, or unset (Git treats a present cache as enabled): Git's own rule,
//! by running `git rerere gc` under a deadline, which honours
//! `gc.rerereResolved` and `gc.rerereUnresolved`, as `git gc` does, whatever
//! operations are in progress.

use crate::bounded_output::LimitedOutput;
use crate::ref_backlog::RuleSummary;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

mod entry_checks;
mod entry_removal;
mod gc_removal;
mod merge_rr;
mod prune_removal;
mod settings;
#[cfg(test)]
mod tests;

use entry_checks::entry_state;
pub(crate) use entry_removal::remove_stale_entries;
pub(crate) use gc_removal::gc_with_git;
use gc_removal::pass_summary;
use merge_rr::entry_name;
pub(crate) use merge_rr::merge_rr_ids;
use settings::count_entries;
pub(crate) use settings::{rerere_setting, worktree_enables_rerere};

/// Broker meta key: the earliest epoch-ms the rule runs again.
const DUE_KEY: &str = "rerere_cache.next_due_ms";

/// Re-run gap: the rule runs once an hour at most.
const INTERVAL_MS: i64 = 3_600_000;

/// A disabled-rerere entry must be at least this old.
pub(crate) const DISABLED_MIN_AGE: Duration = Duration::from_secs(24 * 3600);

/// Entries one pass removes at most.
pub(crate) const ENTRIES_PER_PASS: usize = 200;

/// One pass stops starting removals after this long.
const PASS_BUDGET: Duration = Duration::from_secs(20);

/// Files of one entry read when judging its age (an entry holds a handful).
const FILES_PER_ENTRY: usize = 64;

/// What `rerere.enabled` resolves to for a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rerere {
    Disabled,
    /// Set true, or unset (Git then treats an existing `rr-cache` as on).
    Enabled,
}

/// Why the `MERGE_RR` ids could not all be collected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MergeRrError {
    /// A `MERGE_RR` exists but could not be read or parsed.
    Unreadable,
    /// The scan ran out of time before every worktree was read.
    Incomplete,
}
