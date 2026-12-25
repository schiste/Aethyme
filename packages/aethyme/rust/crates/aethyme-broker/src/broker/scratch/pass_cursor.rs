//! Where a pass starts and how far one lap goes.

use super::*;

/// `items` (in key order) rotated to start after `cursor`: the records the
/// previous pass did not reach come first, then the ones it did.
pub(super) fn rotate_after<'a, T>(
    mut items: Vec<(&'a str, T)>,
    cursor: Option<&str>,
) -> Vec<(&'a str, T)> {
    if let Some(cursor) = cursor {
        let split = items.partition_point(|(key, _)| *key <= cursor);
        items.rotate_left(split);
        if split > 0 {
            crate::phase_telemetry::add("session_scratch_retire_cursor_resumed", Duration::ZERO);
        }
    }
    items
}

/// The cursor to store after a pass: this pass's `next`, with the due set
/// merged into the one stored now (`stored`, which a concurrent pass may
/// have extended since this pass read it) rather than replacing it: the
/// union, minus the keys this pass proved need no listing (`dropped`) and
/// the keys whose record no longer `exists`.
pub(super) fn merged_cursor(
    stored: &ScratchRetireCursor,
    next: &ScratchRetireCursor,
    dropped: &std::collections::BTreeSet<String>,
    exists: impl Fn(&str) -> bool,
) -> ScratchRetireCursor {
    let listing_due = stored
        .listing_due
        .union(&next.listing_due)
        .filter(|key| !dropped.contains(*key) && exists(key))
        .cloned()
        .collect();
    ScratchRetireCursor {
        listing_due,
        ..next.clone()
    }
}

/// Whether a pass at `now_ms` starts a full listing lap: none is in
/// progress (an unfinished lap goes on rather than starting over, so a lap
/// slower than the interval still goes round), and one is due.
pub(super) fn lap_starts(cursor: &ScratchRetireCursor, now_ms: i64) -> bool {
    !cursor.lap_open && full_listing_due(cursor.full_listing_started_ms, now_ms)
}

/// Lap listings a pass owes `elapsed_ms` into a lap over `open` records of
/// which `reached` were reached already: enough to keep pace to reach the
/// last one [`SCRATCH_LAP_SPREAD_MS`] after the lap started, and at least
/// [`SCRATCH_LAP_MIN_PER_PASS`]. A clock that went back owes the minimum.
pub(super) fn lap_quota(open: usize, reached: usize, elapsed_ms: i64) -> usize {
    let elapsed = u128::try_from(elapsed_ms.clamp(0, SCRATCH_LAP_SPREAD_MS)).unwrap_or(0);
    let spread = u128::try_from(SCRATCH_LAP_SPREAD_MS).unwrap_or(1);
    let target = usize::try_from((open as u128 * elapsed).div_ceil(spread)).unwrap_or(usize::MAX);
    target.saturating_sub(reached).max(lap_min_per_pass())
}
