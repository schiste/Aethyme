//! Entry estimates and the share of a budget each lane gets.

use super::*;

/// Entries assumed for a removed checkout no measurement counted, when the
/// background worker charges Git's removal to its unlink pacer.
const UNMEASURED_CHECKOUT_ENTRY_ESTIMATE: u64 = 10_000;

/// How many filesystem entries `report`'s removals deleted, from the last
/// recorded measurement of each checkout or a fixed estimate. Used only to
/// pace the background worker.
pub(crate) fn estimated_removed_entries(main_root: &Path, report: &AutoCleanupReport) -> u64 {
    if report.removed.is_empty() {
        return 0;
    }
    let records = crate::measurement::load_size_records(main_root);
    report
        .removed
        .iter()
        .map(|removed| {
            records
                .get(&removed.worktree)
                .and_then(|record| record.inodes)
                .unwrap_or(UNMEASURED_CHECKOUT_ENTRY_ESTIMATE)
        })
        .fold(0u64, u64::saturating_add)
}

/// How many filesystem entries `report`'s failed removals may have deleted
/// before Git gave up (a removal that stopped part-way, such as `ENOTEMPTY`
/// after most of the tree was gone), from the last recorded measurement of
/// each checkout or a fixed estimate. Used only to pace the background
/// worker when Git spent time removing but nothing was reported removed.
pub(crate) fn estimated_failed_removal_entries(
    main_root: &Path,
    report: &AutoCleanupReport,
) -> u64 {
    let failed = report
        .kept
        .iter()
        .filter(|kept| kept.code == "removal_failed")
        .collect::<Vec<_>>();
    if failed.is_empty() {
        return 0;
    }
    let records = crate::measurement::load_size_records(main_root);
    failed
        .iter()
        .map(|kept| {
            records
                .get(&kept.worktree)
                .and_then(|record| record.inodes)
                .unwrap_or(UNMEASURED_CHECKOUT_ENTRY_ESTIMATE)
        })
        .fold(0u64, u64::saturating_add)
}

/// Selection may use this share of the removal lane. The rest is held for
/// the apply step: a selection that ran to the lane deadline used to leave
/// apply's filesystem path verification an expired deadline, so the pass
/// deferred every selected checkout and removed none.
pub(super) const REMOVAL_SELECTION_SHARE: (u32, u32) = (3, 4);

/// The share of a pass the session-retirement lane may use, as
/// `(numerator, denominator)`: half normally, a quarter under capacity
/// pressure, when removal is what frees a slot.
pub(super) fn retirement_share(capacity_pressure: bool) -> (u32, u32) {
    if capacity_pressure { (1, 4) } else { (1, 2) }
}

/// The deadline of a lane that may use `share` of what is left of the pass.
/// Unbounded passes stay unbounded.
pub(super) fn lane_deadline(
    started: Instant,
    deadline: Option<Instant>,
    (numerator, denominator): (u32, u32),
) -> Option<Instant> {
    deadline.map(|end| {
        let total = end.saturating_duration_since(started);
        started + total * numerator / denominator.max(1)
    })
}
