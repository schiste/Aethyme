//! Sizing the recovery archives within a budget.

use super::*;

/// The order archives are sized in: the broker's own, unless an earlier walk
/// ran out of budget; then the ones it cannot vouch for, longest untried
/// first; then its own whose walk ran out, longest ago first, so one that
/// never fits cannot use the budget ahead of the others; then directories
/// that could not be listed.
pub(super) fn walk_order(kind: WalkKind) -> (u8, i64) {
    match kind {
        WalkKind::Owned { deferred: None } => (0, 0),
        WalkKind::Unowned { tried } => (1, tried),
        WalkKind::Owned { deferred: Some(at) } => (2, at),
        WalkKind::Root => (3, 0),
    }
}

/// Whether nothing is at `path`; any other error leaves it unknown.
pub(super) fn plainly_missing(path: &Path) -> bool {
    matches!(
        std::fs::symlink_metadata(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

pub(super) fn walk_size(path: &Path, deadline: Instant) -> SizeWalk {
    #[cfg(test)]
    {
        let left = WALKS_LEFT_FOR_TEST.with(std::cell::Cell::get);
        if left == Some(0) {
            return SizeWalk::NotStarted;
        }
        WALKS_LEFT_FOR_TEST.with(|cell| cell.set(left.map(|left| left - 1)));
        if FAILED_WALKS_FOR_TEST.with(std::cell::Cell::get) {
            return SizeWalk::Failed;
        }
    }
    if Instant::now() >= deadline {
        return SizeWalk::NotStarted;
    }
    match crate::disk_headroom::directory_usage_bounded(path, deadline) {
        Some(usage) => SizeWalk::Measured(usage.bytes),
        None if Instant::now() >= deadline => SizeWalk::OutOfBudget,
        None => SizeWalk::Failed,
    }
}
