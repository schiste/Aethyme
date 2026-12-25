//! What a preparation cache sweep reports.

use super::*;

/// Inventory the shared preparation cache, and decide which entries are dead.
///
/// An entry is named after the key its repository computed: a content hash of
/// the declared inputs, the config and the platform. So the live set is not a
/// guess -- it is exactly the keys the checkouts on this host would recompute
/// now. Anything else is a key nobody will ask for again, because the inputs
/// that produced it have changed.
///
/// `live_roots` are the checkouts entitled to keep an entry alive. A checkout
/// that declares no shared step contributes no key and keeps nothing, which is
/// correct: it never populated the cache either.
/// Reclaim dead preparation-cache entries without an operator present.
///
/// The manual lane exists so a human can review before deleting. That review
/// is the right default for worktrees, which hold work; it is the wrong
/// default for a content-addressed cache, whose entries are named after the
/// inputs that produced them. An entry no checkout computes will never be read
/// again no matter how long it is kept, so waiting for someone to type a
/// command only trades disk for nothing. Measured here: 13.3 GB reclaimed by
/// hand came back as 15 GB in three days, because nothing reclaimed it.
///
/// Result of one bounded preparation-cache sweep. `complete` is false when
/// discovery, the deadline, a lease, or deletion prevented the sweep from
/// deciding every eligible entry. A caller may report progress while keeping
/// its durable recovery request pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreparationCacheSweepReport {
    pub(crate) entries_removed: usize,
    pub(crate) bytes_reclaimed: u64,
    /// Filesystem entries actually unlinked, including partial progress from
    /// interrupted or failed removals that must resume at the same tree.
    pub(crate) filesystem_entries_reclaimed: usize,
    pub(crate) complete: bool,
    pub(crate) coverage_deferral: Option<PreparationCacheCoverageDeferral>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreparationCacheCoverageDeferral {
    HostConsumersNotEnumerated,
    ExplicitRootConsumersNotEnumerated,
    WorktreeVolumeConsumersNotProven,
    CacheBindingsNotFullyEnumerated,
}

impl PreparationCacheSweepReport {
    pub(super) fn complete_empty() -> Self {
        Self {
            entries_removed: 0,
            bytes_reclaimed: 0,
            filesystem_entries_reclaimed: 0,
            complete: true,
            coverage_deferral: None,
        }
    }

    pub(super) fn incomplete_empty() -> Self {
        Self {
            complete: false,
            ..Self::complete_empty()
        }
    }
}

pub(super) fn preparation_cache_sweep_report(
    entries_removed: usize,
    bytes_reclaimed: u64,
    filesystem_entries_reclaimed: usize,
    complete: bool,
) -> PreparationCacheSweepReport {
    PreparationCacheSweepReport {
        entries_removed,
        bytes_reclaimed,
        filesystem_entries_reclaimed,
        complete,
        coverage_deferral: None,
    }
}
