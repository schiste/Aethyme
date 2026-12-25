//! Per-thread tally of the time each removal check took.

use super::*;

/// One kind of check in judging a closed checkout, timed for the slice
/// record and the phase telemetry (`auto_cleanup_check_<kind>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckKind {
    /// The database-only keep ([`database_keep`]).
    Database,
    /// The remembered-keep check ([`keep_memo_entry_holds`]).
    Memo,
    /// The group inspection: Git discovery, the spawn witness, ownership.
    Inspect,
    /// Reading the fetched remote default branch tip, once per pass.
    Upstream,
    /// The verdict's session rows and retention policy.
    Sessions,
    /// The closed checkout cohort and its aliases.
    Cohort,
    /// The verdict's ownership re-check (Git discovery and ownership).
    Ownership,
    /// Open sessions' checkout paths.
    LivePaths,
    /// Lease liveness.
    Leases,
    /// Gate records.
    Gates,
    /// `git status` and the in-progress and stash checks.
    Status,
    /// The ignored-path listing and its classification.
    Ignored,
    /// HEAD and the containment proof (ancestry, then the landing search).
    Containment,
    /// Listing every ignored blocker of a kept checkout for the report.
    BlockerListing,
}

const CHECK_KINDS: usize = 14;

impl CheckKind {
    fn index(self) -> usize {
        self as usize
    }

    fn phase(self) -> &'static str {
        match self {
            Self::Database => "auto_cleanup_check_database",
            Self::Memo => "auto_cleanup_check_memo",
            Self::Inspect => "auto_cleanup_check_inspect",
            Self::Upstream => "auto_cleanup_check_upstream",
            Self::Sessions => "auto_cleanup_check_sessions",
            Self::Cohort => "auto_cleanup_check_cohort",
            Self::Ownership => "auto_cleanup_check_ownership",
            Self::LivePaths => "auto_cleanup_check_live_paths",
            Self::Leases => "auto_cleanup_check_leases",
            Self::Gates => "auto_cleanup_check_gates",
            Self::Status => "auto_cleanup_check_status",
            Self::Ignored => "auto_cleanup_check_ignored",
            Self::Containment => "auto_cleanup_check_containment",
            Self::BlockerListing => "auto_cleanup_check_blocker_listing",
        }
    }
}

std::thread_local! {
    /// Count and microseconds per [`CheckKind`] since the last
    /// [`take_check_timings`]. Selection and apply run on one thread.
    static CHECK_TALLY: std::cell::Cell<[(u64, u64); CHECK_KINDS]> =
        const { std::cell::Cell::new([(0, 0); CHECK_KINDS]) };
}

/// Count one `kind` check that took `elapsed`.
pub(crate) fn note_check(kind: CheckKind, elapsed: Duration) {
    crate::phase_telemetry::add(kind.phase(), elapsed);
    CHECK_TALLY.with(|cell| {
        let mut tally = cell.get();
        let entry = &mut tally[kind.index()];
        entry.0 = entry.0.saturating_add(1);
        entry.1 = entry
            .1
            .saturating_add(u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX));
        cell.set(tally);
    });
}

/// The check timings since the last call, which it resets.
pub(crate) fn take_check_timings() -> AutoCleanupCheckTimings {
    let tally = CHECK_TALLY.with(|cell| cell.replace([(0, 0); CHECK_KINDS]));
    let timing = |kind: CheckKind| {
        let (count, micros) = tally[kind.index()];
        CheckTiming {
            count,
            ms: micros / 1_000,
        }
    };
    AutoCleanupCheckTimings {
        database: timing(CheckKind::Database),
        memo: timing(CheckKind::Memo),
        inspect: timing(CheckKind::Inspect),
        upstream: timing(CheckKind::Upstream),
        sessions: timing(CheckKind::Sessions),
        cohort: timing(CheckKind::Cohort),
        ownership: timing(CheckKind::Ownership),
        live_paths: timing(CheckKind::LivePaths),
        leases: timing(CheckKind::Leases),
        gates: timing(CheckKind::Gates),
        status: timing(CheckKind::Status),
        ignored: timing(CheckKind::Ignored),
        containment: timing(CheckKind::Containment),
        blocker_listing: timing(CheckKind::BlockerListing),
    }
}
