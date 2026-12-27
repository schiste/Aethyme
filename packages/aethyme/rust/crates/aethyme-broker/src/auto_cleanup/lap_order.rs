//! The order in which a lap visits checkout groups.

use super::*;

pub(super) fn checkout_group_cursor_session_id(group: &AutoCleanupCheckoutGroup) -> i64 {
    group.cursor_session_id
}

/// Sort candidates by their minimum session ID and return the unvisited
/// suffix of the current lap. The fixed high-water mark keeps new sessions
/// from extending a lap forever; a completed lap starts again from the
/// beginning and includes arrivals since the prior snapshot.
#[cfg(test)]
pub(super) fn auto_cleanup_lap_range<T>(
    candidates: &mut [T],
    cursor: &mut AutoCleanupCursor,
    session_id: impl Fn(&T) -> i64,
) -> std::ops::Range<usize> {
    candidates.sort_by_key(|candidate| session_id(candidate));
    let current_high_water = candidates.last().map(&session_id).unwrap_or(0);
    let current_lap_has_work = cursor.high_water_session_id > cursor.after_session_id
        && candidates.iter().any(|candidate| {
            let id = session_id(candidate);
            id > cursor.after_session_id && id <= cursor.high_water_session_id
        });
    if !current_lap_has_work {
        cursor.after_session_id = 0;
        cursor.high_water_session_id = current_high_water;
    }

    let start = candidates
        .iter()
        .position(|candidate| {
            let id = session_id(candidate);
            id > cursor.after_session_id && id <= cursor.high_water_session_id
        })
        .unwrap_or(candidates.len());
    let end = candidates
        .partition_point(|candidate| session_id(candidate) <= cursor.high_water_session_id);
    start..end
}
