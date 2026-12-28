//! The admission level that the share of available memory stands for.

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
