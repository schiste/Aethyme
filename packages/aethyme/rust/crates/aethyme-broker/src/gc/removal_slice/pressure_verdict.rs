//! Whether machine pressure blocks a slice.

use super::*;

/// Which pressure a capacity slice saw: memory (it waited for it, or it
/// stopped the slice) and load (or Linux I/O pressure: it waited for it, or
/// a pre-pass check proceeded throttled).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SlicePressure {
    pub(crate) memory: bool,
    pub(crate) load: bool,
}

impl SlicePressure {
    /// `pressure_seen` in the slice record: `memory`, `load`,
    /// `memory_and_load`, or absent when the slice saw none.
    pub(crate) fn as_str(self) -> Option<&'static str> {
        match (self.memory, self.load) {
            (true, true) => Some("memory_and_load"),
            (true, false) => Some("memory"),
            (false, true) => Some("load"),
            (false, false) => None,
        }
    }
}

/// Which pressure kept a slice that removed nothing from ever reaching
/// selection, only when pressure is what actually prevented its pass:
/// memory when it stopped the slice (`stop` `memory_backoff`); load when
/// the slice reached the pre-pass check with at least the minimum slice
/// left (`remaining_at_check`), saw load, and then stopped for budget, so
/// the bounded load wait is what left too little for a pass. `None` when
/// the slice reached selection, saw no pressure, or stopped for another
/// reason: a budget spent on counting or other pre-selection work before
/// the check (under permanent load every slice sees load, so seeing it
/// proves nothing) or a failed pass keeps its own classification.
pub(in super::super) fn capacity_slice_blocked_by_pressure(
    removed: usize,
    selection_ran: bool,
    stop: CapacitySliceStop,
    remaining_at_check: Option<Duration>,
    pressure: SlicePressure,
) -> Option<SliceBlockedBy> {
    if removed > 0 || selection_ran {
        None
    } else if stop == CapacitySliceStop::MemoryBackoff {
        Some(SliceBlockedBy::Memory)
    } else if stop == CapacitySliceStop::Budget
        && pressure.load
        && remaining_at_check
            .is_some_and(|remaining| remaining >= ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE)
    {
        Some(SliceBlockedBy::Load)
    } else {
        None
    }
}
