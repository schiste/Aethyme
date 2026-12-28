//! Whether a pass did anything.

use super::*;

/// Whether a pass acted: it removed or moved something, deferred a deletion,
/// changed what can create work while it ran, or left requests behind.
/// Taking the host's deletion slot is not enough: a pass takes it to look,
/// and most that did removed nothing.
pub(in super::super) fn pass_acted(
    start: Option<&Fingerprint>,
    end: &Fingerprint,
    pacing: Option<&super::super::UnattendedPacingSummary>,
    requests_held: bool,
) -> bool {
    start != Some(end)
        || requests_held
        || pacing.is_some_and(|summary| {
            summary.entries_removed > 0 || summary.host_slot_busy > 0 || summary.pressure_yields > 0
        })
}

/// Whether the trash catch-up lane, which runs in its own process and so is
/// invisible to the worker's pacer summary, did or left work: it removed
/// something, or stopped on its cap with the trash still behind.
pub(crate) fn trash_lane_left_activity(
    unlinks: usize,
    entries_removed: usize,
    capped: bool,
) -> bool {
    unlinks > 0 || entries_removed > 0 || capped
}
