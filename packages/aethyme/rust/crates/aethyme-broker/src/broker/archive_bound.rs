//! The per-repository total size bound on recovery archives.
//!
//! The retirement lane writes new archives on the pool's volume (see
//! `Broker::retirement_archive_root`); older ones stay readable where they
//! were written, in host state. Both count against one bound,
//! `[cleanup] recovery_archive_bound_gib` (default 20, `0` off). Each
//! retirement run measures them (bounded by its deadline) and, over the
//! bound, removes the oldest archives whose content has fully landed (every
//! commit they record reached a delivery target and they hold no uncommitted
//! change), past their minimum retention, until the total is within the
//! bound. An archive holding work that exists nowhere else is never removed
//! for size: the run counts it and `storage status` and `broker status`
//! advise instead.
//!
//! Age: a fully landed archive on the pool's volume older than
//! `[retention] recovery_archive_days` (default 90) is removed by the same
//! pass (host state archives keep expiring through the storage worker). An archive holding unlanded commits or uncommitted
//! changes is never removed by age here; removing one takes a reviewed
//! `broker gc apply`.
//!
//! An archive carrying its owner's keep marker (`storage keep-archive`,
//! `<archive>.aethyme-keep` beside it) is never removed by this pass.
//!
//! Pacing: listing and sizing read only directory entries, manifests and
//! session records, within one budget; landing checks, removal proofs and
//! removals have a budget of their own. What a pass could not finish is
//! carried to the next in a per-repository state file beside the usage
//! record: measured sizes, a listing cursor, size walks to retry, and
//! archives whose removal proof ran out of budget or failed, which later
//! passes rotate past until their retry is due. Only the archive about to
//! be removed is fully proven, under the lifecycle claim.
//!
//! A pass that did not list or walk everything (`partial`) still knows the
//! total (`total_known`) when every archive is either measured by it or
//! counted with a size an earlier pass measured; within the bound, it is
//! then not due again before the normal interval. What that rests on:
//!
//! - every pass reads the names in both archive directories whole, so an
//!   archive removed elsewhere is never counted, and a new one, having no
//!   size, makes the total unknown (it is listed and walked first). A
//!   directory that cannot be listed, or a pool that was there before and is
//!   not now while sizes of archives in it are recorded, makes it unknown
//!   too, and its sizes are kept (an absent pool alone waits the interval);
//! - content the broker vouches for does not change;
//! - an archive it does not vouch for may grow: its earlier size makes the
//!   total known for a day at most, and not after a failed walk. Within that
//!   day the total may be too low by what it grew.
//!
//! The listing keeps its cursor and leaves part of the budget to the walks,
//! so successive passes reach every archive; a pass that could not move the
//! cursor does not know the total, so it stays due.
//!
//! What it measured is recorded per repository in the storage ledger
//! (`storage-ledger-recovery-archives/<sha256 of the repository root>.json`),
//! with bytes and counts by location, and shown by `aethyme storage status`.

use super::*;
use crate::storage_ledger::RecoveryArchiveUsage as ArchiveBoundUsage;
use crate::storage_ledger::{ArchiveBoundState, MeasuredArchiveSize};
use std::time::{Duration, Instant};

mod bound_pass_removal;
mod bound_records;
mod eviction_checks;
mod eviction_removal;
mod eviction_stop;
mod pass_clock;
mod pass_stats;
mod size_walk;

use eviction_checks::archive_never_lands;
use eviction_checks::eviction_order;
#[cfg(test)]
use eviction_stop::eviction_stopped_for_test;
#[cfg(not(test))]
use eviction_stop::eviction_stopped_for_test;
use pass_clock::pass_now_ms;
use size_walk::plainly_missing;
use size_walk::walk_order;
use size_walk::walk_size;

/// The longest listing and sizing may take in one pass.
const ARCHIVE_BOUND_BUDGET: Duration = Duration::from_secs(20);

/// The longest landing checks, removal proofs and removals may take in one
/// pass, on top of listing and sizing: a pass whose sizing used its whole
/// budget still removes what it can.
const ARCHIVE_EVICTION_BUDGET: Duration = Duration::from_secs(60);

/// The removal of one proven archive may outlast the eviction budget by
/// this much: a removal stopped half way leaves an archive that no longer
/// proves and can then only be removed by hand.
const ARCHIVE_REMOVAL_GRACE: Duration = Duration::from_secs(30);

/// How long an archive whose removal proof ran out of budget (or failed)
/// is passed over before it is retried, first and with a fresh budget.
const PROOF_RETRY_AFTER_MS: i64 = 60 * 60 * 1_000;

/// Sessions named one by one in the advice, at most.
const UNIQUE_SESSIONS_NAMED: usize = 20;

#[cfg(test)]
thread_local! {
    /// Test hooks: a clock offset for the pass, a bound replacing the
    /// configured one, how many of the next removal proofs start already
    /// out of budget, how many more size walks start (the rest find the
    /// budget used), whether size walks fail, and after how many
    /// removals the rest find their budget used.
    pub(super) static CLOCK_SKEW_MS_FOR_TEST: std::cell::Cell<i64> =
        const { std::cell::Cell::new(0) };
    pub(super) static BOUND_BYTES_FOR_TEST: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
    pub(super) static EXPIRED_PROOFS_FOR_TEST: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(super) static WALKS_LEFT_FOR_TEST: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    pub(super) static FAILED_WALKS_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    pub(super) static REMOVALS_LEFT_FOR_TEST: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// What one bound pass did, for phase telemetry.
#[derive(Debug, Default)]
struct PassStats {
    /// Archives classified from metadata.
    listed: usize,
    /// Archives the listing did not reach before the deadline (the next
    /// listing resumes after the last one reached).
    skipped_by_budget: usize,
    /// Archives not listed this pass but counted from an earlier size.
    counted_from_earlier_size: usize,
    /// Archives listed this pass that could not be walked, counted from an
    /// earlier size (only ones the broker cannot vouch for).
    walk_fell_back: usize,
    /// Those and unlisted ones whose earlier size is too old, or whose walk
    /// failed since: counted, but the total is not known.
    size_stale: usize,
    /// Archives with no usable earlier size, listed ahead of the rotation.
    listed_first: usize,
    /// The pool seen before is absent.
    pool_absent: bool,
    /// Archives with neither a size from this pass nor an earlier one: the
    /// total is not known, so the next run measures again.
    size_unknown: usize,
    /// Archive directories whose listing failed.
    root_failures: usize,
    /// Every archive is in the total, and whether some only from an
    /// earlier size.
    total_known: bool,
    total_from_earlier_sizes: bool,
    /// Sizes taken from earlier passes, walked now, stopped by the budget
    /// (retried next run), or failed (never recorded).
    size_cached: usize,
    size_measured: usize,
    size_skipped_by_budget: usize,
    size_failed: usize,
    /// Git landing checks run, and archives left unjudged by the budget.
    landing_checks: usize,
    landing_unjudged: usize,
    /// Full removal proofs started, their outcome, and the archives
    /// passed over because an earlier proof of theirs ran out of budget
    /// or failed and their retry is not due yet.
    proofs: usize,
    evicted: usize,
    proof_timeouts: usize,
    proof_failures: usize,
    proof_deferred_skipped: usize,
    proof_retries: usize,
    proof_ms: u64,
    /// Phases (listing, sizing, eviction) stopped by their deadline.
    budget_stops: usize,
}

struct Measured {
    archive: crate::cleanup_resolve::OwnedRecoveryArchive,
    bytes: u64,
    /// Old enough, not kept and holding no uncommitted change: removable
    /// once its commits are shown landed.
    candidate: bool,
    /// On the pool's volume and older than `recovery_archive_days`.
    aged_out: bool,
    /// The Git landing verdict, once judged (judged at most once a pass).
    landed: Option<bool>,
}

/// How a size walk ended.
enum SizeWalk {
    Measured(u64),
    /// The budget was used before it began.
    NotStarted,
    OutOfBudget,
    Failed,
}

/// One archive to size.
enum Walk {
    Owned(crate::cleanup_resolve::OwnedRecoveryArchive),
    Unowned {
        path: PathBuf,
        /// An archive directory that could not be listed.
        root_failure: bool,
        earlier: crate::storage_ledger::UnownedArchiveSize,
    },
}

/// What [`walk_order`] needs of one archive.
enum WalkKind {
    Owned { deferred: Option<i64> },
    Unowned { tried: i64 },
    Root,
}

/// What the last recorded bound pass found, for deciding whether the next
/// one is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LastArchiveBound {
    /// When the pass started (epoch ms).
    pub(crate) observed_at_ms: i64,
    /// The archives were over the bound.
    pub(crate) over_bound: bool,
    /// The pass did not list and walk every archive (a budget stop or a
    /// failed listing).
    pub(crate) partial: bool,
    /// Every archive is in its total all the same, some from a size an
    /// earlier pass measured; otherwise it may undercount.
    pub(crate) total_known: bool,
    /// The total is not known for an absent pool alone.
    pub(crate) only_pool_absent: bool,
    /// Removals made some and stopped on their budget with aged-out
    /// archives left.
    pub(crate) eviction_unfinished: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage_ledger::ArchiveLocationUsage;

    /// Removals are tried oldest first among never-deferred candidates; a
    /// due deferred archive goes first, alone; one not due is passed over;
    /// a non-candidate (unique work, too young, kept) is never tried.
    #[test]
    fn eviction_order_rotates_past_deferred_proofs() {
        let entries = [
            (false, None),             // unique work
            (true, Some((false, 50))), // deferred, retry not due
            (true, None),
            (true, Some((true, 30))), // deferred, due
            (true, Some((true, 10))), // deferred longer ago, due
            (true, None),
        ];
        assert_eq!(eviction_order(&entries), vec![4, 2, 5]);
        assert_eq!(
            eviction_order(&[(false, None), (false, Some((true, 1)))]),
            Vec::<usize>::new()
        );
        assert_eq!(
            eviction_order(&[(true, Some((false, 1)))]),
            Vec::<usize>::new()
        );
    }

    /// Own archives never deferred, then unowned ones longest untried first,
    /// then own ones deferred longest ago, then unlistable directories.
    #[test]
    fn walks_are_ordered_so_one_large_archive_cannot_starve_the_rest() {
        let order = [
            walk_order(WalkKind::Owned { deferred: None }),
            walk_order(WalkKind::Unowned { tried: 0 }),
            walk_order(WalkKind::Unowned { tried: 9 }),
            walk_order(WalkKind::Owned { deferred: Some(1) }),
            walk_order(WalkKind::Owned { deferred: Some(2) }),
            walk_order(WalkKind::Root),
        ];
        assert!(order.is_sorted(), "{order:?}");
    }

    /// Records from before `total_known` and the sizes of unowned archives
    /// read as a total not known and no such size.
    #[test]
    fn records_from_before_known_totals_still_read() {
        let mut usage = serde_json::to_value(ArchiveBoundUsage {
            total_known: true,
            ..ArchiveBoundUsage::default()
        })
        .unwrap();
        usage.as_object_mut().unwrap().remove("total_known");
        let usage: ArchiveBoundUsage = serde_json::from_value(usage).unwrap();
        assert!(!usage.total_known);
        let state: ArchiveBoundState = serde_json::from_value(serde_json::json!({
            "sizes": {"/a/1-x": {"created_at_ms": 5, "bytes": 7}},
        }))
        .unwrap();
        assert_eq!(state.sizes["/a/1-x"].bytes, 7);
        assert!(state.unowned_sizes.is_empty());
    }

    /// Usage serialises with both locations, so `storage status` can show
    /// bytes and counts by location.
    #[test]
    fn usage_carries_both_locations() {
        let usage = ArchiveBoundUsage {
            pool: ArchiveLocationUsage {
                archives: 2,
                bytes: 10,
                root: Some("/pool/.aethyme-recovery-archives/key".into()),
            },
            host_state: ArchiveLocationUsage {
                archives: 1,
                bytes: 5,
                root: None,
            },
            bound_bytes: 12,
            over_bound: true,
            unique_kept_over_bound: 1,
            unique_kept_sessions: vec![7],
            ..ArchiveBoundUsage::default()
        };
        let value = serde_json::to_value(&usage).unwrap();
        assert_eq!(value["pool"]["archives"], 2);
        assert_eq!(value["host_state"]["bytes"], 5);
        let back: ArchiveBoundUsage = serde_json::from_value(value).unwrap();
        assert_eq!(back, usage);
    }
}
