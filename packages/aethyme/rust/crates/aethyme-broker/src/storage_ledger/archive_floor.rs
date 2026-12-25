//! The recovery archive floor: the free space a volume holding recovery
//! archives keeps, whatever each repository's own archive bound allows.
//!
//! Each repository bounds its own archives (`[cleanup]
//! recovery_archive_bound_gib`), and the host bounds the archives in host
//! state together (`[budget] recovery_archives_bytes`); neither looks at the
//! volume. With several repositories, archives within every bound can still
//! fill the disk host state lives on. The floor is the larger of
//! `[budget] free_floor_bytes` and `recovery_archive_free_floor_percent` of
//! the volume's size, the share capped at
//! `recovery_archive_free_floor_cap_bytes`: with the defaults (10 GiB, 10%,
//! 20 GiB) a 1 TB disk (931 GiB) gets 20 GiB, not 93 GiB, and a 100 GB disk
//! 10 GiB. While the volume's free space is below it, the worker
//! removes the oldest removable archives on that volume, whichever
//! repository they belong to, until the free space it projects (the
//! reading plus what it removed) is back at the floor.
//!
//! An archive the other rules keep is never removed for the floor: kept by
//! its owner's marker, within its promised minimum retention, without a
//! creation time, still being written, or not proven landed (commits not in
//! the default branch, or any patch, untracked or ignored file), the last
//! proven only when the archive is reached. Removals are paced like every
//! unattended deletion, even under pressure, and stop at a time budget
//! shared by every volume in the pass.
//!
//! A floor the archives cannot meet is made visible: when the bytes every
//! archive not already kept by a rule holds (an upper bound, landing not yet
//! proven) could not close a quarter of the shortfall, the archives that can
//! go still go, and the stop is `cannot_close` rather than `protected_only`
//! (on APFS, free space excludes purgeable space, so a floor can be out of
//! reach of anything Aethyme removes).
//!
//! This module holds the selection rules; `check::run_pass` applies them.

use serde::{Deserialize, Serialize};

mod progress;
mod progress_record;
mod selection_verdict;
mod stop_reasons;

pub use progress::FloorProgress;
pub use selection_verdict::FloorArchive;
pub use selection_verdict::floor_order;
pub use selection_verdict::select;
pub use stop_reasons::FloorStop;

/// What the floor did on one volume, in the pass report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloorReport {
    /// The volume (device number).
    pub device: u64,
    pub floor_bytes: u64,
    /// Free space before and after the removals; `None` when unreadable.
    pub free_before_bytes: Option<u64>,
    pub free_after_bytes: Option<u64>,
    /// Archives removed for the floor, and their measured bytes (complete
    /// removals only).
    pub pruned: usize,
    pub pruned_bytes: u64,
    /// Removals the deadline interrupted after the rename: gone from their
    /// place, the remainder swept by the next pass; not counted as freed.
    #[serde(default)]
    pub interrupted: usize,
    pub stop: FloorStop,
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn archive(created_ms: u64, bytes: u64) -> FloorArchive {
        FloorArchive {
            created_ms,
            bytes,
            protected: false,
        }
    }

    #[test]
    fn nothing_goes_while_the_floor_is_met() {
        let archives = [archive(1, GIB), archive(2, GIB)];
        assert_eq!(
            select(&archives, Some(10 * GIB), 10 * GIB),
            (vec![], FloorStop::FloorMet)
        );
        assert_eq!(
            select(&archives, Some(20 * GIB), 10 * GIB),
            (vec![], FloorStop::FloorMet)
        );
    }

    #[test]
    fn protected_archives_are_never_chosen() {
        let archives = [
            FloorArchive {
                protected: true,
                ..archive(1, 5 * GIB)
            },
            archive(2, GIB),
            FloorArchive {
                protected: true,
                ..archive(3, 5 * GIB)
            },
        ];
        // 8 free of 10: the one unprotected archive could close the 2 GiB
        // shortfall's quarter, but not all of it.
        assert_eq!(
            select(&archives, Some(8 * GIB), 10 * GIB),
            (vec![1], FloorStop::ProtectedOnly)
        );
        let all_protected = [FloorArchive {
            protected: true,
            ..archive(1, 50 * GIB)
        }];
        assert_eq!(
            select(&all_protected, Some(GIB), 10 * GIB),
            (vec![], FloorStop::CannotClose)
        );
    }

    /// Archives of several repositories, listed repository by repository,
    /// go strictly by age.
    #[test]
    fn oldest_go_first_across_repositories() {
        let archives = [
            archive(30, GIB), // first repository
            archive(10, GIB),
            archive(20, GIB), // second repository
            archive(5, GIB),
        ];
        assert_eq!(floor_order(&archives), vec![3, 1, 2, 0]);
        assert_eq!(
            select(&archives, Some(7 * GIB), 10 * GIB),
            (vec![3, 1, 2], FloorStop::FloorMet)
        );
    }

    #[test]
    fn stops_as_soon_as_projected_free_space_reaches_the_floor() {
        let archives = [archive(1, 3 * GIB), archive(2, 4 * GIB), archive(3, GIB)];
        // 4 + 3 = 7 short of 10; + 4 = 11: two removals, not three.
        assert_eq!(
            select(&archives, Some(4 * GIB), 10 * GIB),
            (vec![0, 1], FloorStop::FloorMet)
        );
        // Exactly at the floor after the first.
        assert_eq!(
            select(&archives, Some(7 * GIB), 10 * GIB),
            (vec![0], FloorStop::FloorMet)
        );
    }

    #[test]
    fn an_unreadable_volume_skips_the_floor() {
        let archives = [archive(1, GIB)];
        assert_eq!(
            select(&archives, None, 10 * GIB),
            (vec![], FloorStop::Unsupported)
        );
        assert!(!FloorProgress::new(None, u64::MAX).short());
    }

    #[test]
    fn a_stop_on_time_is_a_deadline_only_while_short() {
        let mut progress = FloorProgress::for_archives(&[archive(1, GIB)], Some(GIB), 2 * GIB);
        assert_eq!(progress.stop(true), FloorStop::Deadline);
        assert_eq!(progress.stop(false), FloorStop::ProtectedOnly);
        progress.record(GIB);
        assert_eq!(progress.stop(true), FloorStop::FloorMet);
    }

    /// Even every unprotected archive could not close a quarter of the
    /// shortfall: they still go, and the stop says the floor is out of reach.
    #[test]
    fn a_floor_out_of_reach_is_reported_as_cannot_close() {
        let archives = [
            archive(1, GIB),
            FloorArchive {
                protected: true,
                ..archive(2, 50 * GIB)
            },
        ];
        // Shortfall 10 GiB; 1 GiB removable is under a quarter.
        assert_eq!(
            select(&archives, Some(0), 10 * GIB),
            (vec![0], FloorStop::CannotClose)
        );
        // 3 GiB removable closes over a quarter: protected_only.
        let archives = [archive(1, 3 * GIB)];
        assert_eq!(
            select(&archives, Some(0), 10 * GIB),
            (vec![0], FloorStop::ProtectedOnly)
        );
        let progress = FloorProgress::for_archives(&archives, Some(0), 10 * GIB);
        assert!(!progress.cannot_close());
        assert_eq!(progress.stop(true), FloorStop::Deadline);
        let hopeless = FloorProgress::for_archives(&archives, Some(0), 100 * GIB);
        assert_eq!(hopeless.stop(true), FloorStop::CannotClose);
    }

    #[test]
    fn the_floor_is_the_larger_of_the_fixed_floor_and_the_share() {
        let budgets = super::super::Budgets::default();
        assert_eq!(budgets.recovery_archive_floor(0), 10 * GIB);
        assert_eq!(budgets.recovery_archive_floor(50 * GIB), 10 * GIB);
        assert_eq!(budgets.recovery_archive_floor(150 * GIB), 15 * GIB);
        // The share is capped: 20 GiB for a 1 TB disk, not 93 GiB.
        assert_eq!(budgets.recovery_archive_floor(1_000_000_000_000), 20 * GIB);
        assert_eq!(budgets.recovery_archive_floor(500 * GIB), 20 * GIB);
        let uncapped = super::super::Budgets {
            recovery_archive_free_floor_cap_bytes: u64::MAX,
            ..budgets.clone()
        };
        assert_eq!(uncapped.recovery_archive_floor(500 * GIB), 50 * GIB);
        let fixed_only = super::super::Budgets {
            recovery_archive_free_floor_percent: 0,
            ..budgets.clone()
        };
        assert_eq!(fixed_only.recovery_archive_floor(500 * GIB), 10 * GIB);
        let off = super::super::Budgets {
            recovery_archive_free_floor_percent: 0,
            free_floor_bytes: 0,
            ..budgets
        };
        assert_eq!(off.recovery_archive_floor(500 * GIB), 0);
        assert!(!FloorProgress::new(Some(0), 0).short());
        assert_eq!(uncapped.recovery_archive_floor(u64::MAX), u64::MAX / 10);
    }
}
