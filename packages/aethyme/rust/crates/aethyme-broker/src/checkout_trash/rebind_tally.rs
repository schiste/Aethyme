//! Counting rebound and refused rows.

use super::*;

/// What rebinding found over a set of trash rows: rows rebound, rows
/// refused by cause (one per row), and trash looks whose proven rows
/// recorded more than one old device (an observation: several remounts
/// since the rows were written; each such row was still rebound on its own
/// proof).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RebindTally {
    pub(crate) rebound: usize,
    pub(crate) refused: BTreeMap<&'static str, usize>,
    pub(crate) proven_old_devices_mixed: usize,
}

impl RebindTally {
    pub(crate) fn refused_total(&self) -> usize {
        self.refused.values().sum()
    }

    /// Count one row refused (`checkout_trash_rebind_refused_<cause>`).
    pub(crate) fn refuse(&mut self, cause: RebindRefusal) {
        *self.refused.entry(cause.as_str()).or_default() += 1;
        crate::phase_telemetry::add(cause.counter(), Duration::ZERO);
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        self.rebound += other.rebound;
        self.proven_old_devices_mixed += other.proven_old_devices_mixed;
        for (cause, count) in &other.refused {
            *self.refused.entry(cause).or_default() += count;
        }
    }
}
