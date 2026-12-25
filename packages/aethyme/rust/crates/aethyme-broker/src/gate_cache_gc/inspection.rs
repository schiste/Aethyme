//! Inspecting the gate caches.

use super::*;

/// Exact observation time and stable age basis for a gate-cache plan.
#[derive(Clone, Copy)]
pub(crate) struct AgeReference {
    /// Exact observation time used when recording current usage.
    pub(crate) evaluated_at: i64,
    /// Stable UTC-day value used for digest-included age fields.
    pub(crate) age_anchor_ms: i64,
}

/// What decides which gate cache entries a plan keeps.
pub(crate) struct KeepRule<'a> {
    /// `gate_cache_bytes_budget`: bytes of older, idle entries to keep.
    pub(crate) budget_bytes: u64,
    /// `--include-active-gate-cache`: propose the active entries too.
    pub(crate) include_active: bool,
    /// Managed cache keys the repository's gate configuration names.
    pub(crate) configured_keys: &'a std::collections::BTreeSet<String>,
}

/// Inventory this repository's gate cache and choose what to propose.
///
/// `scan` decides whether entries are walked for their size or read from the
/// size records the last full audit left; an entry with no size is reported
/// as unmeasured and never proposed, because a budget cannot be applied to a
/// size nobody knows.
pub(crate) fn inspect(
    main_root: &Path,
    location: &GateCacheLocation,
    rule: KeepRule<'_>,
    age: AgeReference,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
) -> (GcGateCacheInventory, Vec<GcGateCacheCandidate>) {
    let (inventory, candidates, complete) = inspect_with_expiration(
        main_root,
        location,
        InspectParameters {
            rule,
            age,
            scan,
            records,
            entry_budget: None,
            deadline: None,
        },
        || false,
    );
    debug_assert!(complete);
    (
        inventory.expect("unbounded gate-cache inspection returns an inventory"),
        candidates,
    )
}

pub(crate) fn inspect_until(
    main_root: &Path,
    location: &GateCacheLocation,
    rule: KeepRule<'_>,
    age: AgeReference,
    scan: crate::SizeScan,
    records: &mut crate::measurement::SizeRecords,
    deadline: Instant,
) -> (
    Option<GcGateCacheInventory>,
    Vec<GcGateCacheCandidate>,
    bool,
) {
    inspect_with_expiration(
        main_root,
        location,
        InspectParameters {
            rule,
            age,
            scan,
            records,
            entry_budget: Some(HEALTH_GATE_CACHE_ENTRY_BUDGET),
            deadline: Some(deadline),
        },
        || Instant::now() >= deadline,
    )
}

pub(super) struct InspectParameters<'a> {
    pub(super) rule: KeepRule<'a>,
    pub(super) age: AgeReference,
    pub(super) scan: crate::SizeScan,
    pub(super) records: &'a mut crate::measurement::SizeRecords,
    pub(super) entry_budget: Option<usize>,
    pub(super) deadline: Option<Instant>,
}
