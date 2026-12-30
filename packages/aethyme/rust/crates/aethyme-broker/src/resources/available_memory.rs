//! The admission level the host is at now.

use super::memory_admission::MEMORY_ADMISSION_OVERRIDE;
use super::*;

impl MemoryAdmission {
    /// The share of memory still available. It falls steadily while the
    /// kernel's own level jumps late, so admission follows the worse of both.
    pub(crate) fn from_available(available_pct: Option<u32>) -> Self {
        use crate::memory_guard::{BUSY_BELOW_PCT, EXHAUSTED_BELOW_PCT, STOP_BELOW_PCT};
        match available_pct {
            Some(pct) if pct < EXHAUSTED_BELOW_PCT => Self::Exhausted,
            Some(pct) if pct < STOP_BELOW_PCT => Self::Critical,
            Some(pct) if pct < BUSY_BELOW_PCT => Self::Warning,
            _ => Self::Normal,
        }
    }
}

/// The host's memory pressure now.
pub(crate) fn host_memory_admission() -> MemoryAdmission {
    if let Some(scripted) = MEMORY_ADMISSION_OVERRIDE.with(std::cell::Cell::get) {
        return scripted;
    }
    use crate::gc::unattended_pacing::PressureSignal as _;
    MemoryAdmission::from_sample(crate::gc::unattended_pacing::SystemPressure::new().sample()).max(
        MemoryAdmission::from_available(crate::memory_guard::available_pct()),
    )
}
